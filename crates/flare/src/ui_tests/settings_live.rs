//! Every Settings row takes effect on the live window while Settings stays open (owner, 2026-10-21:
//! "if i go from vertical to horizontal tabs it doesnt change before i click out of settings"; that row went with the
//! tab bar on 2026-12-25, issue #355, and the rule holds for every row left).
//! Prism Terminal applies each setting at once; so does Flare. Headless only.
//!
//! One `AppCtl` with the real `SettingsCtl`, the real look controller and the real font controller
//! over one in-memory store, as the window glue wires them. Each row is changed through the bridge
//! callback its control fires, with the Settings tab in front, and the main window's own state is
//! read before Settings is closed. The queue is pumped as the event loop would; the look's one
//! coalesced turn is run by the pump too (the harness has no event loop). One test per row class:
//!
//! - the window's own rows, which the tab view reads on each refresh (the keys);
//! - the look rows (theme, colours, panel edges), worn by the look controller;
//! - the terminal font rows, worn by the font controller;
//! - command help;
//! - the Diagnostics rows, which act on the log at once;
//! - the marks and the taskbar count live in `agent_flows.rs`, next to the agent signals they need;
//! - the Dictation rows are the dictation controller's own (it listens to its keys itself, Settings
//!   open or not); the e2e `dictation` switches it on from the page and sees the engine start with
//!   the page still in front.
//!
//! Rows Prism Terminal applies only later stay that way: the default shell (new terminals), the
//! folder for new tabs (the next new tab). Exact status from Claude Code has no row since 2026-12-04.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flare_settings::kv::PrefStore;
use flare_settings::look::LookStore;
use flare_settings::verb::{DiagControlApi, FakeDiag};
use flare_tabs::restore::NoSessions;
use flare_tabs::tabs_store::TabsStore;
use flare_term::fake::{FakeShells, FakeSpawner};
use flare_win::window_state::WindowStateStore;
use slint::{ComponentHandle, Global};

use crate::appctl::{AppCtl, Deps, Post, TermPorts, UiMsg};
use crate::config::LookOverrides;
use crate::font_ctl::FontCtl;
use crate::host::{GridHost, GridPainter};
use crate::look_ctl::LookCtl;
use crate::settings_ctl::SettingsCtl;
use crate::tab_host::TabHost;
use crate::ui_harness::{Harness, SCALES};
use crate::{AppWindow, SettingsBridge, Theme};

type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

/// The front kind of the Settings tab.
const SETTINGS: i32 = 1;

struct Fx {
    h: Harness<AppWindow>,
    ctl: Rc<RefCell<AppCtl>>,
    q: Queue,
    prefs: PrefStore,
    look_due: Arc<AtomicBool>,
    grid: Rc<RefCell<GridHost>>,
    scale: f32,
    diag: Rc<FakeDiag>,
    _settings: Rc<RefCell<SettingsCtl>>,
    _dir: tempfile::TempDir,
}

impl Drop for Fx {
    fn drop(&mut self) {
        LookCtl::uninstall();
    }
}

impl Fx {
    fn new(scale: f32) -> Fx {
        Fx::wide(scale, 1000)
    }

    /// A window `css_w` px wide.
    fn wide(scale: f32, css_w: u32) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let prefs = PrefStore::memory();
        crate::settings_scene::prep(&prefs);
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
        let host = TabHost::new(sp, FakeShells::new(), prefs.clone(), waker, None);
        let clock = Rc::new(Cell::new(1_000_u64));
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
            raise: Rc::new(|| {}),
            quit: Rc::new(|| {}),
            hide: Rc::new(|| {}),
            starter_folders: Rc::new(|_| {}),
            launch_folders: Vec::new(),
            e2e: true,
            term: TermPorts::inert(),
        };
        let h = Harness::new(scale, css_w, 640, || AppWindow::new().unwrap());
        let ctl = AppCtl::new(&h.comp, deps);
        // Pinned: the runner's Windows "show animations" switch must not decide the clock or the marks (the help panel and chrome motion still read the OS).
        ctl.borrow_mut().set_animations_source(Rc::new(|| true));
        // The look and the font, as the window glue makes them over the same store.
        let grid = Rc::new(RefCell::new(GridHost::new(
            Box::new(flare_render::glyph::FakeGlyphs::new(8, 16)),
            GridPainter::Cpu,
        )));
        grid.borrow_mut()
            .resize((648.0 * scale) as u32, (264.0 * scale) as u32, scale);
        let look_due = Arc::new(AtomicBool::new(false));
        let look = LookCtl::new(
            &h.comp,
            LookStore::new(prefs.clone()),
            grid.clone(),
            Rc::new(RefCell::new(None)),
            LookOverrides::default(),
        )
        .with_scheduler({
            let due = look_due.clone();
            Arc::new(move || due.store(true, Ordering::SeqCst))
        })
        .install();
        look.borrow_mut().apply_now();
        ctl.borrow_mut()
            .set_font_ctl(FontCtl::new(LookStore::new(prefs.clone()), grid.clone()));
        // The Settings tab, opened over the window and in front.
        let diag = Rc::new(FakeDiag::new(crate::settings_scene::LOG_DIR, false));
        let mut sdeps = crate::settings_scene::deps(&prefs, post, {
            let c = clock.clone();
            Rc::new(move || c.get())
        });
        sdeps.diag = diag.clone();
        let settings = SettingsCtl::new(&h.comp, sdeps);
        {
            let mut c = ctl.borrow_mut();
            c.set_settings(settings.clone());
            c.model_mut().open_settings();
            c.refresh();
        }
        let f = Fx {
            h,
            ctl,
            q,
            prefs,
            look_due,
            grid,
            scale,
            diag,
            _settings: settings,
            _dir: dir,
        };
        f.pump();
        assert_eq!(f.h.comp.get_front_kind(), SETTINGS, "Settings is in front");
        f
    }

    /// One turn of the event loop: every queued message, then the look's coalesced apply.
    fn pump(&self) {
        for _ in 0..50 {
            let m = self.q.lock().unwrap().pop_front();
            if let Some(m) = m {
                self.ctl.borrow_mut().on_msg(m);
                continue;
            }
            if self.look_due.swap(false, Ordering::SeqCst) {
                LookCtl::with_current(|l| l.apply_now());
                continue;
            }
            break;
        }
        self.h.advance(0);
    }

    fn b(&self) -> SettingsBridge<'_> {
        self.h.comp.global::<SettingsBridge>()
    }

    fn page(&self, id: &str) {
        self.b().invoke_page_chosen(id.into());
        self.pump();
    }

    fn choose(&self, row: &str, option: &str) {
        self.b().invoke_row_choose(row.into(), option.into());
        self.pump();
    }

    fn switch(&self, row: &str, on: bool) {
        self.b().invoke_row_switch(row.into(), on);
        self.pump();
    }

    /// Settings is still the tab in front: what changed, changed under it.
    fn still_open(&self, what: &str) {
        assert_eq!(
            self.h.comp.get_front_kind(),
            SETTINGS,
            "scale {}: Settings stays in front after {what}",
            self.scale
        );
    }

    fn theme(&self) -> Theme<'_> {
        Theme::get(&self.h.comp)
    }
}

/// The keys the window reads when a key is pressed (agent hotkeys, keep agent sessions open).
/// The chord context reads the store on every key, so the value is live by itself; what the row
/// needs is for the main window to hear the change (its refresh re-pushes whatever the view shows
/// from it). No label the view pushes depends on these two rows (only Next tab and Sidebar have an
/// agent variant, and they are not shown in the window), so the proof is the message the window's
/// own listener receives, per key of each row, with Settings in front.
#[test]
fn the_key_rows_hold_for_the_next_key_while_settings_is_open() {
    for s in SCALES {
        let f = Fx::new(s);
        f.page("terminal");
        for id in ["agent-keys", "agent-guard"] {
            let row = flare_settings::rows::all_rows()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("row {id}"));
            assert!(!row.keys.is_empty(), "{id} stores a key");
            for key in row.keys {
                f.pump();
                f.q.lock().unwrap().clear();
                let now = f.prefs.get(key).unwrap_or_default();
                f.prefs.set(key, if now == "1" { "0" } else { "1" });
                assert!(
                    f.q.lock()
                        .unwrap()
                        .iter()
                        .any(|m| matches!(m, UiMsg::PrefsChanged)),
                    "scale {s}: the main window hears {key} ({id}) with Settings open"
                );
                f.pump();
            }
        }
        // And through the real controls the window's key context follows.
        let before = f.ctl.borrow().key_context();
        f.switch("agent-keys", !before.agent_keys);
        f.switch("agent-guard", !before.agent_guard);
        let after = f.ctl.borrow().key_context();
        assert_eq!(after.agent_keys, !before.agent_keys, "scale {s}");
        assert_eq!(after.agent_guard, !before.agent_guard, "scale {s}");
        f.still_open("the key rows");
    }
}
/// The look rows: panel edges and the window colours are worn by the window at once.
#[test]
fn the_look_rows_change_the_window_while_settings_is_open() {
    for s in SCALES {
        let f = Fx::new(s);
        f.page("appearance");
        let line = f.theme().get_line();
        f.choose("window-edges", "solid");
        let solid = f.theme().get_line();
        assert_ne!(solid, line, "scale {s}: solid edges are worn at once");
        f.choose("window-edges", "none");
        assert_eq!(
            f.theme().get_line().alpha(),
            0,
            "scale {s}: no edges at once"
        );
        f.still_open("the edges");

        let accent = f.theme().get_accent();
        f.b()
            .invoke_colour_edited("window-accent".into(), "#ff0000".into());
        f.b().invoke_colour_committed("window-accent".into());
        f.pump();
        let mut want = String::new();
        LookCtl::with_current(|l| {
            want = l
                .current_look()
                .chrome
                .vars
                .get("--p-accent")
                .cloned()
                .unwrap_or_default();
        });
        let now = f.theme().get_accent();
        assert_ne!(now, accent, "scale {s}: the accent changed at once");
        assert_eq!(
            now,
            crate::chrome_apply::colour(&want),
            "scale {s}: the window wears the picked accent ({want})"
        );
        assert!(now.red() > 200 && now.green() < 40, "scale {s}: red");
        f.still_open("the accent");

        // A picked Background is worn at once (colours without themes, 2026-12-21: no theme to pick).
        let ground = f.theme().get_ground();
        f.b()
            .invoke_colour_edited("window-background".into(), "#f6f4ee".into());
        f.b().invoke_colour_committed("window-background".into());
        f.pump();
        assert_ne!(
            f.theme().get_ground(),
            ground,
            "scale {s}: the picked ground is worn at once"
        );
        assert!(f.theme().get_light(), "scale {s}: and it is light");
        f.still_open("the background");
    }
}

/// Rule 1807: a colour menu is Flare's own menu and paints in the colours in force. With the light Paper Background
/// picked from the Background menu, the open Accent menu's fill is the light look's menu fill, read in its pixels
/// (never a white system menu, never the dark fill of Flare's own look).
#[test]
fn a_colour_menu_paints_in_the_colours_in_force() {
    use flare_theme::named_colours::{ColourRow, named_colour};
    for s in [1.0f32, 2.0] {
        let f = Fx::new(s);
        f.page("appearance");
        let dark = f.theme().get_side_flat();
        let paper = named_colour(ColourRow::Background, "paper").expect("Paper");
        f.choose("window-background", "paper");
        assert_eq!(
            flare_settings::window_colours::BACKGROUND
                .get(&f.prefs)
                .as_deref(),
            Some(paper.as_str())
        );
        assert!(f.theme().get_light(), "scale {s}: the light look is worn");
        let fill = f.theme().get_side_flat();
        assert_ne!(fill, dark, "scale {s}: the menu fill follows the look");
        f.b()
            .invoke_select_open_request("window-accent".into(), 300.0, 120.0, 200.0, 32.0);
        f.pump();
        assert!(f.b().get_select_open(), "scale {s}: the menu is open");
        let (x, y, w, h) = (
            f.b().get_select_x(),
            f.b().get_select_y(),
            f.b().get_select_w(),
            f.b().get_select_h(),
        );
        assert!(w > 0.0 && h > 0.0, "scale {s}: the menu has a size");
        let frame = f.h.render();
        // Inside the menu, right of every name and clear of its border: the menu's own fill.
        let px = frame.px(((x + w - 6.0) * s) as u32, ((y + h / 2.0) * s) as u32);
        let want = [fill.red(), fill.green(), fill.blue(), 255];
        assert!(
            crate::ui_harness::Frame::near(px, want, 3),
            "scale {s}: the menu paints the look's fill {want:?}, not {px:?}"
        );
        f.b().invoke_select_dismissed();
        f.pump();
        f.still_open("the colour menu");
    }
}

/// The terminal font rows: the grid's cells change size at once.
#[test]
fn the_terminal_font_rows_reach_the_grid_while_settings_is_open() {
    for s in SCALES {
        let f = Fx::new(s);
        f.page("terminal");
        let cell = f.grid.borrow().metrics().cell_h;
        f.choose("term-font", "150");
        let bigger = f.grid.borrow().metrics().cell_h;
        assert!(
            bigger > cell,
            "scale {s}: the cells grew at once ({cell} to {bigger})"
        );
        f.still_open("the text size");
    }
}

/// The caret rows (rule 1233): the shape and the blink reach the grid at once.
#[test]
fn the_caret_rows_reach_the_grid_while_settings_is_open() {
    use flare_render::grid::CaretShape;
    for s in SCALES {
        let f = Fx::new(s);
        f.page("terminal");
        assert_eq!(
            f.grid.borrow().caret_setting(),
            (CaretShape::Block, true),
            "scale {s}: a blinking block until chosen"
        );
        f.choose("term-caret", "pill");
        assert_eq!(
            f.prefs.get("flare.term.caretShape").as_deref(),
            Some("pill")
        );
        assert_eq!(
            f.grid.borrow().caret_setting(),
            (CaretShape::Pill, true),
            "scale {s}"
        );
        f.switch("term-caret-blink", false);
        assert_eq!(
            f.grid.borrow().caret_setting(),
            (CaretShape::Pill, false),
            "scale {s}"
        );
        f.choose("term-caret", "bar");
        assert_eq!(
            f.grid.borrow().caret_setting(),
            (CaretShape::Bar, false),
            "scale {s}"
        );
        f.still_open("the caret");
    }
}

/// Command help: switched off, its button leaves the window at once.
#[test]
fn command_help_goes_while_settings_is_open() {
    for s in SCALES {
        let f = Fx::new(s);
        f.page("terminal");
        assert!(f.h.comp.get_help_visible(), "scale {s}");
        f.switch("help-enabled", false);
        assert!(!f.h.comp.get_help_visible(), "scale {s}: gone at once");
        f.still_open("command help");
    }
}

/// The Diagnostics rows: detailed logging switches at once, and Mark a problem stamps the log now.
#[test]
fn the_diagnostics_rows_act_while_settings_is_open() {
    for s in SCALES {
        let f = Fx::new(s);
        f.page("diagnostics");
        assert!(!f.diag.verbose(), "scale {s}");
        f.switch("diag-verbose", true);
        assert!(
            f.diag.verbose(),
            "scale {s}: detailed logging is on at once"
        );
        f.b().invoke_row_button("diag-mark".into(), "mark".into());
        f.pump();
        assert_eq!(f.diag.marks(), 1, "scale {s}: the moment is stamped");
        f.still_open("the diagnostics rows");
    }
}

/// The drawn row with this id on the page in front, if any.
fn drawn_row(f: &Fx, id: &str) -> Option<crate::SetRow> {
    use slint::Model;
    let sections = f.b().get_sections();
    (0..sections.row_count())
        .filter_map(|i| sections.row_data(i))
        .flat_map(|s| {
            let rows = s.rows;
            (0..rows.row_count())
                .filter_map(|j| rows.row_data(j))
                .collect::<Vec<_>>()
        })
        .find(|r| r.id.as_str() == id)
}

/// Rule 1819: Settings > Tabs > Second line is picked on the page and kept, and the row stays open when the profile
/// still stores horizontal tabs, which are gone (issue #355). `FLARE_SAVE_SECOND_LINE_PNG=<dir>` saves the page.
#[test]
fn the_second_line_is_picked_in_settings() {
    let key = "flare.window.tabLine";
    for s in [1.0_f32, 1.5] {
        let f = Fx::new(s);
        f.prefs.set("flare.window.tabLayout", "horizontal");
        f.page("tabs");
        f.pump();
        for word in ["context", "hidden"] {
            let row = drawn_row(&f, "tab-line").expect("the row");
            assert!(!row.off, "scale {s}");
            assert_eq!(row.sub.as_str(), "Shown under each tab name.");
            f.choose("tab-line", word);
            assert_eq!(f.prefs.get(key).as_deref(), Some(word), "scale {s}");
            let row = drawn_row(&f, "tab-line").expect("the row");
            assert_eq!(row.value.as_str(), word, "scale {s}");
        }
        if let Ok(dir) = std::env::var("FLARE_SAVE_SECOND_LINE_PNG") {
            let name = format!("settings-tabs-{}.png", (s * 100.0) as u32);
            f.h.render()
                .save_png(&std::path::Path::new(&dir).join(name))
                .unwrap();
        }
        f.still_open("the second line");
    }
}

/// Rule 1470 (Max, 2026-12-05): "Recent folders shown" is a stepper from 1 to 30 showing 5, and "Hide folders open in
/// a tab" a switch that is off. The stepper's buttons and a typed number are stored clamped (words change nothing),
/// the switch flips, and the page draws what is stored, all with Settings open. At 100% and 150%.
/// `FLARE_SAVE_RECENT_PNG=<dir>` saves the Terminal page before and after.
#[test]
fn the_recent_folder_rows_apply_while_settings_is_open() {
    use flare_settings::new_tab::{hide_open_folders, recent_shown};
    for s in [1.0_f32, 1.5] {
        let f = Fx::new(s);
        f.page("terminal");
        let save = |tag: &str| {
            if let Ok(dir) = std::env::var("FLARE_SAVE_RECENT_PNG") {
                let name = format!("settings-terminal-{tag}-{}.png", (s * 100.0) as u32);
                f.h.render()
                    .save_png(&std::path::Path::new(&dir).join(name))
                    .unwrap();
            }
        };
        let row = drawn_row(&f, "recent-shown").expect("the count row is drawn");
        assert_eq!(row.kind, crate::SetKind::Stepper, "scale {s}");
        assert_eq!((row.num, row.num_min, row.num_max), (5, 1, 30));
        assert_eq!(row.label.as_str(), "Recent folders shown");
        let hide = drawn_row(&f, "recent-hide-open").expect("the hide row is drawn");
        assert_eq!(hide.kind, crate::SetKind::Switch);
        assert!(!hide.on, "scale {s}: off by default");
        save("default");

        f.b().invoke_row_slide("recent-shown".into(), 6);
        f.pump();
        assert_eq!(recent_shown(&f.prefs), 6, "scale {s}: plus stores 6");
        for (typed, kept) in [("12", 12), ("99", 30), ("abc", 30), ("0", 1), ("30", 30)] {
            f.b().invoke_row_text("recent-shown".into(), typed.into());
            f.pump();
            assert_eq!(recent_shown(&f.prefs), kept, "scale {s}: typed {typed}");
        }
        assert_eq!(drawn_row(&f, "recent-shown").unwrap().num, 30);
        f.switch("recent-hide-open", true);
        assert!(hide_open_folders(&f.prefs), "scale {s}");
        assert!(drawn_row(&f, "recent-hide-open").unwrap().on);
        save("changed");
        f.still_open("the recent folder rows");
    }
}

/// Review of #370: the stepper drawn on the Terminal page, driven by the pointer and the keys. Every change draws the
/// page again, so this holds that nothing is lost to the rebuild: a number typed without Enter is stored at once and
/// survives a change on another row, the second key of "12" still lands in the field, and Space on the plus steps
/// twice in a row. At 100% and 150%.
#[test]
fn the_recent_count_stepper_takes_clicks_and_keys_across_rebuilds() {
    use flare_settings::new_tab::{hide_open_folders, recent_shown};
    for s in [1.0_f32, 1.5] {
        let f = Fx::new(s);
        f.page("terminal");
        // The shell list comes from a worker and adds the Default shell row above, which moves the stepper down: wait
        // for it, so the clicks below land where the stepper stays.
        let start = std::time::Instant::now();
        while drawn_row(&f, "term-shell").is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "scale {s}: the shell list never came"
            );
            std::thread::sleep(Duration::from_millis(10));
            f.pump();
        }
        // A drawn frame lays the page out, and the stepper reports where it landed.
        let _ = f.h.render();
        f.h.advance(0);
        let (x, y) = (f.b().get_stepper_x(), f.b().get_stepper_y());
        assert!(x > 0.0 && y > 0.0, "scale {s}: the stepper is at {x},{y}");
        let mid = y + 16.0;
        let (minus, field, plus) = (x + 16.0, x + 54.0, x + 108.0 - 16.0);
        let type_keys = |keys: &str| {
            for k in keys.chars() {
                f.h.key_text(&k.to_string());
                f.pump();
            }
        };

        f.h.click(plus, mid);
        f.pump();
        assert_eq!(recent_shown(&f.prefs), 6, "scale {s}: plus");
        f.h.click(minus, mid);
        f.pump();
        f.h.click(minus, mid);
        f.pump();
        assert_eq!(recent_shown(&f.prefs), 4, "scale {s}: minus twice");

        // Type 12 with no Enter: each key lands in the field the rebuild made, and the number is stored at once.
        f.h.click(field, mid);
        f.pump();
        f.h.key_with(false, true, "a");
        f.pump();
        type_keys("12");
        assert_eq!(recent_shown(&f.prefs), 12, "scale {s}: typed 12");
        // A change on another row draws the page again; 12 stays.
        f.switch("recent-hide-open", true);
        assert!(hide_open_folders(&f.prefs));
        assert_eq!(
            recent_shown(&f.prefs),
            12,
            "scale {s}: kept after the switch"
        );
        assert_eq!(drawn_row(&f, "recent-shown").unwrap().num, 12);

        // Tab to the plus, then Space twice: the plus keeps the keys after each rebuild.
        f.h.click(field, mid);
        f.pump();
        type_keys("\t  ");
        assert_eq!(
            recent_shown(&f.prefs),
            14,
            "scale {s}: Space twice on the plus"
        );
        // Shift+Tab back to the field, select all, and a big number is clamped.
        f.h.key_with(true, false, "\t");
        f.pump();
        f.h.key_with(false, true, "a");
        f.pump();
        type_keys("99\n");
        assert_eq!(recent_shown(&f.prefs), 30, "scale {s}: clamped");
        f.still_open("the stepper");
    }
}

/// The sweep's guard: every key a row stores and the look, the help panel and the dictation
/// controller do not own reaches the tab view's own listener, so a row added later is live too.
/// The owned keys are checked from the other side: the look keys are heard as a look change, and
/// none of them is also taken by the generic refresh.
#[test]
fn every_other_row_key_reaches_the_main_window() {
    let f = Fx::new(1.0);
    let owned: BTreeSet<&str> = flare_settings::look::LOOK_KEYS
        .iter()
        .chain(flare_settings::agent_prefs::AGENT_LOOK_KEYS.iter())
        .chain(flare_settings::help_prefs::HELP_KEYS.iter())
        .chain(flare_dictation::prefs::KEYS.iter())
        .copied()
        .collect();
    let keys: BTreeSet<&str> = flare_settings::rows::all_rows()
        .flat_map(|r| r.keys.iter().copied())
        .filter(|k| !owned.contains(k))
        .collect();
    // The sidebar has no row of its own: the tab switch order row names its keys (issue #355).
    for key in ["flare.window.sidebar", "flare.window.sidebarWidth"] {
        assert!(keys.contains(key), "{key}");
    }
    let heard = |f: &Fx, want: fn(&UiMsg) -> bool| f.q.lock().unwrap().iter().any(want);
    for key in keys {
        f.pump();
        f.q.lock().unwrap().clear();
        f.prefs.set(key, "x");
        assert!(
            heard(&f, |m| matches!(m, UiMsg::PrefsChanged)),
            "{key}: the main window hears it"
        );
    }
    // The look keys are the window's own through the look message, not the generic refresh.
    for key in flare_settings::look::LOOK_KEYS
        .iter()
        .chain(flare_settings::agent_prefs::AGENT_LOOK_KEYS.iter())
    {
        f.pump();
        f.q.lock().unwrap().clear();
        f.prefs.set(key, "x");
        assert!(
            heard(&f, |m| matches!(m, UiMsg::LookChanged)),
            "{key}: the window hears it as a look change"
        );
        assert!(
            !heard(&f, |m| matches!(m, UiMsg::PrefsChanged)),
            "{key}: and the generic refresh does not also take it"
        );
    }
    // The help and dictation groups are named, so a key moved between owners is a deliberate edit.
    assert_eq!(flare_settings::help_prefs::HELP_KEYS.len(), 3);
    assert_eq!(flare_dictation::prefs::KEYS.len(), 11);
}

/// Pumps until `done` (the accounts' workers answer through the queue).
fn wait(f: &Fx, what: &str, done: impl Fn() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(std::time::Instant::now() < end, "no {what} within 5 s");
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code only
        f.pump();
    }
    f.pump();
}

/// Picks `label` in the row's own menu.
fn pick_in_menu(f: &Fx, row: &str, label: &str) {
    use slint::Model;
    f.b()
        .invoke_row_menu_request(row.into(), 600.0, 200.0, 24.0, 24.0);
    f.pump();
    let at = f
        .b()
        .get_row_menu_rows()
        .iter()
        .position(|r| r.label == label)
        .unwrap_or_else(|| panic!("{label} in the menu of {row}"));
    f.b().invoke_row_menu_picked(at as i32);
    f.pump();
}

/// Rules 1600, 1601 and 1606, by the page's own controls: Remove on the default account in use asks, "Remove and sign
/// out" signs out and the next account is in use; with Codex's only account gone its section says "No account" and
/// adds one; a login two rows share is said. `FLARE_ACCOUNTS_SHOTS=<folder>` saves the three pictures.
#[test]
fn the_default_account_is_removed_from_the_page() {
    use crate::accounts::{DEFAULT_ID, FakeIo};
    use flare_settings::page::accounts::{EMPTY_PREFIX, REMOVE_BUTTON};
    let shots = std::env::var("FLARE_ACCOUNTS_SHOTS")
        .ok()
        .map(std::path::PathBuf::from);
    for s in [1.0_f32, 1.5] {
        let f = Fx::new(s);
        let shot = |name: &str| {
            if let Some(dir) = &shots {
                std::fs::create_dir_all(dir).expect("the folder"); // sync-ok: test code only
                let pct = (s * 100.0) as u32;
                f.h.render()
                    .save_png(&dir.join(format!("{name}-{pct}.png")))
                    .unwrap();
            }
        };
        let io = Arc::new(FakeIo::sample(std::path::PathBuf::from("prof")));
        let post: Post = {
            let q = f.q.clone();
            Arc::new(move |m| q.lock().unwrap().push_back(m))
        };
        let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
            io.clone(),
            post,
        )));
        f.ctl.borrow_mut().set_accounts(hub.clone());
        f._settings.borrow_mut().set_accounts(hub.clone());
        hub.borrow().start();
        f.page("accounts");
        // The next account's login too: one that no read has shown yet is never put in use (rule 1617).
        wait(&f, "read", || {
            let hub = hub.borrow();
            hub.loaded()
                && hub.signed_in("claude", DEFAULT_ID)
                && (hub.store().claude.find("3fa9c2d1")).is_some_and(|a| !a.never_signed())
        });
        hub.borrow_mut().page_shown();
        f._settings.borrow_mut().accounts_changed();
        wait(&f, "check", || {
            let rows = hub.borrow().info().rows;
            rows.iter()
                .all(|r| !matches!(r.status, crate::accounts::Status::Checking))
        });
        let plain = f.h.render();

        let claude = format!("account:claude:{DEFAULT_ID}");
        pick_in_menu(&f, &claude, "Remove account");
        let asked = f.h.render();
        assert!(
            (0..asked.h).any(|y| (0..asked.w).any(|x| plain.px(x, y) != asked.px(x, y))),
            "the question shows"
        );
        shot("settings-remove-default-question");
        f.b()
            .invoke_row_button(claude.as_str().into(), REMOVE_BUTTON.into());
        wait(&f, "sign-out", || {
            hub.borrow().store().claude.find(DEFAULT_ID).is_none()
        });
        assert!(io.calls().contains(&"sign-out claude".to_string()));
        assert_eq!(hub.borrow().store().active_id("claude"), "3fa9c2d1");

        let codex = format!("account:codex:{DEFAULT_ID}");
        pick_in_menu(&f, &codex, "Remove account");
        f.b()
            .invoke_row_button(codex.as_str().into(), REMOVE_BUTTON.into());
        wait(&f, "empty list", || hub.borrow().no_account("codex"));
        shot("settings-no-account");

        // The same login on two rows.
        io.set_read("claude", "5be0a7c4", "work@company.com", "Pro");
        hub.borrow_mut().forget_status("claude", "5be0a7c4");
        hub.borrow_mut().page_shown();
        wait(&f, "new read", || {
            let rows = hub.borrow().info().rows;
            rows.iter().any(|r| !r.note().is_empty())
                && rows
                    .iter()
                    .all(|r| !matches!(r.status, crate::accounts::Status::Checking))
        });
        shot("settings-same-login");
        // The line under the second row moves none of its columns: the logo stays level with the avatar, as in the first
        // row (the avatars' light squares and Claude's orange logos, top to bottom, in their columns).
        let img = f.h.render();
        let middles = |x0: f32, x1: f32, is: &dyn Fn([u8; 4]) -> bool| {
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for y in 0..img.h {
                if !(f.h.phys(x0)..f.h.phys(x1)).any(|x| is(img.px(x, y))) {
                    continue;
                }
                match runs.last_mut() {
                    // The logo's thin rays leave gaps of a few px; two rows are 52 px apart.
                    Some(r) if y - r.1 < f.h.phys(10.0) => r.1 = y,
                    _ => runs.push((y, y)),
                }
            }
            let mid = |r: &(u32, u32)| (r.0 + r.1) as f32 / 2.0;
            runs.iter().map(mid).collect::<Vec<f32>>()
        };
        let avatars = middles(304.0, 328.0, &|p| p[..3].iter().all(|c| *c > 200));
        let logos = middles(491.0, 505.0, &|p| {
            crate::ui_harness::Frame::near(p, [217, 119, 87, 255], 12)
        });
        assert_eq!(logos.len(), 2, "scale {s}: {logos:?}");
        // The first light run is the page's title.
        for (a, l) in avatars.iter().skip(1).zip(&logos) {
            assert!((a - l).abs() <= 2.0 * s, "scale {s}: {avatars:?} {logos:?}");
        }

        // Last: its sign-in tab comes to the front.
        f.b()
            .invoke_row_button(format!("{EMPTY_PREFIX}codex").into(), "add".into());
        assert_eq!(hub.borrow().store().codex.adding.len(), 1, "Add account");
        assert!(hub.borrow().no_account("codex"), "not before its sign-in");
        crate::accounts::set_active_dir("claude", None);
        crate::accounts::set_active_dir("codex", None);
    }
}

/// The accounts of the sample in the window and in Settings, read and with their status known; `work` has 26% of its
/// week used.
fn with_accounts(f: &Fx) -> (crate::accounts_page::Hub, Arc<crate::accounts::FakeIo>) {
    let io = Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.usages.lock().unwrap().push((
        WORK.into(),
        crate::auto_switch::Reading {
            five_hour: Some(100),
            weekly: Some(26),
            fable: None,
        },
    ));
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    f._settings.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    wait(f, "read", || {
        let h = hub.borrow();
        h.loaded() && h.signed_in("claude", crate::accounts::DEFAULT_ID)
    });
    (hub, io)
}

const WORK: &str = "3fa9c2d1";

/// Claude's own source answers for the account in use with `used` percent of the week used.
fn claude_told(f: &Fx, used: f32) {
    let now = crate::usage_feed::unix_now();
    let limit = |used| {
        Some(crate::usage_feed::Limit {
            used,
            resets_at: now + 2 * 86_400,
        })
    };
    let a = crate::usage_api::ApiAnswer {
        account: 0,
        at_unix: now,
        result: Ok(crate::usage_api::ClaudeReading {
            report: crate::usage_feed::Report {
                five_hour: limit(100.0),
                weekly: limit(used),
                models: None,
            },
            ..Default::default()
        }),
        retry_unix: now + 120,
    };
    f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(a));
    f.pump();
}

/// The drawn Weekly limit of an account's row: its words, its second line and its percent.
fn week_of(f: &Fx, id: &str) -> (String, String, i32) {
    use slint::Model;
    let sections = f.b().get_sections();
    let row = sections
        .iter()
        .flat_map(|s| s.rows.iter().collect::<Vec<_>>())
        .find(|r| r.id == format!("account:{id}"))
        .unwrap_or_else(|| panic!("the row of {id}"));
    let w = row.week;
    (w.text.to_string(), w.sub.to_string(), w.used)
}

/// How often any account was asked for its usage.
fn usage_calls(io: &crate::accounts::FakeIo) -> usize {
    io.calls()
        .iter()
        .filter(|c| c.starts_with("usage "))
        .count()
}

/// The page's Weekly limit column, with the sidebar collapsed (no quick view on screen): the accounts are asked only
/// while the page shows, the one in use by its own source and the others one at a time, and never twice within the pace
/// they have.
#[test]
fn the_accounts_page_shows_what_is_used_and_asks_only_while_it_shows() {
    let f = Fx::new(1.0);
    let (_hub, io) = with_accounts(&f);
    f.page("agents");
    claude_told(&f, 50.0);
    assert_eq!(usage_calls(&io), 0, "another page asks nothing");
    f.page("accounts");
    assert_eq!(
        week_of(&f, "claude:default"),
        ("\u{2013}".into(), "Asking".into(), -1),
        "the source did not run on the other page, so its late answer was dropped"
    );
    wait(&f, "the other account", || {
        week_of(&f, "claude:3fa9c2d1").2 == 26
    });
    let (text, sub, _) = week_of(&f, "claude:3fa9c2d1");
    assert_eq!(text, "26% used");
    assert!(sub.starts_with("Resets "), "{sub}");
    claude_told(&f, 78.4);
    assert_eq!(week_of(&f, "claude:default").0, "78% used");
    // Signed out, as its status says; it has its try too, and then its pace holds it.
    wait(&f, "the sign-in words", || {
        week_of(&f, "claude:5be0a7c4").0 == "Sign in to see it"
    });
    wait(&f, "both tries", || usage_calls(&io) == 2);
    // Left and opened again within the minute: no second call, and the numbers are there at once.
    f.page("agents");
    f.page("accounts");
    assert_eq!(week_of(&f, "claude:3fa9c2d1").2, 26);
    f.ctl.borrow_mut().quick_redraw();
    f.pump();
    assert_eq!(usage_calls(&io), 2);
    // Gone from the page: the source of the account in use stops too.
    f.page("agents");
    claude_told(&f, 10.0);
    f.page("accounts");
    assert_eq!(week_of(&f, "claude:default").0, "78% used");
}

/// In the smallest window the columns stay apart: a long email, a long plan and "100% used" are cut or fit before the
/// next column.
#[test]
fn the_accounts_columns_stay_apart_in_the_smallest_window() {
    for s in [1.0_f32, 1.5, 2.25] {
        let f = Fx::wide(s, 560);
        let (_hub, io) = with_accounts(&f);
        io.usages.lock().unwrap()[0].1.weekly = Some(100);
        f.page("accounts");
        wait(&f, "the reading", || {
            week_of(&f, "claude:3fa9c2d1").0 == "100% used"
        });
        let _ = f.h.render(); // the first frame settles the layout
        let img = f.h.render();
        // The card is 464 px wide from x 76; the rows of the work account and of agy. The Status mark stands 4 px left of
        // its column, so there the look is at 12 px before it.
        let (left, w) = (76.0, 464.0);
        for (row, y0, y1) in [("work", 222.0, 264.0), ("agy", 378.0, 420.0)] {
            for (gap, x0) in [
                ("AI", w - 338.0),
                ("Plan", w - 312.0),
                ("Weekly limit", w - 246.0),
                ("Status", w - 140.0 - 6.0),
            ] {
                let ground = img.px(f.h.phys(left + x0 - 6.0), f.h.phys(y0));
                for x in f.h.phys(left + x0 - 6.5)..f.h.phys(left + x0 - 3.5) {
                    for y in f.h.phys(y0)..f.h.phys(y1) {
                        assert_eq!(img.px(x, y), ground, "@{s} {row} before {gap}: {x},{y}");
                    }
                }
            }
        }
    }
}

/// The page found by a word in Settings' search asks like the page picked in the list.
#[test]
fn the_accounts_page_found_by_search_asks_too() {
    let f = Fx::new(1.0);
    let (_hub, io) = with_accounts(&f);
    f.b().invoke_find_edited("add account".into());
    f.b().invoke_find_key("Enter".into(), false);
    f.pump();
    assert_eq!(f._settings.borrow().current_page(), "accounts");
    wait(&f, "the other account", || {
        week_of(&f, "claude:3fa9c2d1").2 == 26
    });
    assert!(usage_calls(&io) > 0);
}

/// The user's own choice holds: with the usage off, or the AI hidden, the page asks nothing and says why there is no
/// number. A number that is there still shows, and turned on again the page asks at once.
#[test]
fn with_the_usage_off_the_accounts_page_asks_nothing_and_says_so() {
    for key in ["on", "hidden"] {
        let f = Fx::new(1.0);
        let set = |off: bool| {
            if key == "on" {
                flare_settings::quick_view::set_quickview_on(&f.prefs, !off);
            } else {
                let hidden = if off {
                    vec!["claude".to_string()]
                } else {
                    vec![]
                };
                flare_settings::quick_view::set_hidden_ais(&f.prefs, &hidden);
            }
            f.pump();
        };
        set(true);
        let (_hub, io) = with_accounts(&f);
        f.page("accounts");
        claude_told(&f, 50.0);
        for _ in 0..5 {
            f.ctl.borrow_mut().quick_redraw();
            f.pump();
        }
        assert_eq!(usage_calls(&io), 0, "{key}");
        for id in ["claude:default", "claude:3fa9c2d1"] {
            let want = ("Usage is off".into(), "Turn it on in Agents".into(), -1);
            assert_eq!(week_of(&f, id), want, "{key}");
        }
        set(false);
        wait(&f, "the other account", || {
            week_of(&f, "claude:3fa9c2d1").2 == 26
        });
        set(true);
        assert_eq!(week_of(&f, "claude:3fa9c2d1").2, 26, "{key}: it is there");
    }
}

/// `FLARE_ACCOUNTS_SHOTS=<folder>` saves the page with every state, dark and light, at 100 and 225 percent, and in the
/// smallest window.
#[test]
fn screenshots_of_what_is_used_on_the_accounts_page() {
    let Ok(dir) = std::env::var("FLARE_ACCOUNTS_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder"); // sync-ok: test code only
    for (name, w) in [
        ("settings", 1200),
        ("settings-1000", 1000),
        ("settings-small", 560),
    ] {
        for light in [false, true] {
            for s in [1.0_f32, 2.25] {
                let f = Fx::wide(s, w);
                if light {
                    let paper = flare_theme::preset::find_preset("paper").expect("the light one");
                    f.page("appearance");
                    for (row, colour) in
                        [("window-background", paper.bg), ("window-text", paper.fg)]
                    {
                        f.b().invoke_colour_edited(row.into(), colour.into());
                        f.b().invoke_colour_committed(row.into());
                        f.pump();
                    }
                }
                let (hub, io) = with_accounts(&f);
                {
                    let mut u = io.usages.lock().unwrap();
                    u.push((
                        "5be0a7c4".into(),
                        crate::auto_switch::Reading {
                            five_hour: Some(10),
                            weekly: Some(100),
                            fable: None,
                        },
                    ));
                }
                io.set_status("claude", "5be0a7c4", crate::accounts::Status::SignedIn);
                f.page("accounts");
                f.pump();
                let pct = (s * 100.0) as u32;
                let theme = if light { "light" } else { "dark" };
                let shot = |what: &str| {
                    let _ = f.h.render(); // the first frame settles the layout
                    f.h.render()
                        .save_png(&dir.join(format!("{name}{what}-{theme}-{pct}.png")))
                        .unwrap();
                };
                shot("-waiting");
                claude_told(&f, 78.0);
                wait(&f, "the readings", || {
                    week_of(&f, "claude:5be0a7c4").2 == 100
                });
                wait(&f, "the checks", || {
                    let rows = hub.borrow().info().rows;
                    rows.iter()
                        .all(|r| !matches!(r.status, crate::accounts::Status::Checking))
                });
                shot("");
            }
        }
    }
}
