//! The second shell's drawer through the real controller.

use super::*;
use crate::shell_drawer::{Drawer, DrawerParts, DrawerView, drawer_options};
use flare_render::metrics::grid_dims;
use flare_settings::drawer::{drawer_height, set_drawer_height};
use flare_term::fake::FakeState;
use flare_term::session::SessionManager;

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
fn give_drawer(f: &Fx, shells: Vec<ShellDef>) -> (Arc<FakeSpawner>, Rc<DrawerView>) {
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
    let before = f.sp.made().len();
    press(&f);
    f.pump();
    assert!(!f.ctl.borrow().drawer_open_for_front());
    assert_eq!(f.sp.made().len(), before);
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
        c.deps.host.spawn_hidden(&id, "C:\\hid", None, None);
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
    assert!(t.elapsed() < Duration::from_millis(4500), "one 3 s wait");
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
        assert_eq!(c.deps.host.live_ids(), [w.id.clone()]);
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
    w.f.pump_until("the shell to fit", |_| shell.size() == fits);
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

#[test]
fn a_zoom_fits_the_second_shell_too_and_a_refresh_leaves_it() {
    use crate::host::{GridHost, GridPainter};
    let w = world();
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
    w.f.pump_until("the shell to fit", |_| shell.size() == fits);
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
