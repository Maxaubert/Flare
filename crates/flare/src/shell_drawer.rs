//! The second shell of a tab: a plain shell in a drawer under the tab's terminal.
//!
//! It is no tab and is never kept where tabs are: it gets a session manager of its own, so nothing that types, reads
//! or reports for the agent can name it. This file holds what needs no window: the tabs' second shells and their life,
//! the clean environment they start with, the drawer's height on a page, and which of the two terminals a typed key goes
//! to. `appctl::drawer_glue` drives it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flare_render::metrics::{CellMetrics, grid_dims};
use flare_settings::drawer::DRAWER_HEIGHT;
use flare_shells::env::PluginEnv;
use flare_tabs::restore::is_unsafe_restore_folder;
use flare_term::emulator::TermEvent;
use flare_term::handle::{StartOptions, TermHandle};
use flare_term::session::{SessionManager, SessionOptions};

use crate::ime::CaretFollower;
use crate::term_ui::DecorInputs;
use crate::window::FrontCell;

/// The drawer's height until it is dragged (css px).
#[cfg(test)]
pub const DRAWER_INITIAL: f32 = DRAWER_HEIGHT.initial as f32;
/// The least height a drag gives it.
pub const DRAWER_MIN: f32 = DRAWER_HEIGHT.min as f32;
/// What the main terminal keeps above it.
pub const MAIN_MIN: f32 = 160.0;

/// The options of the second shell's own session manager. `base_env` is the environment the tabs' manager starts from.
/// No control channel and no tab id, so nothing started in this shell can pass for the tab; no warm spares.
pub fn drawer_options(base_env: Vec<(String, String)>) -> SessionOptions {
    SessionOptions {
        base_env: Some(base_env),
        ctl: None,
        ctl_up: None,
        warm_max: 0,
        hide_tab_id: true,
        ..SessionOptions::default()
    }
}

/// The plugin environment of the second shell: Flare's Claude Code plugin off, and no account variable. `dir` is the
/// tabs' plugin folder: with it an inherited copy of the plugin is taken out of the shell's list too.
pub fn plain_plugin_env(dir: Option<String>) -> PluginEnv {
    PluginEnv {
        dir: dir.unwrap_or_default(),
        on: false,
        env: Vec::new(),
        account_switch: false,
    }
}

/// The height the drawer shows on a page `page_h` high (css px, the plugin's bar taken off). On a page too low for both
/// terminals the drawer gives way first, down to nothing. The window clamps what it draws by the same rule
/// (`drawer-fit` in `ui/app.slint`); a test pins the two.
pub fn clamp_height(wanted: f32, page_h: f32) -> f32 {
    let room = (page_h - MAIN_MIN).max(0.0);
    wanted.max(DRAWER_MIN).min(room)
}

/// Which of the tab's two terminals has the keyboard, as far as the two alone decide it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    /// The tab's own terminal.
    Main,
    /// The second shell.
    Second,
    /// The second shell has the keys and cannot be seen: the page is too low for it. Nothing is typed anywhere until the
    /// page has room again, the drawer is hidden or the tab's own terminal is pressed: the keys never move by themselves.
    Nobody,
}

/// The one test behind the solid caret, the typed keys, an input method's text, a paste and the accessibility element.
/// `drawer_keys`: the drawer has the keys. `seen`: its grid has room on the page.
pub fn typing_in(drawer_keys: bool, seen: bool) -> Typing {
    match (drawer_keys, seen) {
        (false, _) => Typing::Main,
        (true, true) => Typing::Second,
        (true, false) => Typing::Nobody,
    }
}

/// The terminal a typed key, an IME text or a paste goes to: the one `typing` names, or nothing when it is not there.
/// It never falls back from one to the other.
pub fn typing_target(
    main: Option<&Arc<TermHandle>>,
    drawer: Option<&Arc<TermHandle>>,
    typing: Typing,
) -> Option<Arc<TermHandle>> {
    let target = match typing {
        Typing::Main => main,
        Typing::Second => drawer,
        Typing::Nobody => None,
    };
    target.cloned()
}

/// What the window hands the controller. Without it no drawer ever opens.
pub struct DrawerParts {
    /// Makes the second shells' own session manager, at the first open.
    pub make_mgr: Box<dyn Fn() -> Arc<SessionManager>>,
    pub view: Rc<DrawerView>,
    /// Called from a shell's own thread after it printed or ended.
    pub waker: Arc<dyn Fn() + Send + Sync>,
}

/// All the window reads of the drawer: the tab in front's open one.
#[derive(Default)]
pub struct DrawerView {
    pub front: FrontCell,
    /// The drawer has the keyboard. Never true without a shell in `front`.
    pub keys: Cell<bool>,
    /// Some tab has a second shell, shown or hidden: its grid is kept for the next open.
    pub any: Cell<bool>,
    /// The selection, find and link marks its grid draws.
    pub inputs: RefCell<Option<Rc<RefCell<DecorInputs>>>>,
    /// Its grid needs a frame although its shell printed nothing (a selection, a hovered link).
    pub dirty: Cell<bool>,
    /// A key was typed into it: its caret is lit at the next frame.
    pub lit: Cell<bool>,
    /// The input method's hold on its caret. Its own, so a move of the keyboard never carries one over.
    pub caret: RefCell<CaretFollower>,
}

/// What the second shells reported since the last look.
pub struct Drained {
    /// A drawer went.
    pub gone: bool,
    /// The open one of the tab in front printed or changed its size: a find over it counts again.
    pub printed: bool,
    /// The last text a program copied (OSC 52) in the drawer that may: the open one of the tab in front, while it has
    /// the keyboard.
    pub copied: Option<String>,
}

/// One tab's second shell.
pub struct Drawer {
    pub handle: Arc<TermHandle>,
    /// The folder the shell reported last, else the one it started in.
    pub cwd: String,
    pub open: bool,
    /// It has the keyboard while it is open and its tab is in front.
    pub keys: bool,
    /// The shell could not start: the drawer shows why until it is hidden.
    pub failed: bool,
}

/// How a new second shell starts. It has no place for a resume, a first message or an account: the shell is plain.
pub struct Birth {
    pub root: String,
    /// The shell kind (None: the first one found).
    pub shell_id: Option<String>,
    /// The tabs' plugin folder, only ever taken out of the shell's list.
    pub plugin_dir: Option<String>,
    /// Columns and rows.
    pub size: (usize, usize),
}

/// The tabs' second shells, by tab id.
#[derive(Default)]
pub struct DrawerCtl {
    parts: Option<DrawerParts>,
    mgr: Option<Arc<SessionManager>>,
    drawers: Rc<RefCell<HashMap<String, Drawer>>>,
    /// The size of the grid on the screen in device pixels, None while no drawer is.
    room: Option<(u32, u32)>,
}

impl DrawerCtl {
    pub fn set_parts(&mut self, parts: DrawerParts) {
        self.parts = Some(parts);
    }

    /// Reads every second shell there is when it is called (the look's colours reach them through this).
    pub fn handles(&self) -> Rc<dyn Fn() -> Vec<Arc<TermHandle>>> {
        let drawers = Rc::clone(&self.drawers);
        Rc::new(move || {
            drawers
                .borrow()
                .values()
                .map(|d| Arc::clone(&d.handle))
                .collect()
        })
    }

    /// Reads tab `tab`'s drawer; None when it has no second shell.
    pub fn read<R>(&self, tab: &str, f: impl FnOnce(&Drawer) -> R) -> Option<R> {
        self.drawers.borrow().get(tab).map(f)
    }

    /// The folder each second shell is in, shown or hidden: the one it reported last, else the one it started in. One
    /// that could not start is in none.
    pub fn folders(&self) -> Vec<String> {
        let drawers = self.drawers.borrow();
        let runs = drawers.values().filter(|d| !d.failed);
        runs.map(|d| d.cwd.clone()).collect()
    }

    /// The shell of the drawer on the screen, as the window was told last.
    pub fn shown(&self) -> Option<Arc<TermHandle>> {
        self.parts.as_ref()?.view.front.borrow().clone()
    }

    pub fn is_open(&self, tab: &str) -> bool {
        self.read(tab, |d| d.open).unwrap_or(false)
    }

    /// Shows tab `tab`'s drawer and gives it the keyboard. With no second shell yet, one is started from `birth`;
    /// `dress` gives it the look's colours before its first byte.
    pub fn open(&mut self, tab: &str, birth: Birth, dress: impl FnOnce(&TermHandle)) {
        if let Some(d) = self.drawers.borrow_mut().get_mut(tab) {
            d.open = true;
            d.keys = true;
            return;
        }
        let Some(parts) = &self.parts else { return };
        let mgr = Arc::clone(self.mgr.get_or_insert_with(|| (parts.make_mgr)()));
        let session = format!("{tab}+shell");
        let (cols, rows) = birth.size;
        let handle = TermHandle::new(&session, Arc::clone(&mgr), cols, rows);
        handle.set_waker(Arc::clone(&parts.waker));
        dress(&handle);
        // Known before the start, so the shell is born at this size.
        mgr.resize(&session, cols, rows);
        handle.start(StartOptions {
            root: birth.root.clone(),
            shell_id: birth.shell_id,
            plugin: Some(plain_plugin_env(birth.plugin_dir)),
            ..StartOptions::default()
        });
        self.drawers.borrow_mut().insert(
            tab.to_string(),
            Drawer {
                handle,
                cwd: birth.root,
                open: true,
                keys: true,
                failed: false,
            },
        );
    }

    /// Hides tab `tab`'s drawer. Its shell runs on; one that never started goes, so the next open starts a new one.
    pub fn hide(&mut self, tab: &str) {
        let failed = {
            let mut drawers = self.drawers.borrow_mut();
            let Some(d) = drawers.get_mut(tab) else {
                return;
            };
            d.open = false;
            d.keys = false;
            d.failed
        };
        if failed {
            self.drop_tab(tab);
        }
    }

    /// Gives the keyboard to tab `tab`'s open drawer, or takes it away.
    pub fn set_keys(&mut self, tab: &str, on: bool) {
        if let Some(d) = self.drawers.borrow_mut().get_mut(tab) {
            d.keys = on && d.open;
        }
    }

    /// The drawer's grid on the screen has this size in device pixels now; None once there is none, so a shell is never
    /// squeezed because it was hidden.
    pub fn set_room(&mut self, room: Option<(u32, u32)>) {
        self.room = room;
    }

    /// Puts tab `front`'s open drawer, or none, where the window reads it, and fits its shell to the drawer: another
    /// tab's was sized when it was last on the screen. `cells` reads the cells' size, which a zoom changes at any time.
    /// Whether it has the keyboard; None when no drawer shows.
    pub fn show(&self, front: Option<&str>, cells: impl FnOnce() -> CellMetrics) -> Option<bool> {
        let parts = self.parts.as_ref()?;
        let open = front.and_then(|tab| {
            self.read(tab, |d| d.open.then(|| (Arc::clone(&d.handle), d.keys)))
                .flatten()
        });
        let keys = open.as_ref().map(|o| o.1);
        if let (Some((handle, _)), Some((w, h))) = (&open, self.room) {
            let (cols, rows) = grid_dims(w, h, &cells());
            if handle.size() != (cols, rows) {
                handle.resize(cols, rows);
            }
        }
        parts.view.any.set(!self.drawers.borrow().is_empty());
        parts.view.keys.set(keys == Some(true));
        *parts.view.front.borrow_mut() = open.map(|o| o.0);
        keys
    }

    /// Takes in what the shells reported: their folder, a start that failed, an exit (its drawer goes). The rest is
    /// dropped: a title, a bell or an agent's report from here is nothing of the tab's. `front` is the tab in front,
    /// whose drawer alone may copy.
    pub fn drain(&mut self, front: Option<&str>) -> Drained {
        let mut gone = Vec::new();
        let mut copied = None;
        let mut printed = false;
        for (tab, d) in self.drawers.borrow_mut().iter_mut() {
            for ev in d.handle.drain_events() {
                match ev {
                    TermEvent::Cwd(path) if !is_unsafe_restore_folder(&path) => d.cwd = path,
                    TermEvent::StartFailed if d.open => d.failed = true,
                    TermEvent::StartFailed | TermEvent::Exited(_) => gone.push(tab.clone()),
                    TermEvent::ClipboardWrite(text)
                        if d.open && d.keys && front == Some(tab.as_str()) =>
                    {
                        copied = Some(text);
                    }
                    TermEvent::Output | TermEvent::Resized
                        if d.open && front == Some(tab.as_str()) =>
                    {
                        printed = true;
                    }
                    _ => {}
                }
            }
        }
        for tab in &gone {
            self.drop_tab(tab);
        }
        Drained {
            gone: !gone.is_empty(),
            printed,
            copied,
        }
    }

    /// Tab `tab`'s second shell ends, whatever runs in it.
    pub fn drop_tab(&mut self, tab: &str) {
        let gone = self.drawers.borrow_mut().remove(tab);
        if let Some(d) = gone {
            d.handle.kill();
        }
    }

    /// Ends the second shell of every tab `keep` refuses.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let gone: Vec<String> = self
            .drawers
            .borrow()
            .keys()
            .filter(|tab| !keep(tab))
            .cloned()
            .collect();
        for tab in gone {
            self.drop_tab(&tab);
        }
    }

    /// The quit: every second shell is told to end, one still starting too.
    pub fn kill_all(&mut self) {
        self.drawers.borrow_mut().clear();
        if let Some(parts) = &self.parts {
            parts.view.any.set(false);
            parts.view.keys.set(false);
            *parts.view.front.borrow_mut() = None;
        }
        if let Some(mgr) = &self.mgr {
            mgr.kill_all();
        }
    }

    /// Waits, `left` at most, until the shells `kill_all` ended are gone.
    pub fn shells_gone(&self, left: Duration) -> bool {
        let ok = self.mgr.as_ref().is_none_or(|m| m.shells_gone(left));
        if !ok {
            log::warn!("the quit gave up waiting for the second shells");
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_shells::env::{
        CTL_PID_VAR, CTL_PIPE_VAR, Env, MCP_EXE_VAR, PLUGIN_DIRS_VAR, TAB_ID_VAR, TAB_TOKEN_VAR,
        env_get, env_has,
    };
    use flare_term::fake::{FakeShells, FakeSpawner};
    use flare_term::session::{CtlInstance, IsOurs, SessionSink};

    struct NullSink;
    impl SessionSink for NullSink {
        fn data(&self, _: &str, _: Vec<u8>) {}
        fn exit(&self, _: &str, _: Option<u32>) {}
    }

    const OURS: &str = "flare-claude-plugin";

    /// The environment a shell gets from a manager with `opts`; `OURS` is the plugin folder that counts as Flare's.
    fn started(opts: SessionOptions, plugin: &PluginEnv) -> Env {
        let sp = FakeSpawner::new();
        let opts = SessionOptions {
            is_ours: IsOurs(Arc::new(|dir| dir == OURS)),
            ..opts
        };
        let mgr = SessionManager::new(sp.clone(), FakeShells::new(), opts);
        assert!(mgr.spawn(
            "t+shell",
            "C:\\x",
            Some("pwsh"),
            Arc::new(NullSink),
            None,
            Some(plugin)
        ));
        let env = sp.made()[0].spec().env;
        mgr.kill_all();
        env
    }

    /// Flare started from a shell of another Flare's tab, by a person with a Claude folder of their own.
    fn parent() -> Vec<(String, String)> {
        [
            ("PATH", "bin"),
            (TAB_ID_VAR, "outer"),
            (TAB_TOKEN_VAR, "outer"),
            (CTL_PIPE_VAR, "outer"),
            (CTL_PID_VAR, "1"),
            (MCP_EXE_VAR, "outer"),
            (PLUGIN_DIRS_VAR, OURS),
            (crate::accounts::CLAUDE_VAR, "my-claude"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec()
    }

    const FLARES: [&str; 6] = [
        TAB_ID_VAR,
        TAB_TOKEN_VAR,
        CTL_PIPE_VAR,
        CTL_PID_VAR,
        MCP_EXE_VAR,
        PLUGIN_DIRS_VAR,
    ];

    #[test]
    fn the_second_shell_gets_nothing_that_names_or_speaks_for_the_tab() {
        let env = started(
            drawer_options(parent()),
            &plain_plugin_env(Some(OURS.to_string())),
        );
        for var in FLARES {
            assert!(!env_has(&env, var), "{var}");
        }
        assert_eq!(env_get(&env, "PATH"), Some("bin"));
        // The person's own Claude folder is theirs (the start of Flare drops one inherited from a tab), and Flare adds
        // no account of its own.
        assert_eq!(
            env_get(&env, crate::accounts::CLAUDE_VAR),
            Some("my-claude")
        );
        assert!(!env_has(&env, crate::accounts::CODEX_VAR));
        // A clean parent gives a clean shell as well.
        let env = started(drawer_options(Vec::new()), &plain_plugin_env(None));
        for var in FLARES {
            assert!(!env_has(&env, var), "{var}");
        }

        // The same start with a tab's own options has every one of them: the test would see them.
        let tab = SessionOptions {
            base_env: Some(parent()),
            ctl: Some(CtlInstance {
                pipe: "pipe".to_string(),
                pid: 7,
                mcp_exe: Some("mcp".to_string()),
            }),
            ..SessionOptions::default()
        };
        let plugin = PluginEnv {
            dir: OURS.to_string(),
            on: true,
            ..PluginEnv::default()
        };
        let env = started(tab, &plugin);
        for var in FLARES {
            assert!(env_has(&env, var), "{var}");
        }
    }

    #[test]
    fn the_second_shell_keeps_no_spare_shells() {
        assert_eq!(drawer_options(Vec::new()).warm_max, 0);
    }

    #[test]
    fn the_height_leaves_room_for_the_main_terminal_and_the_drawer_gives_way_first() {
        // A normal page: as asked, inside both limits.
        assert_eq!(clamp_height(DRAWER_INITIAL, 800.0), 240.0);
        assert_eq!(clamp_height(10.0, 800.0), DRAWER_MIN);
        assert_eq!(clamp_height(5000.0, 800.0), 640.0);
        // A huge page takes any height.
        assert_eq!(clamp_height(3000.0, 4000.0), 3000.0);
        // Just room for both, then too low: the drawer goes under its own least height, down to nothing.
        assert_eq!(clamp_height(240.0, 256.0), 96.0);
        assert_eq!(clamp_height(240.0, 200.0), 40.0);
        for page in [160.0, 100.0, 0.0, -5.0] {
            assert_eq!(clamp_height(240.0, page), 0.0, "{page}");
        }
    }

    #[test]
    fn a_typed_key_never_falls_through_to_the_other_terminal() {
        let mgr = SessionManager::new(
            FakeSpawner::new(),
            FakeShells::new(),
            SessionOptions::default(),
        );
        let main = TermHandle::new("t", Arc::clone(&mgr), 80, 24);
        let drawer = TermHandle::new("t+shell", mgr, 80, 24);
        let id = |t: Option<Arc<TermHandle>>| t.map(|h| h.id().to_string());
        let (m, d) = (Some(&main), Some(&drawer));
        let to = |main, drawer, typing| id(typing_target(main, drawer, typing));
        assert_eq!(to(m, d, Typing::Main).as_deref(), Some("t"));
        assert_eq!(to(m, d, Typing::Second).as_deref(), Some("t+shell"));
        assert_eq!(to(m, d, Typing::Nobody), None, "neither");
        assert_eq!(to(m, None, Typing::Second), None, "never the agent's");
        assert_eq!(to(None, d, Typing::Main), None, "never the shell's");
        assert_eq!(to(m, None, Typing::Main).as_deref(), Some("t"));
        assert_eq!(to(None, None, Typing::Second), None);
    }

    #[test]
    fn a_second_shell_out_of_sight_keeps_the_keys_and_gets_none() {
        assert_eq!(typing_in(false, false), Typing::Main);
        assert_eq!(typing_in(false, true), Typing::Main);
        assert_eq!(typing_in(true, true), Typing::Second);
        assert_eq!(typing_in(true, false), Typing::Nobody);
    }
}
