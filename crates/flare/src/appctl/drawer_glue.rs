//! The second shell's drawer on the UI thread (`crate::shell_drawer`).
//!
//! Its input goes through a `TermUi` of its own that knows no agent: the tab's agent would answer for the tab's id and
//! have its own newline, word-delete and picture-paste keys sent to a plain shell. Which of the two terminals has the
//! keyboard is `Drawer::keys`; a press in either gives it to that one.

use std::rc::Rc;
use std::sync::Arc;

use flare_agent::keys::NoAgent;
use flare_render::metrics::grid_dims;
use flare_settings::drawer::{drawer_height, set_drawer_height};
use flare_settings::term_prefs;
use flare_tabs::keymap::{ChordId, KeyContext, app_owns_key};
use flare_tabs::tabs::TabKind;
use flare_term::click_caret::MouseTracking;
use flare_term::emulator::TermEvent;
use flare_term::handle::TermHandle;
use flare_term::keys::{KeyEvent, KeyState, TermKeyAction, term_key_action_on};
use slint::ComponentHandle;

use super::{AppCtl, FrontTab, KeyOutcome, TermMsgBox, UiMsg, cursor_of, menu_rows_of};
use crate::AppWindow;
use crate::menus_ui::{MenuKind, MenuRowData};
use crate::shell_drawer::{
    Birth, DRAWER_MIN, DrawerParts, DrawerView, MAIN_MIN, Typing, clamp_height,
};
use crate::term_menu::{HIDE_SECOND_SHELL, TermMenuAt, second_shell_row};
use crate::term_ui::{CursorKind, KeyDone, PointerIn, TabInfo, TermDeps, TermMsg, TermUi, TickOut};

impl AppCtl {
    /// The window's part of the drawer. A controller without it has no second shell at all.
    pub fn set_drawer(&mut self, parts: DrawerParts) {
        let term = self.make_drawer_term(&parts.view);
        *parts.view.inputs.borrow_mut() = Some(term.inputs());
        self.drawer_term = Some(term);
        self.drawer.set_parts(parts);
        self.sync_drawer();
    }

    /// The drawer's input controller: as the tab's own (`make_term`), with no agent and no hover pictures.
    fn make_drawer_term(&self, view: &Rc<DrawerView>) -> TermUi {
        let redraw: Rc<dyn Fn()> = {
            let (view, weak) = (Rc::clone(view), self.weak.clone());
            Rc::new(move || {
                view.dirty.set(true);
                if let Some(app) = weak.upgrade() {
                    app.window().request_redraw();
                }
            })
        };
        let set_cursor: Rc<dyn Fn(CursorKind)> = {
            let weak = self.weak.clone();
            Rc::new(move |k| {
                if let Some(app) = weak.upgrade() {
                    app.set_drawer_cursor(cursor_of(k));
                }
            })
        };
        let post = Arc::clone(&self.deps.post);
        TermUi::new(TermDeps {
            clipboard: Arc::clone(&self.deps.term.clip_port),
            openers: Arc::clone(&self.deps.term.openers),
            open_url: Rc::clone(&self.deps.open_url),
            post: Arc::new(move |m| post(UiMsg::DrawerTerm(TermMsgBox(m)))),
            clock_ms: Rc::clone(&self.deps.clock),
            redraw,
            set_cursor,
            set_thumb: Rc::new(|_| {}),
            agent: Rc::new(NoAgent),
            home: self.deps.home.clone(),
            dbl: self.deps.term.dbl,
        })
    }

    /// Ctrl+Shift+J (Cmd+Shift+J on a Mac): shows the front tab's second shell with the keyboard, or hides it. Only a
    /// local tab with a running shell has one, and it opens only on a page with room to show it: anywhere else the key is
    /// taken and nothing happens. An open one that got out of sight later is hidden as any other.
    pub(crate) fn toggle_drawer(&mut self) {
        // Nothing starts after the end of life: the quit would not wait for it.
        if self.ended {
            return;
        }
        let Some(front) = self.front_tab().filter(|f| !f.remote) else {
            return;
        };
        if self.drawer.is_open(&front.id) {
            self.drawer_hide();
            return;
        }
        if !front.alive || self.app().is_some_and(|a| self.drawer_opening_h(&a) <= 0) {
            return;
        }
        // A hidden shell that has just ended is not shown again.
        self.drawer_news();
        self.close_menu_quietly();
        let birth = Birth {
            root: front.shell_cwd.unwrap_or_else(|| self.deps.home.clone()),
            shell_id: crate::tab_host::shell_id_of(&self.prefs),
            plugin_dir: self.deps.host.plugin_env().map(|p| p.dir),
            size: self.drawer_birth_size(),
        };
        self.drawer.open(&front.id, birth, |h| {
            // As a new tab's: its colour queries are right from its first byte.
            crate::look_ctl::LookCtl::with_current(|l| {
                let term = l.current_look().term;
                h.set_colours(&term.foreground, &term.background);
            });
        });
        self.refresh();
        self.focus_terminal();
    }

    /// The height of the grid of a drawer that opens now, in device pixels: 0 or less on a page too low to show any of it.
    fn drawer_opening_h(&self, app: &AppWindow) -> i32 {
        let scale = app.get_scale();
        // The window snaps both heights to whole device pixels.
        let px = |css: f32| (css * scale).round() as i32;
        let height = clamp_height(drawer_height(&self.prefs) as f32, app.get_drawer_page_h());
        px(height) - px(app.get_drawer_edge_h())
    }

    /// The columns and rows of a drawer that opens now, so its shell is born at the size it is shown at.
    fn drawer_birth_size(&self) -> (usize, usize) {
        let size = self
            .app()
            .and_then(|app| grid_room(app.get_drawer_phys_width(), self.drawer_opening_h(&app)));
        match size {
            Some((w, h)) => grid_dims(w, h, &(self.deps.term.metrics)()),
            None => self.deps.host.dims(),
        }
    }

    /// The columns and rows of a tab with no second shell on the screen, when the front tab's grid has `cols` by `rows`:
    /// an open drawer takes its height from the front tab alone.
    pub(super) fn full_grid_dims(&self, cols: usize, rows: usize) -> (usize, usize) {
        if !self.drawer_open_for_front() {
            return (cols, rows);
        }
        let page = self.app().and_then(|app| {
            let height = (app.get_drawer_page_h() * app.get_scale()).round() as i32;
            grid_room(app.get_grid_phys_width(), height)
        });
        page.map_or((cols, rows), |(w, h)| {
            grid_dims(w, h, &(self.deps.term.metrics)())
        })
    }

    /// Whether the tab in front shows its second shell.
    pub(crate) fn drawer_open_for_front(&self) -> bool {
        self.model
            .active_shell()
            .is_some_and(|t| self.drawer.is_open(&t.id))
    }

    /// The second shell on the screen, for a probe or a scene that looks at it.
    pub(crate) fn drawer_on_screen(&self) -> Option<Arc<TermHandle>> {
        self.drawer.shown()
    }

    /// Hides the front tab's second shell, which runs on, and gives the keyboard to the tab's own terminal.
    pub(crate) fn drawer_hide(&mut self) {
        if let Some(id) = self.front_id() {
            self.drawer.hide(&id);
        }
        self.refresh();
        self.focus_terminal();
    }

    /// The front tab's second shell takes the keyboard, or the tab's own terminal does. Nothing for a closed drawer.
    pub(crate) fn drawer_set_keys(&mut self, on: bool) {
        // Every press in a terminal comes here.
        if self.drawer_has_keys() == on {
            return;
        }
        if let Some(id) = self.front_id() {
            self.drawer.set_keys(&id, on);
        }
        self.sync_drawer();
        // Both carets change.
        if let Some(app) = self.app() {
            app.window().request_redraw();
        }
    }

    /// Whether the front tab's second shell is open and has the keyboard, not the tab's own terminal.
    pub(super) fn drawer_has_keys(&self) -> bool {
        self.model
            .active_shell()
            .and_then(|t| self.drawer.read(&t.id, |d| d.open && d.keys))
            .unwrap_or(false)
    }

    /// The second shell is typed in: it has the keyboard and can be seen (`typing_now`, as the caret and the window ask).
    fn drawer_typed_in(&self) -> bool {
        self.app()
            .is_some_and(|a| crate::window::typing_now(&a) == Typing::Second)
    }

    /// The next key is meant for the tab's own terminal.
    pub(crate) fn keys_to_main(&mut self) {
        self.drawer_set_keys(false);
    }

    /// The limits of the drawer's height, handed to the window once: it clamps what it draws (`clamp_height`).
    pub(crate) fn push_drawer_limits(app: &AppWindow) {
        app.set_drawer_min(DRAWER_MIN);
        app.set_drawer_main_min(MAIN_MIN);
    }

    /// The drawer's grid is `w` by `h` device pixels now (0 high while none shows): the shell in it gets the columns
    /// and rows that fit, in the cells of the tab's own terminal.
    pub(super) fn drawer_resized(&mut self, w: i32, h: i32) {
        self.drawer.set_room(grid_room(w, h));
        self.sync_drawer();
    }

    /// The drawer's edge was let go at `height` (css px): every tab's drawer has it from now on, after a restart too.
    pub(super) fn drawer_released(&mut self, height: f32) {
        let Some(app) = self.app() else { return };
        let height = clamp_height(height, app.get_drawer_page_h());
        set_drawer_height(&self.prefs, f64::from(height));
        self.sync_drawer();
    }

    /// Ends the second shell of every tab that is no local tab of the strip any more, and shows the front tab's. Whether
    /// the tab's own shell runs does not count: an account switch starts it again and leaves the second one alone.
    pub(super) fn sync_drawer(&mut self) {
        let tabs = &self.model.state.tabs;
        self.drawer.retain(|id| {
            tabs.iter()
                .any(|t| t.id == id && t.kind == TabKind::Shell && t.remote.is_none())
        });
        let before = self.drawer.shown();
        let front = self.model.active_shell().map(|t| t.id.as_str());
        let keys = self.drawer.show(front, || (self.deps.term.metrics)());
        self.tell_front_size();
        let after = self.drawer.shown();
        if before.as_ref().map(Arc::as_ptr) != after.as_ref().map(Arc::as_ptr) {
            self.drawer_changed(before.as_deref());
        }
        if let Some(t) = &mut self.drawer_term {
            t.set_previews(term_prefs::open_previews(&self.prefs));
            t.set_links_in_panel(
                term_prefs::open_links(&self.prefs) == term_prefs::OpenLinks::Panel,
            );
        }
        if let Some(app) = self.app() {
            app.set_drawer_h(drawer_height(&self.prefs) as f32);
            app.set_drawer_keys(keys == Some(true));
            app.set_drawer_open(keys.is_some());
        }
    }

    /// Another second shell, or none, is on the screen: what was open over the old one goes, as when another tab comes to
    /// the front.
    fn drawer_changed(&mut self, before: Option<&TermHandle>) {
        // None of its tab is left once the shell itself has gone.
        let ended = before
            .and_then(|h| h.id().strip_suffix("+shell"))
            .filter(|tab| self.drawer.read(tab, |_| ()).is_none());
        let Some(t) = &mut self.drawer_term else {
            return;
        };
        let find = t.find_is_open();
        t.tab_changed(None);
        if let Some(tab) = ended {
            t.tab_closed(tab);
        }
        if matches!(
            self.menu.as_ref().map(|m| &m.kind),
            Some(MenuKind::Drawer { .. })
        ) {
            self.close_menu_quietly();
        }
        if find {
            self.push_term();
        }
    }

    // ---- the drawer's input ----

    /// The front tab's open second shell as its `TermUi` reads it. It has the tab's id, so a link opens in this tab's
    /// panel; its folder is the shell's own.
    pub(super) fn drawer_tab(&self) -> Option<FrontTab> {
        let id = self.model.active_shell()?.id.clone();
        let (handle, cwd) = self
            .drawer
            .read(&id, |d| {
                d.open.then(|| (Arc::clone(&d.handle), d.cwd.clone()))
            })
            .flatten()?;
        let cwd = (!cwd.is_empty()).then_some(cwd);
        Some(FrontTab {
            id,
            alive: handle.shell_id().is_some(),
            handle,
            cwd: cwd.clone(),
            shell_cwd: cwd,
            start_cwd: None,
            remote: false,
        })
    }

    /// Runs `f` on the drawer's `TermUi` and its shell; None while no drawer is open.
    fn with_drawer<R>(&mut self, f: impl FnOnce(&mut TermUi, &TabInfo) -> R) -> Option<R> {
        let tab = self.drawer_tab()?;
        let t = self.drawer_term.as_mut()?;
        Some(f(t, &tab.info()))
    }

    /// The chord context while the drawer has the keyboard: a plain shell's, whatever runs in the tab's own terminal.
    pub(super) fn drawer_key_context(&self, ctx: KeyContext) -> KeyContext {
        let tab = self.drawer_tab();
        let mode = tab.as_ref().map(|t| t.handle.mode());
        let mouse = mode
            .as_ref()
            .is_some_and(|m| m.mouse != MouseTracking::None);
        let selecting = tab.as_ref().zip(self.drawer_term.as_ref());
        KeyContext {
            full_screen: mouse || mode.is_some_and(|m| m.alt_screen),
            agent_guard: false,
            agent_here: false,
            agent_working: false,
            agent_selecting: selecting.is_some_and(|(tab, t)| {
                (mouse && t.program_selecting()) || t.has_selection(&tab.info())
            }),
            ..ctx
        }
    }

    /// `term_key` for the second shell: no agent's keys, and nothing here reads or tells the tab's agent. A key for one
    /// that is out of sight goes nowhere, a paste too.
    pub(super) fn drawer_key(&mut self, ev: &KeyEvent, ctx: &KeyContext) -> KeyOutcome {
        if self.copy_key_held(ev) || !self.drawer_typed_in() {
            return KeyOutcome::Consumed;
        }
        let os = self.key_os;
        let done = self.with_drawer(|t, info| {
            if t.history_key(info, ev) {
                return (KeyDone::Handled, false);
            }
            let has_selection = t.has_selection(info);
            let program_selecting =
                t.program_selecting() && info.handle.mode().mouse != MouseTracking::None;
            let action = {
                let mut delete = || t.selection_delete(info);
                let host = |e: &KeyEvent| app_owns_key(e, ctx);
                let mut state = KeyState {
                    has_selection,
                    delete_selection: &mut delete,
                    host_owns: &host,
                    agent_here: false,
                    program_selecting,
                };
                term_key_action_on(os, ev, &mut state)
            };
            (t.on_key(info, ev, action), action == TermKeyAction::Copy)
        });
        let Some((done, copied)) = done else {
            return KeyOutcome::Consumed;
        };
        if copied {
            self.copy_held = Some(ev.code.clone());
        }
        self.push_term();
        self.wake_term();
        match done {
            KeyDone::Handled => KeyOutcome::Consumed,
            KeyDone::Send => KeyOutcome::Pty,
        }
    }

    /// One pointer event over the drawer's grid (css px from its corner). A press gives it the keyboard.
    pub(super) fn drawer_pointer(&mut self, e: PointerIn) {
        let tab = self.drawer_tab();
        let g = self.grid_geom(tab.as_ref());
        let Some(out) = self.with_drawer(|t, info| t.on_pointer(Some(info), &g, e)) else {
            return;
        };
        if out.focus_terminal {
            self.drawer_set_keys(true);
            self.focus_terminal();
        }
        if let Some(at) = out.open_menu {
            self.open_drawer_menu(at);
        }
        self.push_term();
        self.wake_term();
    }

    pub(super) fn drawer_pointer_left(&mut self) {
        if let Some(t) = &mut self.drawer_term {
            t.pointer_left();
        }
    }

    /// A file let go over the drawer: its shell gets the quoted path.
    pub(super) fn drawer_dropped(&mut self, path: &std::path::Path) {
        self.with_drawer(|t, info| t.on_dropped(Some(info), path));
        self.wake_term();
    }

    /// Whether `y` (css px in the window) is over the drawer: the plugin's bar lies under it.
    pub(super) fn drawer_is_at(&self, y: f32) -> bool {
        self.app().is_some_and(|a| {
            let top = a.get_drawer_edge_y();
            a.get_drawer_shown() && y >= top && y < top + a.get_drawer_visible_h()
        })
    }

    /// A worker's answer for the second shell: it lands there also when the keyboard has moved since. A link it
    /// clicked is shown as the tab's own links are.
    pub(super) fn drawer_msg(&mut self, m: TermMsg) {
        match m {
            TermMsg::Preview { .. }
            | TermMsg::PreviewRefused { .. }
            | TermMsg::NoSuchFile { .. }
            | TermMsg::WebLink { .. } => self.on_msg(UiMsg::Term(TermMsgBox(m))),
            // A second shell is never on another machine and has no hover pictures.
            TermMsg::RemoteLink { .. }
            | TermMsg::RemoteUpload { .. }
            | TermMsg::RemoteFileRefused { .. }
            | TermMsg::Thumb { .. } => {}
            TermMsg::Clip(..) | TermMsg::Copied(_) | TermMsg::BigCopied(..) => {
                let tab = self.drawer_tab();
                if let Some(t) = &mut self.drawer_term {
                    t.on_msg(tab.as_ref().map(FrontTab::info).as_ref(), m);
                }
                self.push_term();
                self.wake_term();
            }
        }
    }

    /// The drawer's share of the timer; when it next wants one.
    pub(super) fn drawer_tick(&mut self) -> Option<u64> {
        let tab = self.drawer_tab();
        let g = self.grid_geom(tab.as_ref());
        let out: TickOut = {
            let info = tab.as_ref().map(FrontTab::info);
            self.drawer_term.as_mut()?.tick(info.as_ref(), &g)
        };
        // Files let go over it were typed.
        if out.focus_terminal {
            self.drawer_set_keys(true);
            self.focus_terminal();
        }
        out.next_due_ms
    }

    /// Takes in what the second shells reported. True when a drawer went.
    pub(super) fn drawer_news(&mut self) -> bool {
        let front = self.front_id();
        let news = self.drawer.drain(front.as_deref());
        if let (Some(front), Some(t)) = (&front, &mut self.drawer_term) {
            // Only its own output: the agent's would put the find's count off for as long as it prints.
            if news.printed {
                t.on_output(front);
            }
            if let Some(text) = news.copied {
                t.on_term_event(front, Some(front), &TermEvent::ClipboardWrite(text));
            }
        }
        news.gone
    }

    // ---- find: one bar, over the terminal that had the keyboard when it opened ----

    /// Runs `f` when the find bar is the drawer's; false when it is the tab's own terminal's.
    pub(super) fn drawer_find(&mut self, f: impl FnOnce(&mut TermUi, &TabInfo)) -> bool {
        let ours = self.drawer_term.as_ref().is_some_and(TermUi::find_is_open);
        if ours {
            self.with_drawer(f);
        }
        ours
    }

    /// The find bar was opened over one of the two (`drawer`: the second shell): the other's closes.
    pub(super) fn one_find(&mut self, drawer: bool) {
        let Some(t) = &mut self.drawer_term else {
            return;
        };
        if drawer && t.find_is_open() {
            self.term.find_close();
        } else if !drawer && self.term.find_is_open() {
            t.find_close();
        }
    }

    /// The find key while the drawer has the keyboard. Nothing while it is out of sight: a bar would search a shell nobody
    /// sees.
    pub(super) fn drawer_toggle_find(&mut self) {
        if !self.drawer_typed_in() {
            return;
        }
        self.with_drawer(TermUi::toggle_find);
        self.one_find(true);
        self.push_term();
        self.wake_term();
    }

    // ---- the menus ----

    /// The last row of the tab's own terminal menu; none on a tab that can have no second shell.
    pub(super) fn drawer_menu_row(&self, tab: &str) -> Option<(MenuRowData, String)> {
        self.drawer_term.as_ref()?;
        let front = self.front_tab().filter(|f| f.id == tab && !f.remote)?;
        let open = self.drawer_open_for_front();
        (open || front.alive).then(|| self.second_shell_row(open))
    }

    fn second_shell_row(&self, open: bool) -> (MenuRowData, String) {
        let key = self.key_label_of(ChordId::Drawer);
        (second_shell_row(open, key), String::new())
    }

    /// The row was picked: it does what it said, or nothing when that is so already.
    pub(super) fn drawer_row_picked(&mut self, tab: &str, label: &str) {
        let hide = label == HIDE_SECOND_SHELL;
        if self.front_id().as_deref() == Some(tab) && self.drawer_open_for_front() == hide {
            self.toggle_drawer();
        }
    }

    /// The second shell's right-click menu, where the pointer is.
    fn open_drawer_menu(&mut self, at: TermMenuAt) {
        self.close_overflow_quietly();
        let find = self.key_label_of(ChordId::Find);
        let Some(t) = &self.drawer_term else { return };
        let mut rows = menu_rows_of(&t.plain_menu_rows(find), self.key_os);
        rows.push(self.second_shell_row(true));
        let (gx, gy) = self
            .app()
            .map_or((0.0, 0.0), |a| (a.get_drawer_left(), a.get_drawer_top()));
        self.show_menu(MenuKind::Drawer { tab: at.tab }, rows, at.x + gx, at.y + gy);
    }

    pub(super) fn drawer_menu_picked(&mut self, tab: &str, label: &str, i: usize) {
        // Its page may have become too low under the open menu: then nothing is pasted.
        let seen = self
            .app()
            .is_some_and(|a| crate::window::second_shell_seen(&a));
        let front = self.drawer_tab().filter(|_| seen);
        if let Some(t) = &mut self.drawer_term {
            // The last row is none of the terminal's own: past its rows a pick only lets its menu go.
            t.on_menu_pick(front.as_ref().map(FrontTab::info).as_ref(), i);
        }
        if label == HIDE_SECOND_SHELL {
            self.drawer_row_picked(tab, label);
            return;
        }
        self.one_find(true);
        self.push_term();
        self.wake_term();
    }
}

/// A grid's size in device pixels; None when it has no room at all.
fn grid_room(w: i32, h: i32) -> Option<(u32, u32)> {
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    (w > 0 && h > 0).then_some((w, h))
}
