//! The second shell's drawer on the UI thread (`crate::shell_drawer`).

use flare_render::metrics::grid_dims;
use flare_settings::drawer::{drawer_height, set_drawer_height};
use flare_tabs::tabs::TabKind;

use super::AppCtl;
use crate::AppWindow;
use crate::shell_drawer::{Birth, DRAWER_MIN, DrawerParts, MAIN_MIN, clamp_height};

impl AppCtl {
    /// The window's part of the drawer. A controller without it has no second shell at all.
    pub fn set_drawer(&mut self, parts: DrawerParts) {
        self.drawer.set_parts(parts);
        self.sync_drawer();
    }

    /// Ctrl+Shift+J (Cmd+Shift+J on a Mac): shows the front tab's second shell with the keyboard, or hides it. Only a
    /// local tab with a running shell has one: anywhere else the key is taken and nothing happens.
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
        if !front.alive {
            return;
        }
        // A hidden shell that has just ended is not shown again.
        self.drawer.drain();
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

    /// The columns and rows of a drawer that opens now, so its shell is born at the size it is shown at.
    fn drawer_birth_size(&self) -> (usize, usize) {
        let size = self.app().and_then(|app| {
            let scale = app.get_scale();
            // The window snaps both heights to whole device pixels.
            let px = |css: f32| (css * scale).round() as i32;
            let height = clamp_height(drawer_height(&self.prefs) as f32, app.get_drawer_page_h());
            grid_room(
                app.get_drawer_phys_width(),
                px(height) - px(app.get_drawer_edge_h()),
            )
        });
        match size {
            Some((w, h)) => grid_dims(w, h, &(self.deps.term.metrics)()),
            None => self.deps.host.dims(),
        }
    }

    /// Whether the tab in front shows its second shell.
    pub(crate) fn drawer_open_for_front(&self) -> bool {
        self.model
            .active_shell()
            .is_some_and(|t| self.drawer.is_open(&t.id))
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
        if let Some(id) = self.front_id() {
            self.drawer.set_keys(&id, on);
        }
        self.sync_drawer();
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
        let front = self.model.active_shell().map(|t| t.id.as_str());
        let keys = self.drawer.show(front, || (self.deps.term.metrics)());
        if let Some(app) = self.app() {
            app.set_drawer_h(drawer_height(&self.prefs) as f32);
            app.set_drawer_keys(keys == Some(true));
            app.set_drawer_open(keys.is_some());
        }
    }
}

/// A grid's size in device pixels; None when it has no room at all.
fn grid_room(w: i32, h: i32) -> Option<(u32, u32)> {
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    (w > 0 && h > 0).then_some((w, h))
}
