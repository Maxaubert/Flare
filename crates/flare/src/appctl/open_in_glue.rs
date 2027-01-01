//! Chat or terminal for a tab that the person opens: what the setting says for a normal click, and the small menu of a
//! folder, which offers both.
//!
//! The small menu stands over the folder menu of the New tab arrow or over the folder window, in a slot of its own
//! (`open-in` in `app.slint`). What is under it stays as it is, and has the keys again when the small menu closes.

use std::rc::Rc;

use slint::{ModelRc, VecModel};

use super::{AppCtl, hand_on_right_click, menu_model};
use crate::menus_ui::{MenuKind, OpenAs, is_folder_row, open_in_rows};

/// The small menu while it is open. The folder is kept, not its row: a row can move.
pub(super) struct OpenIn {
    folder: String,
}

impl AppCtl {
    // ---- a new tab of the person's ----

    /// A new tab in `dir` of this computer, opened by the person. Everything that something else asks for (an agent, the
    /// command line, the system, a saved tab) goes to [`AppCtl::open_folder`] and is a terminal.
    pub(super) fn open_place(&mut self, dir: &str, how: OpenAs) -> String {
        let id = self.open_folder(dir);
        match how {
            OpenAs::Set => self.chat_new_tab(&id),
            OpenAs::Chat => self.chat_tab_begins(&id),
            OpenAs::Terminal => {}
        }
        id
    }

    // ---- the small menu ----

    /// A right click on row `i` of the open menu: only a folder of this computer in the folder menu has the small one.
    pub(super) fn menu_row_right(&mut self, i: i32, x: f32, y: f32) {
        let folder = self.menu.as_ref().and_then(|m| {
            let (_, path) = m.rows.get(usize::try_from(i).ok()?)?;
            (matches!(m.kind, MenuKind::Plus) && is_folder_row(path)).then(|| path.clone())
        });
        if let Some(folder) = folder {
            self.open_in_menu(folder, x, y);
        }
    }

    /// The small menu for `folder` at the point. Where no chat can be shown there is none: one choice is no menu.
    pub(super) fn open_in_menu(&mut self, folder: String, x: f32, y: f32) {
        if !self.chats_here() {
            return;
        }
        let Some(app) = self.app() else { return };
        self.clear_tip();
        self.open_in = Some(OpenIn { folder });
        let rows = menu_model(&open_in_rows());
        app.set_open_in_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
        app.set_open_in_x(x);
        app.set_open_in_y(y);
        app.set_open_in_open(true);
        app.invoke_open_in_shown();
    }

    /// The small menu goes, and what it stood over has the keys again. Nothing when it was not open: a pick closes it
    /// before the menu itself says that it is done.
    pub(super) fn close_open_in(&mut self) {
        if self.take_open_in().is_none() {
            return;
        }
        if self.rfolder.is_some() {
            self.focus_terminal();
        } else if self.menu.is_some()
            && let Some(app) = self.app()
        {
            app.invoke_menu_focus();
        }
    }

    pub(super) fn take_open_in(&mut self) -> Option<OpenIn> {
        let open = self.open_in.take()?;
        if let Some(app) = self.app() {
            app.set_open_in_open(false);
        }
        Some(open)
    }

    /// A pick: the menu or the window under it goes too, and the folder opens. The setting stays as it is.
    pub(super) fn open_in_picked(&mut self, i: i32) {
        let Some(open) = self.take_open_in() else {
            return;
        };
        let how = usize::try_from(i).ok().and_then(|i| {
            let rows = open_in_rows();
            rows.get(i).map(|(_, how)| *how)
        });
        let Some(how) = how else { return };
        self.drop_rfolder();
        self.open_recent(&open.folder, how);
        self.refresh();
    }

    /// A right click beside it: only the small menu closes, and the same click goes to what is under the point.
    pub(super) fn open_in_outside_right(&mut self, x: f32, y: f32) {
        self.close_open_in();
        hand_on_right_click(self.weak.clone(), x, y);
    }
}
