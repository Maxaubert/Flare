//! The Files view in the window: which tab's files show, what a click, a key and the row menu do, the file opened from a
//! row and the way back. The lists and the worker are `files_ctl`; the panel itself is `PanelCtl`'s.
//!
//! A click never hands a file to the system: it is cleared on a worker and shown by the panel's own viewers, a script
//! as text. The row menu's "Show in Explorer" (Finder on a Mac) reveals it, and "Put path in the prompt" goes through
//! the guarded step of Attach (`attached`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flare_surfaces::PanelKind;
use flare_surfaces::files;
use flare_term::path_open::{OpenMode, open_term_path};
use flare_win::clipboard_port::COPY_MAX;
use slint::ComponentHandle;

use super::launcher_glue::LauncherMsg;
use super::{AppCtl, TermMsgBox, UiMsg};
use crate::AppWindow;
use crate::clip_flow::copy_async;
use crate::files_ctl::{Act, CANNOT_SHOW, FilesMsg, FilesMsgBox, View, clear_to_show, plain};
use crate::menus_ui::{FILES_COPY, FILES_PROMPT, FILES_REVEAL, MenuKind, files_menu_rows};
use crate::term_ui::TermMsg;

/// The target of a Files panel: it names no file.
const TARGET: &str = "files";

impl AppCtl {
    // ---- what the window shows ----

    /// The Files view and the way back to it follow the front tab's panel (every refresh, after the other panels).
    pub(super) fn sync_files(&mut self, app: &AppWindow, front: Option<&str>) {
        let open = front.and_then(|t| Some((t, self.panels.open_panel(t)?)));
        let (back, tab) = match open {
            Some((t, (PanelKind::Files, _))) => (self.files.came_from_here(t, None), Some(t)),
            Some((t, (_, target))) => (self.files.came_from_here(t, Some(target)), None),
            None => (false, None),
        };
        app.set_panel_files_back(back);
        let view = tab.and_then(|id| {
            let t = self.model.state.tabs.iter().find(|t| t.id == id)?;
            Some(View {
                tab: id.to_string(),
                folder: t.cwd.clone(),
                machine: t.remote.as_ref().map(|m| m.name.clone()),
                refused: self.panels.refused_on(id).map(str::to_string),
            })
        });
        match view {
            Some(v) => {
                let runner = self.git_runner();
                self.files.show(app, &v, runner);
            }
            None => self.files.release(app),
        }
    }

    /// Only the Files view changed: the rest of the window is left as it is.
    fn push_files(&mut self) {
        let Some(app) = self.app() else { return };
        let front = self.model.active_shell().map(|t| t.id.clone());
        self.sync_files(&app, front.as_deref());
        app.window().request_redraw();
    }

    /// The front tab, when its panel is open on the Files view.
    fn files_tab(&self) -> Option<String> {
        let tab = self.model.active_shell()?.id.clone();
        matches!(self.panels.open_panel(&tab), Some((PanelKind::Files, _))).then_some(tab)
    }

    /// The keys go to the panel (never while it is off show).
    pub(super) fn keys_to_panel(&mut self) {
        let Some(app) = self.app().filter(AppWindow::get_panel_shown) else {
            return;
        };
        // A page in the panel may hold the system's keyboard focus.
        self.web.release_focus(crate::window::hwnd_of(&app));
        self.panel_focus_seen = true;
        app.invoke_focus_panel();
    }

    /// "Files" in the launcher's menu: the side panel shows the files of the tab's folder and takes the keys.
    pub(super) fn files_open(&mut self, tab: &str) {
        if self.panels.show(tab, PanelKind::Files, TARGET) {
            self.refresh();
            self.panel_changed(tab);
            self.keys_to_panel();
        }
    }

    /// The header's way back from a file opened here: the list as it was left, with the keys.
    pub(super) fn files_back(&mut self) {
        if let Some(tab) = self.model.active_shell().map(|t| t.id.clone()) {
            self.files_open(&tab);
        }
    }

    // ---- the workers' answers ----

    pub(super) fn files_msg(&mut self, m: FilesMsg) {
        match m {
            FilesMsg::Open { tab, ask, target } => {
                // The person moved on: another click, another tab, another panel.
                if !self.files.is_newest_open(ask) || self.files_tab().as_deref() != Some(&tab) {
                    return;
                }
                let words = match target {
                    Ok(target) => {
                        let had = self.app().is_some_and(|a| a.get_panel_has_focus());
                        if self.panels.show_source(&tab, &target) {
                            self.files.set_opened(&tab, &target);
                            self.refresh();
                            self.panel_changed(&tab);
                            if had {
                                self.keys_to_panel();
                            }
                            return;
                        }
                        CANNOT_SHOW
                    }
                    Err(words) => words,
                };
                self.files.say(&tab, words);
                self.push_files();
            }
            FilesMsg::OpenSource { tab, abs } => {
                if !self.is_shell_tab(&tab) {
                    return;
                }
                if self.panels.show_source(&tab, &abs) {
                    self.refresh();
                    self.panel_changed(&tab);
                } else {
                    // A script on a mapped network drive: its real name is the server's.
                    self.launcher_msg(LauncherMsg::Refused { tab });
                }
            }
            m => {
                if self.files.take(m) {
                    self.push_files();
                }
            }
        }
    }

    // ---- the pointer and the keys ----

    pub(super) fn files_row_clicked(&mut self, i: i32) {
        let Some(tab) = self.files_tab() else { return };
        let act = self.files.activate(&tab, i);
        self.files_act(&tab, act);
    }

    /// A key of the list: the picked row moves and stays in sight.
    pub(super) fn files_key(&mut self, key: &str) {
        let (Some(tab), Some(app)) = (self.files_tab(), self.app()) else {
            return;
        };
        let page = usize::try_from(app.get_panel_files_page_rows()).unwrap_or(1);
        let act = self.files.key(&tab, key, page);
        self.files_act(&tab, act);
        if let Some(row) = self.files.selected_row(&tab) {
            app.invoke_panel_files_reveal(row);
        }
    }

    fn files_act(&mut self, tab: &str, act: Option<Act>) {
        match act {
            Some(Act::Changed) => self.push_files(),
            Some(Act::Open(row)) => {
                if row.odd {
                    // The name shown is not the real one, so there is no file to ask for.
                    self.files.say(tab, CANNOT_SHOW);
                } else {
                    self.files_clear(tab, row.rel);
                }
                self.push_files();
            }
            None => {}
        }
    }

    /// Clears the file of a row on a worker; the answer is a `FilesMsg::Open`.
    fn files_clear(&mut self, tab: &str, rel: String) {
        let Some(root) = self.files.root(tab).map(Path::to_path_buf) else {
            return;
        };
        let ask = self.files.next_open();
        let post = Arc::clone(&self.deps.post);
        let home = self.deps.home.clone();
        let tab = tab.to_string();
        let spawned = std::thread::Builder::new()
            .name("flare-files-open".into())
            .spawn(move || {
                let target = clear_to_show(&root, &rel, &home);
                post(UiMsg::Files(FilesMsgBox(FilesMsg::Open {
                    tab,
                    ask,
                    target,
                })));
            });
        if let Err(e) = spawned {
            log::warn!("could not start the file's check: {e}");
        }
    }

    pub(super) fn files_edited(&mut self, query: &str) {
        let (Some(tab), Some(app)) = (self.files_tab(), self.app()) else {
            return;
        };
        if self.files.edited(&app, &tab, query) {
            self.push_files();
        }
    }

    pub(super) fn files_hide_toggled(&mut self) {
        let Some(tab) = self.files_tab() else { return };
        self.files.hide_toggled(&tab);
        self.push_files();
    }

    // ---- the row menu ----

    pub(super) fn files_menu_open(&self) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|m| matches!(m.kind, MenuKind::Files { .. }))
    }

    /// The menu of row `i`, at a point of the window. A row whose real name is not known has none.
    pub(super) fn files_menu(&mut self, i: i32, x: f32, y: f32) {
        let Some(tab) = self.files_tab() else { return };
        let Some(rel) = self
            .files
            .row(&tab, i)
            .filter(|r| !r.note && !r.odd)
            .map(|r| r.rel.clone())
        else {
            return;
        };
        let Some(root) = self.files.root(&tab).map(Path::to_path_buf) else {
            return;
        };
        self.files.select(&tab, i);
        self.close_overflow_quietly();
        self.show_menu_from(
            MenuKind::Files { tab, rel, root },
            files_menu_rows(),
            x,
            y,
            None,
            false,
        );
    }

    /// A row of that menu was picked (the menu is already closed). The tab must still be in front.
    pub(super) fn files_menu_picked(&mut self, tab: &str, rel: &str, root: &Path, action: &str) {
        if self.front_id().as_deref() != Some(tab) {
            return;
        }
        let path = plain(&files::place(root, rel));
        match action {
            FILES_COPY => {
                let post = Arc::clone(&self.deps.post);
                copy_async(
                    Arc::clone(&self.deps.term.clip_port),
                    path,
                    COPY_MAX,
                    move |ok| post(UiMsg::Term(TermMsgBox(TermMsg::Copied(ok)))),
                );
            }
            FILES_REVEAL => self.files_reveal(path),
            FILES_PROMPT => {
                self.attached(tab, &[PathBuf::from(path)]);
                // Typed or held by a question: the terminal is where the person goes on.
                self.focus_terminal();
                return;
            }
            _ => {}
        }
        self.keys_to_panel();
    }

    /// Shows the file in Explorer or Finder, on a worker. It is only pointed at there, never opened.
    fn files_reveal(&self, path: String) {
        let openers = Arc::clone(&self.deps.term.openers);
        let home = self.deps.home.clone();
        let spawned = std::thread::Builder::new()
            .name("flare-files-reveal".into())
            .spawn(move || {
                if !crate::files_ctl::link_leaves_computer(&path) {
                    let _ = open_term_path("", &path, OpenMode::Reveal, &*openers, &home);
                }
            });
        if let Err(e) = spawned {
            log::warn!("could not start the reveal: {e}");
        }
    }
}
