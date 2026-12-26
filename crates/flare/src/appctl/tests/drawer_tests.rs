//! The second shell's drawer through the real controller.

use super::key_release_tests::{key_path_with, tap, type_text};
use super::*;
use crate::live::{ScrollDelta, ScrollPhase};
use crate::shell_drawer::{Drawer, DrawerParts, DrawerView, MAIN_MIN, Typing, drawer_options};
use crate::window::{KeyPath, caret_hollow, ime_text, typing_now};
use flare_render::metrics::grid_dims;
use flare_settings::drawer::{drawer_height, set_drawer_height};
use flare_term::fake::FakeState;
use flare_term::session::SessionManager;
use slint::winit_030::EventResult;

fn one_tab() -> Fx {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.pump_until("the restored shell", |f| !f.made_with("C:\\a").is_empty());
    f
}

#[test]
fn the_drawers_key_never_reaches_the_tabs_shell_and_plain_ctrl_j_does() {
    let f = one_tab();
    let main = Arc::clone(&f.made_with("C:\\a")[0]);
    f.drain_writes();
    let before = main.written();
    let j = KeyEvent::new("J", "KeyJ").ctrl().shift();
    assert_eq!(f.key(j.clone()), KeyOutcome::Consumed);
    assert_eq!(f.key(j.held()), KeyOutcome::Consumed);
    f.drain_writes();
    assert_eq!(main.written(), before);
    // A new line in agents and shells.
    assert_eq!(f.key(KeyEvent::new("j", "KeyJ").ctrl()), KeyOutcome::Pty);
}

/// One local tab in `C:\\a` with a running shell, and second shells from a spawner of their own.
struct World {
    f: Fx,
    /// The tab's own shell.
    main: Arc<FakeState>,
    /// What makes the second shells.
    sp: Arc<FakeSpawner>,
    view: Rc<DrawerView>,
    id: String,
}

/// Gives `f` the window's part of the drawer, over fake shells.
pub(super) fn give_drawer(f: &Fx, shells: Vec<ShellDef>) -> (Arc<FakeSpawner>, Rc<DrawerView>) {
    let sp = FakeSpawner::new();
    let view: Rc<DrawerView> = Rc::default();
    let post = Arc::clone(&f.ctl.borrow().deps.post);
    let made = Arc::clone(&sp);
    f.ctl.borrow_mut().set_drawer(DrawerParts {
        make_mgr: Box::new(move || {
            SessionManager::new(
                made.clone(),
                FakeShells::with(shells.clone()),
                drawer_options(Vec::new()),
            )
        }),
        view: Rc::clone(&view),
        waker: Arc::new(move || post(UiMsg::HostWake)),
    });
    (sp, view)
}

fn world() -> World {
    let (f, _h, main) = live(Opts::default());
    let (sp, view) = give_drawer(&f, vec![resume_pwsh()]);
    let id = f.ctl.borrow().front_id().expect("a tab in front");
    World {
        f,
        main,
        sp,
        view,
        id,
    }
}

fn press(f: &Fx) {
    let j = KeyEvent::new("J", "KeyJ").ctrl().shift();
    assert_eq!(f.key(j), KeyOutcome::Consumed);
}

impl World {
    fn shown(&self) -> Option<Arc<TermHandle>> {
        self.view.front.borrow().clone()
    }

    fn read<R>(&self, f: impl FnOnce(&Drawer) -> R) -> Option<R> {
        self.f.ctl.borrow().drawer.read(&self.id, f)
    }

    /// Presses the key and waits for the second shell; its fake process.
    fn open(&self) -> Arc<FakeState> {
        press(&self.f);
        let h = self.shown().expect("the drawer opened");
        self.f
            .pump_until("the second shell", |_| h.shell_id().is_some());
        self.sp.made().pop().expect("a second shell")
    }

    /// The second shell prints `text`, and all it reported has been taken in.
    fn second_says(&self, text: &str) {
        let shell = self.sp.made().pop().expect("a second shell");
        shell.feed(format!("{text}\x1b]9;9;C:\\sub\x07").as_bytes());
        self.f.pump_until("what it said", |_| {
            self.read(|d| d.cwd == "C:\\sub") == Some(true)
        });
    }
}

#[test]
fn it_opens_in_the_tabs_folder_with_the_default_shell_and_takes_the_keys() {
    let (f, _h, _main) = live(Opts::default());
    let cmd = ShellDef {
        id: "cmd".to_string(),
        name: "Command Prompt".to_string(),
        exe: "cmd.exe".to_string(),
        args: Vec::new(),
    };
    let (sp, view) = give_drawer(&f, vec![resume_pwsh(), cmd]);
    f.prefs.set("flare.term.shell", "cmd");
    let id = f.ctl.borrow().front_id().unwrap();
    assert!(f.ctl.borrow_mut().model.set_cwd(&id, "C:\\b"));
    press(&f);
    f.pump_until("the second shell", |_| !sp.made().is_empty());
    let spec = sp.made()[0].spec();
    assert_eq!(spec.cwd, "C:\\b", "the tab's folder now");
    assert_eq!(spec.exe, "cmd.exe");
    f.h.advance(0);
    assert_eq!((spec.cols, spec.rows), drawer_cells(&f), "born at its size");
    let shown = view.front.borrow().as_ref().map(|h| h.id().to_string());
    assert_eq!(shown, Some(format!("{id}+shell")));
    assert!(view.keys.get());
    assert!(f.ctl.borrow().drawer_open_for_front());
}

#[test]
fn without_the_windows_part_nothing_opens() {
    let (f, _h, _main) = live(Opts::default());
    // The shells in the tab's folder, where a second one would be: the restore also warms a spare elsewhere, late.
    let before = f.made_with("C:\\a").len();
    press(&f);
    f.pump();
    assert!(!f.ctl.borrow().drawer_open_for_front());
    assert_eq!(f.made_with("C:\\a").len(), before);
}

#[test]
fn a_second_press_hides_it_and_a_third_shows_the_same_shell() {
    let w = world();
    let shell = w.open();
    let first = w.shown().unwrap();
    press(&w.f);
    w.f.pump();
    assert!(w.shown().is_none());
    assert!(!w.view.keys.get(), "the tab's own terminal has the keys");
    assert!(!shell.killed(), "it runs on");
    press(&w.f);
    assert!(Arc::ptr_eq(&w.shown().unwrap(), &first));
    assert!(w.view.keys.get());
    w.f.pump();
    assert_eq!(w.sp.made().len(), 1);
}

#[test]
fn an_exit_in_it_closes_only_the_drawer() {
    let w = world();
    let shell = w.open();
    shell.exit(0);
    w.f.pump_until("the drawer to go", |_| w.shown().is_none());
    assert!(!w.view.keys.get());
    assert_eq!(w.f.rows(), 1);
    assert!(!w.main.killed());
    // The next open starts a new one, under the same name.
    w.open();
    assert_eq!(w.sp.made().len(), 2);
    // One that ended while hidden is not shown again.
    press(&w.f);
    w.sp.made()[1].exit(0);
    w.f.pump_until("the hidden one to go", |_| w.read(|_| ()).is_none());
    w.open();
    assert_eq!(w.sp.made().len(), 3);
}

#[test]
fn a_start_that_failed_stays_readable_and_the_next_open_tries_again() {
    let w = world();
    w.sp.fail_next_spawn();
    press(&w.f);
    w.f.pump_until("the failure", |_| w.read(|d| d.failed) == Some(true));
    let h = w.shown().expect("the drawer stays");
    assert!(
        h.screen_tail(4)
            .iter()
            .any(|r| r.contains("Could not start the shell."))
    );
    assert!(w.sp.made().is_empty());
    press(&w.f);
    assert!(w.shown().is_none());
    assert!(w.read(|_| ()).is_none(), "nothing is kept of it");
    w.open();
    assert_eq!(w.sp.made().len(), 1);
}

#[test]
fn closing_a_plain_tab_ends_both_unasked_whatever_runs_in_the_second() {
    let w = world();
    let shell = w.open();
    w.second_says(TITLE_IDLE);
    w.f.ctl.borrow_mut().request_close(&w.id);
    assert!(!w.f.h.comp.get_dialog_open(), "no question");
    assert_eq!(w.f.rows(), 0);
    assert!(w.shown().is_none());
    w.f.pump_until("both to be killed", |_| shell.killed() && w.main.killed());
}

#[test]
fn an_agent_tab_asks_as_before_and_then_ends_both() {
    let w = world();
    let shell = w.open();
    w.f.claude_in("C:\\a");
    w.f.ctl.borrow_mut().request_close(&w.id);
    assert!(w.f.h.comp.get_dialog_open());
    assert!(!shell.killed());
    w.f.h.comp.invoke_dialog_confirm();
    w.f.pump_until("both to be killed", |_| shell.killed() && w.main.killed());
    assert_eq!(w.f.rows(), 0);
}

#[test]
fn the_end_of_the_tabs_own_shell_ends_the_second() {
    let w = world();
    let shell = w.open();
    w.main.exit(0);
    w.f.pump_until("the tab to close", |f| f.rows() == 0);
    assert!(w.shown().is_none());
    w.f.pump_until("the second to be killed", |_| shell.killed());
}

#[test]
fn a_remote_tab_a_hidden_session_and_no_tab_have_none() {
    let f = fx_with(Opts {
        saved: vec![("/Users/max/proj", None)],
        saved_remote: vec![0],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let (sp, view) = give_drawer(&f, vec![resume_pwsh()]);
    f.pump_until("the remote session", |f| {
        let h = f.ctl.borrow().front_handle();
        h.is_some_and(|h| h.shell_id().is_some())
    });
    press(&f);
    f.pump();
    assert!(view.front.borrow().is_none());
    assert!(sp.made().is_empty());

    let f = fx();
    f.start_restore_and_wait();
    let (sp, view) = give_drawer(&f, vec![resume_pwsh()]);
    {
        let mut c = f.ctl.borrow_mut();
        let id = c.model.open_hidden("C:\\hid", "Mac Mini", None, None, 0);
        c.deps.host.spawn_hidden(&id, "C:\\hid", None, None, None);
    }
    f.wait_made("C:\\hid");
    press(&f);
    f.pump();
    assert!(view.front.borrow().is_none());
    assert!(sp.made().is_empty());
}

#[test]
fn settings_shows_none_and_leaves_the_tabs_own_as_it_was() {
    let w = world();
    let shell = w.open();
    w.f.ctl.borrow_mut().toggle_settings();
    assert!(w.shown().is_none());
    assert!(!w.view.keys.get());
    press(&w.f);
    w.f.pump();
    assert!(w.shown().is_none(), "the key does nothing there");
    assert_eq!(w.read(|d| d.open), Some(true));
    w.f.ctl.borrow_mut().toggle_settings();
    assert!(w.shown().is_some());
    assert!(w.view.keys.get());
    assert!(!shell.killed());
    assert_eq!(w.sp.made().len(), 1);
}

#[test]
fn each_tab_has_its_own_and_keeps_where_the_keys_were() {
    let w = world();
    w.open();
    w.f.ctl.borrow_mut().keys_to_main();
    assert!(w.shown().is_some());
    assert!(!w.view.keys.get());
    let b = w.f.ctl.borrow_mut().open_folder("C:\\b");
    assert!(w.shown().is_none(), "the new tab has none open");
    let main_b = w.f.ctl.borrow().front_handle().expect("the new tab");
    w.f.pump_until("its shell", |_| main_b.shell_id().is_some());
    press(&w.f);
    let shown = w.shown().map(|h| h.id().to_string());
    assert_eq!(shown, Some(format!("{b}+shell")));
    assert!(w.view.keys.get());
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    let shown = w.shown().map(|h| h.id().to_string());
    assert_eq!(shown, Some(format!("{}+shell", w.id)));
    assert!(!w.view.keys.get(), "its own terminal had the keys");
    w.f.ctl.borrow_mut().drawer_set_keys(true);
    assert!(w.view.keys.get());
}

#[test]
fn a_new_shell_in_the_tab_leaves_the_second_alone() {
    let w = world();
    let shell = w.open();
    {
        let mut c = w.f.ctl.borrow_mut();
        assert!(c.deps.host.respawn_with(&w.id, "C:\\a", None, Vec::new()));
        c.refresh();
    }
    w.f.pump_until("the new shell", |f| {
        let h = f.ctl.borrow().front_handle();
        h.is_some_and(|h| h.shell_id().is_some())
    });
    assert!(w.shown().is_some());
    assert!(!shell.killed());
    assert_eq!(w.sp.made().len(), 1);
}

#[test]
fn nothing_of_it_is_saved_and_a_restore_opens_none() {
    let w = world();
    let saved = |w: &World| tabs_json(&w.f.ctl.borrow().model().saved());
    let before = saved(&w);
    w.open();
    w.second_says("");
    w.f.ctl.borrow_mut().refresh();
    assert_eq!(saved(&w), before);
    w.f.ctl.borrow_mut().end();
    let file = std::fs::read_to_string(w.f.dir.path().join("tabs.json")).unwrap(); // sync-ok: test code only, never the app
    assert!(!file.contains("+shell") && !file.contains("sub"), "{file}");
}

#[test]
fn the_quit_ends_it_and_nothing_opens_after() {
    let w = world();
    let shell = w.open();
    w.f.ctl.borrow_mut().end();
    assert!(w.shown().is_none());
    w.f.pump_until("the second to be killed", |_| shell.killed());
    press(&w.f);
    std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code gives a wrong start time to show
    assert_eq!(w.sp.made().len(), 1);
}

#[test]
fn the_quit_waits_once_for_both_kinds_of_shell() {
    let w = world();
    let shell = w.open();
    w.f.sp.set_late_exit(true);
    w.sp.set_late_exit(true);
    let t = Instant::now();
    w.f.ctl.borrow_mut().end();
    // Room for a busy machine: two waits cannot end before 6 s.
    assert!(
        t.elapsed() < Duration::from_millis(5800),
        "one 3 s wait, not two"
    );
    assert!(shell.killed());
    for m in w.f.sp.made().iter().chain(&w.sp.made()) {
        m.exit(0);
    }
}

#[test]
fn nothing_it_reports_reaches_the_tab() {
    let w = world();
    let flashes = Rc::new(Cell::new(0_u32));
    {
        let c = Rc::clone(&flashes);
        w.f.ctl
            .borrow_mut()
            .set_flash(Rc::new(move || c.set(c.get() + 1)));
    }
    w.open();
    let label = w.f.row(0).label;
    w.second_says(&format!(
        "{TITLE_IDLE}\x07{OSC_QUESTION}\x1b]7501;state=working:app=agy\x1b\\"
    ));
    w.f.ctl.borrow_mut().refresh();
    let row = w.f.row(0);
    assert_eq!((row.agent, row.mark_state), (0, 0));
    assert_eq!(row.label, label);
    assert_eq!(flashes.get(), 0);
    assert!(!w.f.agent_here(&w.id));
    {
        let c = w.f.ctl.borrow();
        assert_eq!(c.model().active().unwrap().cwd, "C:\\a");
        // Nothing that types, reads or reports for the tabs can find it.
        assert_eq!(c.deps.host.live_ids(), std::slice::from_ref(&w.id));
        assert_eq!(c.deps.host.manager().live_pids().len(), 1);
        assert_eq!(c.handles.borrow().len(), 1);
        assert_eq!(c.dictation_front().as_deref(), Some(w.id.as_str()));
        assert!(c.remote_status_tabs().is_empty());
        let listed = c.session_list(None).unwrap().to_string();
        assert!(
            !listed.contains("sub") && !listed.contains("agy"),
            "{listed}"
        );
    }
    // The same from the tab's own shell is heard.
    w.f.claude_in("C:\\a");
    w.main.feed(b"\x07");
    w.f.pump_until("the flash", |_| flashes.get() == 1);
}

#[test]
fn it_wears_the_looks_colours_from_the_start_and_follows_them() {
    use crate::look_ctl::{LookCtl, LookOverrides, LookUi};
    use flare_settings::window_colours::BACKGROUND;
    struct NoUi;
    impl LookUi for NoUi {
        fn apply(&mut self, _: &flare_theme::look::AppliedLook) {}
    }
    let w = world();
    BACKGROUND.set(&w.f.prefs, Some("#203040"));
    let look = LookCtl::with_parts(
        Box::new(NoUi),
        LookStore::new(w.f.prefs.clone()),
        LookOverrides::default(),
        Arc::new(|| {}),
    )
    .install_quiet();
    w.open();
    let h = w.shown().unwrap();
    let wears = |h: &TermHandle| {
        let term = look.borrow().current_look().term;
        h.colours_are(&term.foreground, &term.background)
    };
    assert!(wears(&h), "before its first byte");
    BACKGROUND.set(&w.f.prefs, Some("#f6f4ee"));
    assert!(!wears(&h));
    look.borrow_mut().apply_now();
    assert!(wears(&h));
    LookCtl::uninstall();
}

/// Waits until a new shell has had the size its start sends once more from a helper thread, so that one is not counted
/// later. It is born at `fits` already, so its size alone does not tell.
fn fitted_after_the_start(w: &World, shell: &FakeState, fits: (u16, u16)) {
    w.f.pump_until("the size after the start", |_| shell.resize_calls() > 0);
    assert_eq!((shell.size(), shell.resize_calls()), (fits, 1));
}

/// The columns and rows that fit the drawer on the screen, in the fixture's cells.
fn drawer_cells(f: &Fx) -> (u16, u16) {
    let c = &f.h.comp;
    let m = cell_metrics(&FakeGlyphs::new(8, 16).font_units(), 1.0);
    let (cols, rows) = grid_dims(
        c.get_drawer_phys_width() as u32,
        c.get_drawer_phys_height() as u32,
        &m,
    );
    (cols as u16, rows as u16)
}

/// Takes the drawer's edge and moves it by `dy`; where the pointer is then.
fn take_edge(f: &Fx, dy: f32) -> (f32, f32) {
    let c = &f.h.comp;
    let (x, y) = (c.get_drawer_left() + 200.0, c.get_drawer_edge_y());
    f.h.move_to(x, y);
    f.h.press(x, y, slint::platform::PointerEventButton::Left);
    f.h.move_to(x, y + dy);
    f.h.advance(0);
    assert!(c.get_drawer_splitting(), "the edge is held");
    (x, y + dy)
}

fn let_go(f: &Fx, at: (f32, f32)) {
    f.h.release(at.0, at.1, slint::platform::PointerEventButton::Left);
    f.h.advance(0);
    f.h.advance(0);
    assert!(!f.h.comp.get_drawer_splitting());
}

#[test]
fn the_window_shows_the_drawer_and_its_shell_fits_it_once_after_a_drag() {
    let w = world();
    let c = &w.f.h.comp;
    assert!(!c.get_drawer_open());
    let whole = c.get_grid_phys_height();
    let shell = w.open();
    w.f.h.advance(0);
    assert!(c.get_drawer_shown() && c.get_drawer_keys());
    assert_eq!(c.get_drawer_slot_h(), 240.0);
    assert_eq!(c.get_grid_phys_height(), whole - 240);
    let fits = drawer_cells(&w.f);
    fitted_after_the_start(&w, &shell, fits);
    let calls = shell.resize_calls();
    let at = take_edge(&w.f, -100.0);
    w.f.ctl.borrow_mut().refresh();
    w.f.h.advance(0);
    assert_eq!(drawer_cells(&w.f), fits, "held during the drag");
    assert_eq!(shell.resize_calls(), calls);
    let_go(&w.f, at);
    assert_eq!(drawer_height(&w.f.prefs), 340);
    let higher = drawer_cells(&w.f);
    assert!(higher.1 > fits.1);
    w.f.pump_until("the shell to fit again", |_| shell.size() == higher);
    assert_eq!(shell.resize_calls(), calls + 1, "one fit");
    // The keys go back to the tab's own terminal: the line goes, the drawer stays.
    w.f.ctl.borrow_mut().keys_to_main();
    assert!(c.get_drawer_shown() && !c.get_drawer_keys());
}

#[test]
fn it_is_born_at_the_size_it_is_shown_at_on_every_scale() {
    for scale in [1.0f32, 1.25, 2.25] {
        for height in [333.0, 4000.0] {
            let (f, _h, _main) = live(Opts {
                scale,
                ..Opts::default()
            });
            set_drawer_height(&f.prefs, height);
            let (sp, _view) = give_drawer(&f, vec![resume_pwsh()]);
            f.h.advance(0);
            press(&f);
            f.pump_until("the second shell", |_| !sp.made().is_empty());
            let spec = sp.made()[0].spec();
            f.h.advance(0);
            assert_eq!(
                (spec.cols, spec.rows),
                drawer_cells(&f),
                "scale {scale}, height {height}"
            );
        }
    }
}

/// Gives the controller a font to zoom, over a grid host with cells that follow it.
fn zoomable(w: &World) -> Rc<RefCell<crate::host::GridHost>> {
    use crate::host::{GridHost, GridPainter};
    let grid = Rc::new(RefCell::new(GridHost::new(
        Box::new(FakeGlyphs::new(8, 16)),
        GridPainter::Cpu,
    )));
    grid.borrow_mut().resize(648, 264, 1.0);
    {
        let mut c = w.f.ctl.borrow_mut();
        let cells = Rc::clone(&grid);
        c.deps.term.metrics = Rc::new(move || cells.borrow().metrics());
        let store = LookStore::new(w.f.prefs.clone());
        c.set_font_ctl(FontCtl::new(store, Rc::clone(&grid)));
    }
    grid
}

#[test]
fn a_zoom_fits_the_second_shell_too_and_a_refresh_leaves_it() {
    let w = world();
    let grid = zoomable(&w);
    w.open();
    w.f.h.advance(0);
    let h = w.shown().unwrap();
    let fits = || {
        let c = &w.f.h.comp;
        grid_dims(
            c.get_drawer_phys_width() as u32,
            c.get_drawer_phys_height() as u32,
            &grid.borrow().metrics(),
        )
    };
    let before = h.size();
    assert_eq!(before, fits());
    for _ in 0..4 {
        assert!(w.f.ctl.borrow_mut().zoom_front(1.0));
    }
    assert!(h.size().0 < before.0, "larger cells, fewer columns");
    assert_eq!(h.size(), fits());
    w.f.ctl.borrow_mut().refresh();
    assert_eq!(h.size(), fits());
}

#[test]
fn an_open_drawer_makes_only_its_own_tab_lower() {
    let w = world();
    let c = &w.f.h.comp;
    let grid = zoomable(&w);
    // The window's part: the grid host takes the new size and the controller hears the columns and rows.
    {
        let (ctl, grid) = (Rc::downgrade(&w.f.ctl), Rc::clone(&grid));
        // untimed: a test's window
        c.on_grid_resized(move |gw, gh, scale| {
            let (gw, gh) = (gw as u32, gh as u32);
            grid.borrow_mut().resize(gw, gh, scale);
            let (cols, rows) = grid_dims(gw, gh, &grid.borrow().metrics());
            let ctl = ctl.upgrade().expect("the controller");
            ctl.borrow_mut().on_grid_dims(cols, rows);
        });
    }
    let cells = |height: f32| {
        grid_dims(
            c.get_grid_phys_width() as u32,
            height as u32,
            &grid.borrow().metrics(),
        )
    };
    let low = || cells(c.get_grid_phys_height() as f32);
    let whole = || cells((c.get_drawer_page_h() * c.get_scale()).round());
    let a = w.f.ctl.borrow().front_handle().unwrap();
    w.f.ctl.borrow_mut().open_folder("C:\\b");
    let b = w.f.ctl.borrow().front_handle().expect("the new tab");
    w.f.pump_until("its shell", |_| b.shell_id().is_some());
    w.f.h.advance(0);
    c.invoke_grid_resized(
        c.get_grid_phys_width(),
        c.get_grid_phys_height(),
        c.get_scale(),
    );
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    w.open();
    w.f.h.advance(0);
    assert!(low().1 < whole().1);
    assert_eq!((a.size(), b.size()), (low(), whole()));

    let before = b.size();
    for _ in 0..4 {
        assert!(w.f.ctl.borrow_mut().zoom_front(1.0));
    }
    assert!(b.size().1 < before.1, "larger cells, fewer rows");
    assert_eq!((a.size(), b.size()), (low(), whole()));

    {
        let mut c = w.f.ctl.borrow_mut();
        // A remote viewer sized the tab in front and gives it back: it fits above its drawer.
        assert!(c.deps.host.remote_resize(&w.id, 50, 20));
        c.deps.host.take_size_back(&w.id);
        assert_eq!(a.size(), low());
        // A tab that starts behind it.
        c.deps.host.spawn("behind", "C:\\c", None);
        assert_eq!(c.deps.host.handle("behind").unwrap().size(), whole());
        c.deps.host.kill("behind");
    }

    // Hidden, the tab has the whole page again.
    press(&w.f);
    w.f.h.advance(0);
    assert_eq!((a.size(), b.size()), (whole(), whole()));
}

#[test]
fn its_grid_is_kept_while_any_tab_has_a_second_shell() {
    let w = world();
    assert!(!w.view.any.get());
    w.open();
    assert!(w.view.any.get());
    press(&w.f);
    assert!(w.view.any.get(), "hidden, it runs on");
    w.f.ctl.borrow_mut().request_close(&w.id);
    assert!(!w.view.any.get());
}

#[test]
fn a_hidden_second_shell_is_never_squeezed() {
    let w = world();
    let c = &w.f.h.comp;
    let shell = w.open();
    w.f.h.advance(0);
    let fits = drawer_cells(&w.f);
    fitted_after_the_start(&w, &shell, fits);
    let calls = shell.resize_calls();
    let handle = w.shown().unwrap();
    press(&w.f);
    w.f.h.advance(0);
    assert!(!c.get_drawer_shown());
    assert_eq!(c.get_drawer_phys_height(), 0);
    let size = handle.with_emu_quiet(|e| (e.cols() as u16, e.rows() as u16));
    assert_eq!(size, fits, "it keeps its size out of sight");
    w.f.ctl.borrow_mut().toggle_settings();
    w.f.h.advance(0);
    w.f.ctl.borrow_mut().toggle_settings();
    press(&w.f);
    w.f.h.advance(0);
    assert!(c.get_drawer_shown());
    assert_eq!((shell.size(), shell.resize_calls()), (fits, calls));
}

#[test]
fn the_height_is_every_tabs_and_a_tab_coming_back_fits_it() {
    let w = world();
    let first = w.open();
    w.f.h.advance(0);
    let low = drawer_cells(&w.f);
    w.f.pump_until("the first to fit", |_| first.size() == low);
    w.f.ctl.borrow_mut().open_folder("C:\\b");
    let main_b = w.f.ctl.borrow().front_handle().expect("the new tab");
    w.f.pump_until("its shell", |_| main_b.shell_id().is_some());
    w.f.h.advance(0);
    press(&w.f);
    w.f.h.advance(0);
    let at = take_edge(&w.f, -100.0);
    let_go(&w.f, at);
    assert_eq!(first.size(), low, "not on the screen");
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    w.f.h.advance(0);
    assert_eq!(w.f.h.comp.get_drawer_slot_h(), 340.0);
    let high = drawer_cells(&w.f);
    assert!(high.1 > low.1);
    w.f.pump_until("the first to fit the new height", |_| first.size() == high);
}

#[test]
fn the_height_is_there_after_a_restart_and_the_drawer_is_closed() {
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\a", None)],
            ..Opts::default()
        },
        |p| set_drawer_height(p, 300.0),
    );
    f.start_restore_and_wait();
    f.pump_until("the restored shell", |f| {
        let h = f.ctl.borrow().front_handle();
        h.is_some_and(|h| h.shell_id().is_some())
    });
    let _parts = give_drawer(&f, vec![resume_pwsh()]);
    f.h.advance(0);
    assert!(!f.h.comp.get_drawer_shown());
    press(&f);
    f.h.advance(0);
    assert_eq!(f.h.comp.get_drawer_slot_h(), 300.0);
}

#[test]
fn another_tab_coming_to_the_front_lets_go_of_the_edge_and_keeps_nothing() {
    let w = world();
    w.open();
    w.f.ctl.borrow_mut().open_folder("C:\\b");
    let main_b = w.f.ctl.borrow().front_handle().expect("the new tab");
    w.f.pump_until("its shell", |_| main_b.shell_id().is_some());
    press(&w.f);
    w.f.h.advance(0);
    let at = take_edge(&w.f, -80.0);
    // Its drawer is open too, so the drawer never leaves the screen.
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    w.f.h.advance(0);
    assert!(w.f.h.comp.get_drawer_shown());
    let_go(&w.f, at);
    assert_eq!(drawer_height(&w.f.prefs), 240);
    assert_eq!(w.f.h.comp.get_drawer_visible_h(), 240.0);
}

// ---- its input ----

/// The key path the window builds, over both terminals.
fn keys_of(w: &World) -> KeyPath {
    let main = w.f.ctl.borrow().front_handle();
    key_path_with(&w.f, main, Rc::clone(&w.view))
}

/// What a shell was sent, without the emulator's own answers to a starting shell's questions.
fn sent(shell: &FakeState) -> String {
    let mut s = String::from_utf8_lossy(&shell.written()).into_owned();
    for reply in ["\x1b[1;1R", "\x1b[?1;2c"] {
        s = s.replace(reply, "");
    }
    s
}

// Ctrl on a Mac too: a test build has the Windows keys on every system (`keymap::app_key_os`).
fn paste_key() -> KeyEvent {
    KeyEvent::new("v", "KeyV").ctrl()
}

fn copy_key() -> KeyEvent {
    KeyEvent::new("c", "KeyC").ctrl()
}

fn find_key() -> KeyEvent {
    KeyEvent::new("f", "KeyF").ctrl()
}

impl World {
    fn keys_to_main(&self) {
        self.f.ctl.borrow_mut().keys_to_main();
        assert!(!self.view.keys.get());
    }

    /// The pointer over the drawer's grid, as `Fx::ptr` over the tab's.
    fn ptr(&self, kind: i32, button: i32, at: (f32, f32)) {
        self.f
            .h
            .comp
            .invoke_drawer_pointer(kind, button, at.0, at.1, false, false, false);
    }

    fn drag_cols(&self, a: usize, b: usize) {
        self.ptr(0, 0, cell_css(a, 0, false));
        self.ptr(2, 0, cell_css(b, 0, false));
        self.ptr(1, 0, cell_css(b, 0, false));
    }

    fn menu_labels(&self) -> Vec<String> {
        let c = self.f.ctl.borrow();
        let m = c.menu.as_ref().expect("a menu");
        m.rows.iter().map(|(r, _)| r.label.clone()).collect()
    }

    fn pick(&self, label: &str) {
        let i = self.menu_labels().iter().position(|l| l == label);
        let i = i.unwrap_or_else(|| panic!("no row {label}"));
        self.f
            .ctl
            .borrow_mut()
            .menu_picked(i32::try_from(i).unwrap());
    }

    /// One round of the timer after `ms`.
    fn later(&self, ms: u64) {
        self.f.clock.set(self.f.clock.get() + ms);
        self.f.ctl.borrow_mut().tick();
        self.f.pump();
    }
}

#[test]
fn typed_keys_an_input_methods_text_and_a_paste_reach_only_the_terminal_with_the_keys() {
    let w = world();
    let shell = w.open();
    let kp = keys_of(&w);
    w.f.drain_writes();
    let before = sent(&w.main);
    w.f.clip.set_text("pasted");
    let type_all = |to: &FakeState| {
        type_text(&w.f, &kp, "ls");
        assert!(matches!(
            ime_text(&kp, "\u{3042}"),
            EventResult::PreventDefault
        ));
        assert_eq!(w.f.key(paste_key()), KeyOutcome::Consumed);
        w.f.pump_until("the paste", |_| sent(to).ends_with("pasted"));
    };
    type_all(&shell);
    assert_eq!(sent(&shell), "ls\u{3042}pasted");
    w.f.drain_writes();
    assert_eq!(sent(&w.main), before, "nothing for the tab's own shell");

    w.keys_to_main();
    type_all(&w.main);
    assert_eq!(sent(&w.main), format!("{before}ls\u{3042}pasted"));
    assert_eq!(sent(&shell), "ls\u{3042}pasted", "nothing more");
}

#[test]
fn with_no_second_shell_to_take_them_the_drawers_keys_go_nowhere() {
    let w = world();
    w.open();
    let kp = keys_of(&w);
    w.f.drain_writes();
    let before = sent(&w.main);
    // Between the shell's end and the next look at it.
    *w.view.front.borrow_mut() = None;
    type_text(&w.f, &kp, "rm");
    // Each key's round looks at the shell again, and this one still lives.
    *w.view.front.borrow_mut() = None;
    assert!(matches!(ime_text(&kp, "x"), EventResult::Propagate));
    w.f.drain_writes();
    assert_eq!(sent(&w.main), before);
}

/// On a page too low to show it, the second shell keeps the keys and gets none, and the tab's own terminal gets none
/// either: a page that shrinks in the middle of a word sends the rest nowhere. The carets say so.
#[test]
fn a_second_shell_out_of_sight_is_not_typed_in_and_neither_is_the_tab() {
    let w = world();
    let shell = w.open();
    w.f.h.advance(0);
    let c = &w.f.h.comp;
    let kp = keys_of(&w);
    let page = c.get_drawer_page_h();
    let main_keeps = |height: f32| {
        c.set_drawer_main_min(height);
        w.f.h.advance(0);
    };
    // The solid carets: the tab's own, the second shell's.
    let solid = || (!caret_hollow(c, false), !caret_hollow(c, true));
    #[cfg(any(windows, target_os = "macos"))]
    let told = || crate::window::terminal_has_keys(c);
    type_text(&w.f, &kp, "a");
    until_written(&shell, |b| b.ends_with(b"a"));
    assert_eq!((typing_now(c), solid()), (Typing::Second, (false, true)));
    w.f.drain_writes();
    let before = sent(&w.main);
    w.f.clip.set_text("pasted");
    let nothing_new = || {
        std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code gives a wrong key time to show
        w.f.pump();
        w.f.drain_writes();
        assert_eq!((sent(&w.main), sent(&shell)), (before.clone(), "a".into()));
    };
    // No room at all, and room for a part of the drawer's edge alone.
    for (keeps, edge) in [(page, false), (page - 1.0, true)] {
        main_keeps(keeps);
        assert_eq!(c.get_drawer_shown(), edge);
        assert_eq!((typing_now(c), solid()), (Typing::Nobody, (false, false)));
        #[cfg(any(windows, target_os = "macos"))]
        assert!(!told());
        type_text(&w.f, &kp, "x");
        assert!(matches!(ime_text(&kp, "y"), EventResult::Propagate));
        assert_eq!(w.f.key(paste_key()), KeyOutcome::Consumed);
        assert_eq!(w.f.key(find_key()), KeyOutcome::Consumed);
        assert!(!c.get_find_open(), "no find over a shell nobody sees");
        nothing_new();
    }
    // A menu that was open over it when the page shrank.
    main_keeps(MAIN_MIN);
    w.ptr(0, 2, cell_css(2, 1, false));
    w.ptr(1, 2, cell_css(2, 1, false));
    main_keeps(page);
    w.pick("Paste");
    nothing_new();

    // Room again: it is typed in as before.
    main_keeps(MAIN_MIN);
    assert_eq!((typing_now(c), solid()), (Typing::Second, (false, true)));
    type_text(&w.f, &kp, "b");
    until_written(&shell, |b| b.ends_with(b"ab"));
    // A press in the tab's own terminal takes the keys, also while the other is out of sight.
    main_keeps(page);
    w.f.ptr(0, 0, cell_css(1, 0, false));
    w.f.ptr(1, 0, cell_css(1, 0, false));
    assert_eq!((typing_now(c), solid()), (Typing::Main, (true, false)));
    #[cfg(any(windows, target_os = "macos"))]
    assert!(told());
    type_text(&w.f, &kp, "c");
    until_written(&w.main, |b| b.ends_with(b"c"));
    assert_eq!(sent(&shell), "ab");
}

/// The key opens no second shell on a page too low to show it, a new one or a hidden one, and the keyboard stays. One
/// that was open before the page shrank still goes with the key.
#[test]
fn on_a_page_too_low_to_show_it_the_key_opens_none_and_still_hides_one() {
    let w = world();
    let c = &w.f.h.comp;
    w.f.h.advance(0);
    let page = c.get_drawer_page_h();
    // The plugin's bar takes the page away, down to this.
    let left = |height: f32| {
        c.set_bar_h(page - height);
        w.f.h.advance(0);
        assert!((c.get_drawer_page_h() - height).abs() < 0.1);
    };
    // No room at all, and room for a part of the drawer's edge alone.
    let low = [MAIN_MIN, MAIN_MIN + 1.0];
    let opens_none = || {
        for height in low {
            left(height);
            press(&w.f);
            assert!(w.shown().is_none() && !w.view.keys.get(), "{height}");
            assert_eq!(typing_now(c), Typing::Main);
        }
    };
    opens_none();
    assert!(w.read(|_| ()).is_none(), "no shell was started");
    left(page);
    let shell = w.open();
    press(&w.f);
    assert!(w.shown().is_none());
    opens_none();
    assert_eq!(w.read(|d| d.open), Some(false));

    left(page);
    press(&w.f);
    assert!(w.shown().is_some());
    left(MAIN_MIN);
    assert_eq!(typing_now(c), Typing::Nobody);
    press(&w.f);
    assert!(w.shown().is_none() && !w.view.keys.get());
    assert_eq!(typing_now(c), Typing::Main);
    assert!(!shell.killed(), "it runs on");
}

/// Shift+Enter, Ctrl+Backspace and a picture's paste; what `to` got, once it has `last`.
fn special_keys(w: &World, to: &FakeState, last: &str) -> String {
    let kp = keys_of(w);
    let from = sent(to).len();
    w.f.clip.set_image(true);
    tap(&w.f, &kp, KeyEvent::new("Enter", "Enter").shift());
    tap(&w.f, &kp, KeyEvent::new("Backspace", "Backspace").ctrl());
    assert_eq!(w.f.key(paste_key()), KeyOutcome::Consumed);
    w.f.pump_until("the picture's key", |_| sent(to)[from..].ends_with(last));
    sent(to)[from..].to_string()
}

#[test]
fn the_agents_own_keys_are_never_sent_to_the_second_shell() {
    let shell_key = flare_agent::keys::image_paste_key(None);
    let agent_key = flare_agent::keys::image_paste_key(Some(AgentKind::Claude));
    let plain = {
        let w = world();
        special_keys(&w, &w.main, shell_key)
    };
    let w = world();
    let shell = w.open();
    w.f.claude_in("C:\\a");
    assert_eq!(special_keys(&w, &shell, shell_key), plain);
    w.keys_to_main();
    let agents = special_keys(&w, &w.main, agent_key);
    assert_ne!(agents, plain, "the tab's agent has its own");
}

#[test]
fn a_paste_answered_after_the_keys_moved_lands_where_it_was_asked_for() {
    let w = world();
    let shell = w.open();
    w.keys_to_main();
    w.f.drain_writes();
    let before = sent(&w.main);
    w.f.clip.set_text("for main");
    assert_eq!(w.f.key(paste_key()), KeyOutcome::Consumed);
    // The answer waits in the queue until the pump.
    w.f.ctl.borrow_mut().drawer_set_keys(true);
    w.f.pump_until("the paste", |_| sent(&w.main).ends_with("for main"));
    assert_eq!(sent(&shell), "");

    w.f.clip.set_text("for the second");
    assert_eq!(w.f.key(paste_key()), KeyOutcome::Consumed);
    w.keys_to_main();
    w.f.pump_until("the paste", |_| !sent(&shell).is_empty());
    assert_eq!(sent(&shell), "for the second");
    w.f.drain_writes();
    assert_eq!(sent(&w.main), format!("{before}for main"));
}

#[test]
fn what_types_for_the_agent_writes_to_the_tabs_own_shell_whatever_has_the_keys() {
    let w = world();
    let shell = w.open();
    let main = w.f.ctl.borrow().front_handle().unwrap();
    {
        // A quick item, session input and another machine all name the tab and get its handle here.
        let c = w.f.ctl.borrow();
        assert_eq!(c.dictation_front().as_deref(), Some(w.id.as_str()));
        assert!(Arc::ptr_eq(&c.handle_of(&w.id).unwrap(), &main));
        assert!(c.handle_of(&format!("{}+shell", w.id)).is_none());
    }
    assert!(w.view.keys.get(), "to look a tab up moves no keyboard");

    // Attach: the next key is meant for the agent.
    w.f.ctl
        .borrow_mut()
        .attached(&w.id, &[PathBuf::from("C:\\pick.txt")]);
    until_written(&w.main, |b| String::from_utf8_lossy(b).contains("pick.txt"));
    assert!(!w.view.keys.get());

    // Text handed to the agent.
    w.f.claude_in("C:\\a");
    w.f.ctl.borrow_mut().drawer_set_keys(true);
    w.f.ctl.borrow_mut().ask_about_grid(&w.id, "the words");
    until_written(&w.main, |b| {
        String::from_utf8_lossy(b).contains("the words")
    });
    assert!(!w.view.keys.get());
    assert_eq!(sent(&shell), "");
}

/// Words dictated just now go to the tab's own terminal, and the keyboard with them: the next Enter sends them. A checked
/// send and held words leave it where the person types.
#[test]
fn dictated_words_take_the_keyboard_with_them_and_a_send_or_held_words_do_not() {
    use crate::dictation_ctl::{PasteOutcome, window_host};
    let w = world();
    let shell = w.open();
    let host = window_host(&w.f.ctl, &w.f.h.comp);
    let to_second = || {
        w.f.ctl.borrow_mut().drawer_set_keys(true);
        assert!(w.view.keys.get());
    };
    let has = |words: &'static str| {
        until_written(&w.main, |b| String::from_utf8_lossy(b).contains(words));
    };
    assert_eq!(host.paste(&w.id, "one "), PasteOutcome::Done);
    has("one ");
    assert!(!w.view.keys.get());
    type_text(&w.f, &keys_of(&w), "x");
    has("one x");

    // A checked send with the Enter of its own, and held words: the person goes on in the second shell.
    to_second();
    assert!(host.write_tab(&w.id, "two", false));
    has("two");
    assert!(w.view.keys.get());
    assert!(host.write_tab(&w.id, "\r", false));
    has("two\r");
    assert!(w.view.keys.get());
    // Words put in now with no Enter to follow.
    assert!(host.write_tab(&w.id, "now", true));
    has("now");
    assert!(!w.view.keys.get());
    to_second();

    // Nothing was put in: the window is busy, or the tab is gone. What moves nothing only needs to read.
    {
        let _read = w.f.ctl.borrow();
        assert_eq!(host.paste(&w.id, "lost"), PasteOutcome::Busy);
        assert!(!host.write_tab(&w.id, "lost", true));
        assert!(host.write_tab(&w.id, "beside", false));
    }
    has("beside");
    {
        let _busy = w.f.ctl.borrow_mut();
        assert!(!host.write_tab(&w.id, "lost", false));
    }
    assert_eq!(host.paste("gone", "lost"), PasteOutcome::Gone);
    assert!(!host.write_tab("gone", "lost", true));
    assert!(!host.write_tab("gone", "lost", false));
    assert!(w.view.keys.get());

    // A tab behind: the one in front keeps its keyboard, and the tab behind too.
    let b = w.f.ctl.borrow_mut().open_folder("C:\\b");
    let main_b = w.f.ctl.borrow().front_handle().expect("the new tab");
    w.f.pump_until("its shell", |_| main_b.shell_id().is_some());
    let pick = |id: &str| {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(id);
        c.refresh();
    };
    pick(&w.id);
    assert!(w.view.keys.get());
    assert_eq!(host.paste(&b, "behind"), PasteOutcome::Done);
    assert!(w.view.keys.get());
    pick(&b);
    assert_eq!(host.paste(&w.id, "three"), PasteOutcome::Done);
    has("three");
    pick(&w.id);
    assert!(w.view.keys.get());
    assert_eq!(sent(&shell), "");
    assert!(!String::from_utf8_lossy(&w.main.written()).contains("lost"));
}

#[test]
fn a_dropped_file_goes_to_the_terminal_under_the_pointer_and_gives_it_the_keys() {
    let w = world();
    let shell = w.open();
    w.f.h.advance(0);
    let c = &w.f.h.comp;
    let over = |top: f32| (c.get_drawer_left() + 60.0, top + 20.0);
    w.f.drain_writes();
    let before = sent(&w.main);
    w.keys_to_main();
    let drop_at = |file: &str, at: (f32, f32)| {
        w.f.ctl
            .borrow_mut()
            .on_dropped_path(PathBuf::from(file), at);
        w.later(1000);
    };
    drop_at("C:\\My Dir\\two.txt", over(c.get_drawer_top()));
    until_written(&shell, |b| String::from_utf8_lossy(b).contains("two.txt"));
    assert!(w.view.keys.get());
    assert!(!sent(&shell).contains(['\r', '\n']));
    w.f.drain_writes();
    assert_eq!(sent(&w.main), before);

    let second = sent(&shell);
    drop_at("C:\\My Dir\\one.txt", over(c.get_grid_top()));
    until_written(&w.main, |b| String::from_utf8_lossy(b).contains("one.txt"));
    assert!(!w.view.keys.get());
    assert_eq!(sent(&shell), second);

    // The plugin's bar under the drawer is no part of it.
    {
        let mut c = w.f.ctl.borrow_mut();
        assert!(matches!(c.bars.show(&w.id, "demo", 48), Ok(true)));
        c.refresh();
    }
    w.f.h.advance(0);
    assert!(c.get_bar_shown() && c.get_drawer_shown());
    w.f.ctl.borrow_mut().drawer_set_keys(true);
    let bar = c.get_drawer_edge_y() + c.get_drawer_visible_h();
    drop_at(
        "C:\\My Dir\\three.txt",
        (c.get_drawer_left() + 60.0, bar + 10.0),
    );
    until_written(&w.main, |b| {
        String::from_utf8_lossy(b).contains("three.txt")
    });
    assert!(!w.view.keys.get());
    assert_eq!(sent(&shell), second);
}

#[test]
fn the_agent_guard_acts_only_in_the_tabs_own_terminal() {
    let w = world();
    w.open();
    w.f.claude_in("C:\\a");
    for (key, code) in [("c", "KeyC"), ("d", "KeyD")] {
        w.f.ctl.borrow_mut().drawer_set_keys(true);
        assert_eq!(w.f.key(ctrl(key, code)), KeyOutcome::Pty, "{key}");
        w.keys_to_main();
        assert_eq!(w.f.key(ctrl(key, code)), KeyOutcome::Consumed, "{key}");
    }
}

#[test]
fn a_full_screen_program_is_asked_about_in_the_terminal_with_the_keys() {
    let w = world();
    w.open();
    let main = w.f.ctl.borrow().front_handle().unwrap();
    feed(&main, "\x1b[?1049h");
    assert!(!w.f.ctl.borrow().key_context().full_screen);
    feed(&w.shown().unwrap(), "\x1b[?1049h");
    feed(&main, "\x1b[?1049l");
    assert!(w.f.ctl.borrow().key_context().full_screen);
    w.keys_to_main();
    assert!(!w.f.ctl.borrow().key_context().full_screen);
}

#[test]
fn a_click_gives_the_keys_to_the_terminal_it_lands_in() {
    let w = world();
    w.open();
    w.f.h.advance(0);
    let c = &w.f.h.comp;
    let left = c.get_grid_left() + 60.0;
    w.f.h.click(left, c.get_grid_top() + 60.0);
    assert!(!w.view.keys.get());
    assert!(c.get_drawer_shown() && !c.get_drawer_keys());
    w.f.h.click(left, c.get_drawer_top() + 40.0);
    assert!(w.view.keys.get() && c.get_drawer_keys());
}

#[test]
fn another_tab_and_back_keeps_which_terminal_had_the_keys() {
    let w = world();
    let shell = w.open();
    let to = |w: &World, id: &str| {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(id);
        c.refresh();
    };
    let b = w.f.ctl.borrow_mut().open_folder("C:\\b");
    assert!(!w.view.keys.get(), "the other tab has no second shell");
    to(&w, &w.id);
    assert!(w.view.keys.get());
    type_text(&w.f, &keys_of(&w), "a");
    until_written(&shell, |b| b.ends_with(b"a"));
    w.f.ptr(0, 0, cell_css(1, 0, false));
    to(&w, &b);
    to(&w, &w.id);
    assert!(!w.view.keys.get());
}

#[test]
fn the_wheel_scrolls_the_terminal_under_the_pointer() {
    let w = world();
    w.open();
    w.f.h.advance(0);
    let kp = keys_of(&w);
    let (main, second) = (w.f.ctl.borrow().front_handle().unwrap(), w.shown().unwrap());
    feed_history(&main);
    feed_history(&second);
    let c = &w.f.h.comp;
    let tops = || (view_top(&main), view_top(&second));
    let turn = |y: f32| {
        let at = (f64::from(c.get_drawer_left() + 60.0), f64::from(y));
        kp.wheel(
            ScrollDelta::Lines(1.0),
            ScrollPhase::Wheel,
            at,
            false,
            false,
        )
    };
    let start = tops();
    // The second shell has the keys: the wheel does not ask.
    assert!(matches!(
        turn(c.get_grid_top() + 60.0),
        EventResult::PreventDefault
    ));
    let one = tops();
    assert!(one.0 < start.0);
    assert_eq!(one.1, start.1);
    turn(c.get_drawer_top() + 40.0);
    let two = tops();
    assert_eq!(two.0, one.0);
    assert!(two.1 < one.1);
    // A menu over them has the wheel.
    c.set_menu_open(true);
    assert!(matches!(
        turn(c.get_drawer_top() + 40.0),
        EventResult::Propagate
    ));
    assert_eq!(tops(), two);
}

#[test]
fn a_selection_is_made_and_copied_in_each() {
    let w = world();
    let shell = w.open();
    let main = w.f.ctl.borrow().front_handle().unwrap();
    feed(&main, "first");
    let second = w.shown().unwrap();
    feed(&second, "other");
    w.drag_cols(0, 5);
    assert!(second.with_emu_quiet(|e| e.has_selection()));
    assert!(!main.with_emu_quiet(|e| e.has_selection()));
    assert_eq!(w.f.key(copy_key()), KeyOutcome::Consumed);
    w.f.pump_until("the copy", |f| f.clip_text().as_deref() == Some("other"));
    w.f.pump_until("the badge", |f| f.h.comp.get_copied_phase() == 1);
    // Held down, it is not the interrupt.
    assert_eq!(w.f.key(copy_key().held()), KeyOutcome::Consumed);
    w.f.drag_cols(0, 0, 5);
    assert_eq!(w.f.key(copy_key()), KeyOutcome::Consumed);
    w.f.pump_until("the copy", |f| f.clip_text().as_deref() == Some("first"));
    assert_eq!(sent(&shell), "");
}

#[test]
fn one_find_bar_stands_over_the_terminal_it_searches() {
    let w = world();
    w.open();
    w.f.h.advance(0);
    let c = &w.f.h.comp;
    feed(&w.shown().unwrap(), "needle");
    assert_eq!(w.f.key(find_key()), KeyOutcome::Consumed);
    w.f.h.advance(0);
    assert!(c.get_find_open() && c.get_find_in_drawer());
    assert!(c.get_find_bar_y() > c.get_drawer_top());
    c.invoke_find_edited("needle".into());
    w.f.pump_until("the match", |_| {
        w.later(20);
        c.get_find_readout() == "1 of 1"
    });
    // In the tab's own terminal: the other's closes.
    w.f.ptr(0, 0, cell_css(1, 1, false));
    w.f.ptr(1, 0, cell_css(1, 1, false));
    assert_eq!(w.f.key(find_key()), KeyOutcome::Consumed);
    w.f.h.advance(0);
    assert!(c.get_find_open() && !c.get_find_in_drawer());
    assert!(c.get_find_bar_y() < c.get_drawer_top());
    assert_eq!(c.get_find_query(), "", "a new search");
    // And back; then the drawer goes, and its bar with it.
    w.ptr(0, 0, cell_css(1, 1, false));
    w.ptr(1, 0, cell_css(1, 1, false));
    assert_eq!(w.f.key(find_key()), KeyOutcome::Consumed);
    assert!(c.get_find_open() && c.get_find_in_drawer());
    press(&w.f);
    assert!(!c.get_find_open());
}

/// A find over one of the two terminals counts a new match of its own while the other prints every 100 ms.
fn a_find_counts_while_the_other_prints(over_drawer: bool) {
    let w = world();
    let second = w.open();
    w.f.h.advance(0);
    let main_h = w.f.ctl.borrow().front_handle().unwrap();
    let second_h = w.shown().unwrap();
    // Through the shell, so its handle reports the output.
    let prints = |shell: &FakeState, h: &TermHandle, line: &str| {
        shell.feed(format!("{line}\r\n").as_bytes());
        w.f.pump_until("the line", |_| {
            h.screen_tail(1).iter().any(|r| r.contains(line))
        });
        std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only, the report follows the line
        w.f.pump();
    };
    let main = (&*w.main, &*main_h);
    let second = (&*second, &*second_h);
    let (own, other) = if over_drawer {
        (second, main)
    } else {
        (main, second)
    };
    w.f.ctl.borrow_mut().drawer_set_keys(over_drawer);
    prints(own.0, own.1, "needle one");
    assert_eq!(w.f.key(find_key()), KeyOutcome::Consumed);
    let c = &w.f.h.comp;
    assert_eq!(c.get_find_in_drawer(), over_drawer);
    c.invoke_find_edited("needle".into());
    w.f.pump_until("the match", |_| {
        w.later(20);
        c.get_find_readout() == "1 of 1"
    });
    // What was printed before the search began is counted.
    w.later(300);
    w.later(20);
    prints(own.0, own.1, "needle two");
    let mut rounds = 0;
    while c.get_find_readout() != "1 of 2" {
        rounds += 1;
        assert!(rounds <= 10, "the other's output holds the count back");
        prints(other.0, other.1, &format!("tick {rounds}."));
        w.later(100);
    }
}

#[test]
fn a_find_over_the_second_shell_counts_while_the_agent_prints() {
    a_find_counts_while_the_other_prints(true);
}

#[test]
fn a_find_over_the_tabs_terminal_counts_while_the_second_shell_prints() {
    a_find_counts_while_the_other_prints(false);
}

#[test]
fn a_file_link_in_it_opens_in_this_tabs_panel() {
    let w = world();
    w.open();
    let file = w.f.dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap(); // sync-ok: test code only, never the app
    let h = w.shown().unwrap();
    feed(&h, &format!("\u{27E6}{}\u{27E7}", file.to_string_lossy()));
    let marks = || {
        let inputs = w.view.inputs.borrow().clone().expect("its marks");
        inputs.borrow_mut().decor(&h);
    };
    for _ in 0..8 {
        marks();
        w.later(60);
        std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only
    }
    marks();
    w.ptr(0, 0, cell_css(1, 0, false));
    w.ptr(1, 0, cell_css(1, 0, false));
    w.f.pump_until("the panel", |f| f.h.comp.get_panel_title() == "a.txt");
    assert_eq!(w.f.ctl.borrow().front_id().as_ref(), Some(&w.id));
}

#[test]
fn a_program_in_it_copies_only_while_it_has_the_keys_in_front() {
    let w = world();
    let shell = w.open();
    // "second" and "no".
    shell.feed(b"\x1b]52;c;c2Vjb25k\x07");
    w.f.pump_until("the copy", |f| f.clip_text().as_deref() == Some("second"));
    let refused = |folder: &str| {
        shell.feed(format!("\x1b]52;c;bm8=\x07\x1b]9;9;{folder}\x07").as_bytes());
        w.f.pump_until("what it said", |_| {
            w.read(|d| d.cwd == folder) == Some(true)
        });
        std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code gives a wrong copy time to show
        w.f.pump();
        assert_eq!(w.f.clip_text().as_deref(), Some("second"), "{folder}");
    };
    w.keys_to_main();
    refused("C:\\open");
    w.f.ctl.borrow_mut().drawer_set_keys(true);
    w.f.ctl.borrow_mut().open_folder("C:\\b");
    refused("C:\\behind");
}

#[test]
fn its_menu_has_the_plain_rows_and_the_tabs_menu_ends_with_the_row_that_opens_it() {
    let w = world();
    let f = &w.f;
    let key = f.ctl.borrow().key_label_of(ChordId::Drawer);
    let last = |w: &World| {
        let c = w.f.ctl.borrow();
        let (row, _) = c.menu.as_ref().unwrap().rows.last().unwrap();
        (row.label.clone(), row.hint.clone())
    };
    let right = |at: &dyn Fn(i32, i32, (f32, f32))| {
        at(0, 2, cell_css(2, 1, false));
        at(1, 2, cell_css(2, 1, false));
    };
    let on_main = |k: i32, b: i32, at: (f32, f32)| f.ptr(k, b, at);
    let on_second = |k: i32, b: i32, at: (f32, f32)| w.ptr(k, b, at);

    right(&on_main);
    assert_eq!(last(&w), (OPEN_SECOND_SHELL.to_string(), key.to_string()));
    w.pick(OPEN_SECOND_SHELL);
    assert!(w.shown().is_some() && w.view.keys.get());
    f.pump_until("the second shell", |_| !w.sp.made().is_empty());

    // An agent in the tab adds nothing to the second shell's menu.
    f.claude_in("C:\\a");
    right(&on_second);
    assert_eq!(
        w.menu_labels(),
        ["Paste", "Find in scrollback", HIDE_SECOND_SHELL]
    );
    assert_eq!(last(&w), (HIDE_SECOND_SHELL.to_string(), key.to_string()));
    // Closing it goes back to the terminal used last.
    assert_eq!(
        f.key(KeyEvent::new("Escape", "Escape")),
        KeyOutcome::Consumed
    );
    assert!(!f.h.comp.get_menu_open() && w.view.keys.get());

    right(&on_second);
    w.pick("Find in scrollback");
    assert!(f.h.comp.get_find_open() && f.h.comp.get_find_in_drawer());

    right(&on_main);
    assert!(!w.view.keys.get());
    assert!(w.menu_labels().iter().any(|l| l == ATTACH_FILES));
    assert_eq!(last(&w).0, HIDE_SECOND_SHELL);
    w.pick(HIDE_SECOND_SHELL);
    assert!(w.shown().is_none());

    press(f);
    right(&on_second);
    w.pick(HIDE_SECOND_SHELL);
    assert!(w.shown().is_none() && !w.view.keys.get());
}

#[test]
fn its_menu_pastes_there_and_goes_with_the_drawer() {
    let w = world();
    let shell = w.open();
    w.f.clip.set_text("words");
    w.ptr(0, 2, cell_css(2, 1, false));
    w.ptr(1, 2, cell_css(2, 1, false));
    w.pick("Paste");
    w.f.pump_until("the paste", |_| sent(&shell) == "words");
    w.ptr(0, 2, cell_css(2, 1, false));
    w.ptr(1, 2, cell_css(2, 1, false));
    assert!(w.f.h.comp.get_menu_open());
    shell.exit(0);
    w.f.pump_until("the drawer to go", |_| w.shown().is_none());
    assert!(!w.f.h.comp.get_menu_open());
}

#[test]
fn without_the_windows_part_the_menu_offers_no_second_shell() {
    let (f, _h, _main) = live(Opts::default());
    f.ptr(0, 2, cell_css(2, 1, false));
    f.ptr(1, 2, cell_css(2, 1, false));
    let c = f.ctl.borrow();
    let rows = &c.menu.as_ref().expect("the menu").rows;
    assert!(rows.iter().all(|(r, _)| r.label != OPEN_SECOND_SHELL));
}

// ---- the whole of it ----

#[test]
fn a_second_shell_from_its_first_open_to_a_restart() {
    let w = world();
    w.f.claude_in("C:\\a");
    w.f.h.advance(0);
    let shell = w.open();
    w.f.h.advance(0);
    w.f.drain_writes();
    let before = sent(&w.main);
    let types = |s: &str| type_text(&w.f, &keys_of(&w), s);
    types("ls");
    until_written(&shell, |b| b.ends_with(b"ls"));

    // Its edge is dragged; the keyboard stays.
    let at = take_edge(&w.f, -60.0);
    let_go(&w.f, at);
    assert_eq!(drawer_height(&w.f.prefs), 300);
    assert!(w.view.keys.get());

    // Hidden, the agent has the keys; shown again, the same shell.
    press(&w.f);
    assert!(w.shown().is_none() && !shell.killed());
    types("x");
    until_written(&w.main, |b| b.ends_with(b"x"));
    press(&w.f);
    types("la");
    until_written(&shell, |b| b.ends_with(b"lsla"));

    // Another tab and back.
    w.f.ctl.borrow_mut().open_folder("C:\\b");
    assert!(w.shown().is_none());
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    assert!(w.shown().is_some() && w.view.keys.get());
    w.f.drain_writes();
    assert_eq!(sent(&w.main), format!("{before}x"));
    assert_eq!(sent(&shell), "lsla");

    // `exit` in it: the tab goes on, and is the agent's as before.
    shell.exit(0);
    w.f.pump_until("the drawer to go", |_| w.shown().is_none());
    assert_eq!(w.f.rows(), 2);
    assert!(!w.main.killed() && w.f.agent_here(&w.id));

    // The app quits with one open and starts again: only its height is left.
    let last = w.open();
    w.f.ctl.borrow_mut().end();
    w.f.pump_until("both to be killed", |_| last.killed() && w.main.killed());
    let height = f64::from(drawer_height(&w.f.prefs));
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\a", None)],
            ..Opts::default()
        },
        |p| set_drawer_height(p, height),
    );
    f.start_restore_and_wait();
    let (sp, view) = give_drawer(&f, vec![resume_pwsh()]);
    f.pump_until("the restored shell", |f| {
        let h = f.ctl.borrow().front_handle();
        h.is_some_and(|h| h.shell_id().is_some())
    });
    assert!(view.front.borrow().is_none() && sp.made().is_empty());
    press(&f);
    f.pump_until("a new second shell", |_| !sp.made().is_empty());
    f.h.advance(0);
    assert_eq!(f.h.comp.get_drawer_slot_h(), 300.0);

    // Closing the tab ends both.
    let id = f.ctl.borrow().front_id().unwrap();
    let (main, second) = (f.made_with("C:\\a").remove(0), sp.made().remove(0));
    f.ctl.borrow_mut().request_close(&id);
    f.pump_until("both to be killed", |_| main.killed() && second.killed());
    assert_eq!(f.rows(), 0);
}

/// The second shell stays out of reach of the agent's features because its code names none of them: not the tabs' host
/// beyond two harmless reads, not the hub, and no call that types into a terminal by itself.
#[test]
fn its_code_names_nothing_that_types_or_reports_for_the_agent() {
    // Code only, without the comments and the spaces.
    let code = |src: &str| -> String {
        let src = src.replace("\r\n", "\n");
        let src = src.split("#[cfg(test)]\nmod tests {").next().unwrap();
        src.lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(str::split_whitespace)
            .collect()
    };
    let glue = code(include_str!("../drawer_glue.rs"));
    let shells = code(include_str!("../../shell_drawer.rs"));
    for (name, text) in [("drawer_glue.rs", &glue), ("shell_drawer.rs", &shells)] {
        for banned in [
            "TabHost",
            "AgentHub",
            "self.hub",
            "hub_mut(",
            "handle_of(",
            "front_handle(",
            "self.handles",
            ".send_text(",
            ".send_key(",
            ".paste(",
            ".paste_unsent(",
            ".remote_input(",
            ".plugin_input(",
            ".session_key(",
        ] {
            assert!(!text.contains(banned), "{name} names {banned}");
        }
        for (at, _) in text.match_indices("deps.host") {
            let call = &text[at + "deps.host".len()..];
            assert!(
                call.starts_with(".plugin_env()") || call.starts_with(".dims()"),
                "{name} asks the tabs' host for more: {}",
                call.chars().take(30).collect::<String>()
            );
        }
    }
    // By name: a real agent view would answer for the tab's id.
    assert!(glue.contains("useflare_agent::keys::NoAgent;"));
    assert_eq!(glue.matches("agent:Rc::new(NoAgent),").count(), 1);
}

/// What the second shell printed is drawn although only a tab behind the front one is in the wake it merged with.
#[test]
fn the_second_shells_output_merged_with_a_background_tabs_is_drawn() {
    let w = world();
    let behind = w.f.ctl.borrow_mut().open_folder("C:\\b");
    w.f.wait_made("C:\\b");
    assert_ne!(behind, w.id);
    {
        let mut c = w.f.ctl.borrow_mut();
        c.model.pick(&w.id);
        c.refresh();
    }
    w.open();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only
        w.f.pump();
    }
    let second = w.shown().expect("the second shell");
    w.f.ctl.borrow().front_handle().unwrap().snapshot();
    let wake = |changes: bool| {
        second.snapshot();
        let before = w.f.ctl.borrow().wake_redraws();
        if changes {
            second.with_emu(|_| ());
        }
        w.f.say("C:\\b", "line\r\n");
        std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code only
        super::mark_heal_tests::merge_wakes(&w.f);
        w.f.pump();
        w.f.ctl.borrow().wake_redraws() - before
    };
    assert_eq!(wake(false), 0, "only the tab behind printed");
    assert!(
        wake(true) > 0,
        "the second shell changed: its frame is asked for"
    );
}
