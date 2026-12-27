//! The sidebar's groups by computer and the name typed in a tab's row, on the UI thread (2026-12-26): the headers the
//! rows wear, a group carried or folded by its header, and a name's start, end and escape. The sums are `tab_groups`'s.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use flare_settings::sidebar::{
    folded_computers, here_icon, here_name, set_computer_folded, set_here_icon, set_here_name,
};
use flare_tabs::tab_drag::Release;
use flare_tabs::tab_drop::Lane;
use flare_tabs::tabs::{TabKind, computer};

use super::{AppCtl, MenuKind, SettingsMsg, UiMsg};
use crate::computer_look::{ComputerIcon, MachineEdit, code_of, word_of};
use crate::machines_page::MachinesMsg;
use crate::menus_ui::{COMPUTER_ICON_PREFIX, COMPUTER_RENAME, computer_menu_rows};
use crate::tab_groups::{
    GroupDrag, GroupFacts, HERE, Over, Slot, SlotIn, groups, hair_at, slots, wear_groups,
};
use crate::tabs_ui::RowData;

/// Before a computer's key: what the name field of its header is called, as a tab's is called by the tab's id
/// (`sidebar.slint` builds the same).
const HEAD_FIELD: &str = "computer:";

/// What the controller keeps for the groups and the typed name.
#[derive(Default)]
pub(super) struct Groups {
    pub drag: GroupDrag,
    /// The header a press was on, for the click.
    pressed: Option<String>,
    /// The tabs seen since the restore: a new one in front opens its folded group.
    pub seen: Option<HashSet<String>>,
    /// The tab whose name is typed now (or a computer: [`HEAD_FIELD`] and its key), and the name its field was opened with.
    renaming: Option<(String, String)>,
    /// The linked computers with a change on its way to `machines.json`, as they were before it.
    pub unsaved: HashMap<String, crate::machines::Machine>,
    /// The machines that did not answer at the last look.
    offline: Vec<String>,
    /// Where the pointer was last, in css pixels.
    pub pointer: (f32, f32),
}

impl AppCtl {
    /// The ids of the machines with an open tab that do not answer (the state behind the line in their terminals, rule
    /// 1613). A machine with no open tab is not asked, so nothing is said of it.
    pub(super) fn offline_machines(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in &self.model.state.tabs {
            if let Some(m) = &t.remote
                && !out.contains(&m.id)
                && self.model.remote_live(&t.id).is_some_and(|l| l.silent())
            {
                out.push(m.id.clone());
            }
        }
        out
    }

    /// Whether a machine stopped or started to answer since the last look: the headers say it.
    pub(super) fn offline_changed(&mut self) -> bool {
        let now = self.offline_machines();
        let changed = now != self.groups.offline;
        self.groups.offline = now;
        changed
    }

    /// Puts the groups on the rows of this refresh, the carried group's offset with them.
    pub(super) fn wear_groups(&mut self, rows: &mut [RowData]) {
        self.open_group_of_new_front();
        if self
            .groups
            .renaming
            .as_ref()
            .is_some_and(|(id, _)| match id.strip_prefix(HEAD_FIELD) {
                Some(key) => !groups(&self.model.state.tabs).iter().any(|(k, _)| k == key),
                None => !rows.iter().any(|r| &r.id == id),
            })
        {
            self.end_rename();
        }
        // An icon picked for a machine stands on its tabs' rows too, when they wear one.
        for (r, t) in rows.iter_mut().zip(&self.model.state.tabs) {
            if let Some(tag) = &t.remote
                && let Some(m) = self.machines.iter().find(|m| m.id == tag.id)
            {
                r.machine = code_of(m.look());
            }
        }
        let folded = folded_computers(&self.prefs);
        let offline = self.offline_machines();
        wear_groups(
            rows,
            &self.model.state.tabs,
            &GroupFacts {
                folded: &folded,
                offline: &offline,
                here: self.here_look(),
                machine: &|id| {
                    let m = self.machines.iter().find(|m| m.id == id)?;
                    Some((m.name.clone(), code_of(m.look())))
                },
                searching: !self.query.trim().is_empty(),
            },
        );
        self.groups.offline = offline;
        if self.groups.drag.carrying() {
            for (i, r) in rows.iter_mut().enumerate() {
                let d = self.groups.drag.offset(i);
                r.offset_css += d;
                if let Over::Header(h) = &mut r.group.over {
                    h.offset = d;
                }
            }
        }
    }

    /// A tab that opened in front while its group is folded opens the group: nobody opens a tab to see nothing.
    fn open_group_of_new_front(&mut self) {
        if !self.model.restore_done() {
            return;
        }
        let ids: HashSet<String> = self.model.state.tabs.iter().map(|t| t.id.clone()).collect();
        if let Some(seen) = &self.groups.seen
            && let Some(front) = self.model.active()
            && front.kind != TabKind::Settings
            && !seen.contains(&front.id)
            && self.model.grouped()
        {
            let key = computer(front).unwrap_or(HERE).to_string();
            set_computer_folded(&self.prefs, &key, false);
        }
        self.groups.seen = Some(ids);
    }

    /// Where the rows drawn now stand, the first one's slot at `top`.
    pub(super) fn row_slots(&self, top: f64) -> Vec<Slot> {
        let rows: Vec<SlotIn> = self.view.rows.iter().map(SlotIn::of).collect();
        slots(&rows, top, hair_at(self.scale))
    }

    /// How far the card at `index` may be carried: the list, or its own group when there are groups.
    pub(super) fn carry_room(&self, index: usize, lanes: &[Lane], list: (f64, f64)) -> (f64, f64) {
        if !self.model.grouped() {
            return list;
        }
        let r = flare_tabs::tabs::drop_range(&self.model.state.tabs, index);
        match (lanes.get(r.start), lanes.get(r.end.wrapping_sub(1))) {
            (Some(a), Some(b)) => (a.left, b.left + b.width),
            _ => list,
        }
    }

    pub(super) fn head_press(&mut self, key: &str, p: [f64; 4]) {
        self.clear_tip();
        let [y, first_row_top, rows_top, rows_bottom] = p;
        // As a tab's: nothing is carried or folded while Find a tab filters.
        if !self.query.trim().is_empty() {
            return;
        }
        let groups: Vec<(String, Range<usize>)> = groups(&self.model.state.tabs);
        let slots = self.row_slots(first_row_top);
        let bounds = (rows_top, rows_bottom);
        let took = self.groups.drag.press(key, y, &groups, &slots, bounds);
        self.groups.pressed = took.then(|| key.to_string());
    }

    pub(super) fn head_moved(&mut self, y: f64) {
        let was = self.groups.drag.carrying();
        self.groups.drag.moved(y);
        if was || self.groups.drag.carrying() {
            self.refresh();
        }
    }

    pub(super) fn head_released(&mut self) {
        let pressed = self.groups.pressed.take();
        match self.groups.drag.release() {
            Release::Pick => {
                if let Some(key) = pressed {
                    self.fold_group(&key);
                }
            }
            Release::Drop { id, slot } => {
                let machine = (id != HERE).then_some(id.as_str());
                self.model.move_group(machine, slot);
            }
            Release::Nothing => {}
        }
        self.refresh_and_leave();
    }

    /// Folds a computer's tabs, or opens them.
    pub(crate) fn fold_group(&mut self, key: &str) {
        // A fold with no press before it (assistive technology): a field folded away would keep the keys unseen.
        self.rename_done();
        let folded = folded_computers(&self.prefs).iter().any(|k| k == key);
        set_computer_folded(&self.prefs, key, !folded);
        if let Some(app) = self.app() {
            app.invoke_side_fold_soon();
        }
        self.refresh();
    }

    // ---- a computer's name and icon ----------------------------------------------------------------------------

    /// This computer's name in Flare and its icon's number: what was typed and picked, else its own.
    fn here_look(&self) -> (String, i32) {
        let (own, logo) = crate::tab_groups::here();
        let name = Some(here_name(&self.prefs)).filter(|n| !n.is_empty());
        let icon = ComputerIcon::parse(&here_icon(&self.prefs));
        (
            name.unwrap_or_else(|| own.to_string()),
            icon.map_or(logo, ComputerIcon::code),
        )
    }

    /// The same for the session windows: the name and the icon's word.
    pub(super) fn here_label(&self) -> (String, &'static str) {
        let word = match ComputerIcon::parse(&here_icon(&self.prefs)) {
            None => super::session_rows::HERE.1,
            icon => word_of(icon),
        };
        (self.here_look().0, word)
    }

    /// A right-click on a computer's header.
    pub(crate) fn open_computer_menu(&mut self, key: &str, x: f32, y: f32) {
        let (picked, system) = if key == HERE {
            let picked = ComputerIcon::parse(&here_icon(&self.prefs));
            (picked, ComputerIcon::parse(super::session_rows::HERE.1))
        } else {
            // A machine taken out of the list keeps its open tabs; there is nothing left to name.
            let Some(m) = self.machines.iter().find(|m| m.id == key) else {
                return;
            };
            (m.icon, ComputerIcon::of_system(m.kind))
        };
        let rows = computer_menu_rows(picked, system);
        self.show_menu(MenuKind::Computer { key: key.into() }, rows, x, y);
    }

    pub(super) fn computer_menu_picked(&mut self, key: &str, action: &str) {
        if action == COMPUTER_RENAME {
            self.begin_computer_rename(key);
        } else if let Some(word) = action.strip_prefix(COMPUTER_ICON_PREFIX) {
            self.edit_computer(key, MachineEdit::Icon(ComputerIcon::parse(word)));
        }
        self.refresh();
    }

    /// The header's name becomes a field, as a tab's does.
    fn begin_computer_rename(&mut self, key: &str) {
        let name = if key == HERE {
            Some(self.here_look().0)
        } else {
            let m = self.machines.iter().find(|m| m.id == key);
            m.map(|m| m.name.clone())
        };
        if let Some(name) = name {
            self.open_name_field(&format!("{HEAD_FIELD}{key}"), name);
        }
    }

    /// Keeps a name or an icon: this computer's in the preferences, a linked machine's in `machines.json`, which
    /// Settings > Machines saves and shows. The window shows it at once.
    fn edit_computer(&mut self, key: &str, edit: MachineEdit) {
        if key == HERE {
            match edit {
                MachineEdit::Name(typed) => {
                    let typed = crate::pairing::clean_name(&typed);
                    let own = typed == crate::tab_groups::here().0;
                    set_here_name(&self.prefs, if own { "" } else { &typed });
                }
                MachineEdit::Icon(icon) => set_here_icon(&self.prefs, word_of(icon)),
            }
            return;
        }
        let mut list = self.machines.clone();
        let Some(m) = list.iter_mut().find(|m| m.id == key) else {
            return;
        };
        // Of two quick changes the first one's "before" counts: neither is saved yet.
        let was = self.groups.unsaved.entry(key.to_string());
        was.or_insert_with(|| m.clone());
        edit.apply(m);
        self.set_machines(list);
        let id = key.to_string();
        (self.deps.post)(UiMsg::Settings(SettingsMsg::Machines(MachinesMsg::Edit {
            id,
            edit,
        })));
    }

    /// The change could not be saved: the computer looks as before, the others stay as they are, and a notice says why
    /// (Settings need not be open).
    pub(super) fn machine_unsaved(&mut self, id: &str, line: &str) {
        if let Some(was) = self.groups.unsaved.remove(id) {
            let mut list = self.machines.clone();
            if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                *m = was;
            }
            self.set_machines(list);
        }
        if let Some(s) = self.settings.clone()
            && let Ok(mut s) = s.try_borrow_mut()
        {
            s.show_notice(line);
        }
    }

    // ---- the name typed in the row ------------------------------------------------------------------------------

    /// "Rename tab": the row's name becomes a field with the name selected. It has the keys until it is done.
    pub(crate) fn begin_rename(&mut self, id: &str) {
        self.rename_done();
        let at = self.model.state.tabs.iter().position(|t| t.id == id);
        let Some(at) = at.filter(|&i| self.model.state.tabs[i].kind == TabKind::Shell) else {
            return;
        };
        let label = self.model.labels().get(at).cloned().unwrap_or_default();
        self.open_name_field(id, label);
    }

    fn open_name_field(&mut self, id: &str, label: String) {
        let Some(app) = self.app() else { return };
        // The page may hold the Windows keyboard focus: the field could not have the keys.
        let hwnd = crate::window::hwnd_of(&app);
        self.web.release_focus(hwnd);
        self.groups.renaming = Some((id.to_string(), label.clone()));
        app.set_rename_text(label.into());
        app.set_rename_id(id.into());
        self.refresh();
    }

    /// The field goes: its tab, and what was typed in it unless that is the name it was opened with.
    fn end_rename(&mut self) -> Option<(String, Option<String>)> {
        let (id, was) = self.groups.renaming.take()?;
        let app = self.app()?;
        let typed = app.get_rename_text().to_string();
        app.set_rename_id("".into());
        let same = typed.trim() == was.trim();
        Some((id, (!same).then_some(typed)))
    }

    /// The name is kept as it stands (a press elsewhere, another menu): whoever took the keys has them.
    pub(super) fn rename_done(&mut self) {
        let Some((id, typed)) = self.end_rename() else {
            return;
        };
        // A name left as it was stays automatic: it goes on with the folder, also when that moved on meanwhile.
        if let Some(name) = typed {
            match id.strip_prefix(HEAD_FIELD) {
                Some(key) => self.edit_computer(key, MachineEdit::Name(name)),
                None => {
                    self.model.set_name(&id, &name);
                }
            }
        }
        self.refresh();
    }

    /// The field says it is done: by Enter (`entered`), then the terminal has the keys again, or because it lost them.
    pub(super) fn rename_entered(&mut self, entered: bool) {
        if self.groups.renaming.is_none() {
            return;
        }
        self.rename_done();
        if entered {
            self.refresh_and_leave();
        }
    }

    /// Escape: the name stays as it was.
    pub(super) fn rename_cancel(&mut self) {
        if self.end_rename().is_some() {
            self.refresh_and_leave();
        }
    }

    /// A press anywhere in the window: away from the row it keeps the name. On the row, the field and the card tell it.
    pub(super) fn rename_pressed_away(&mut self) {
        let Some((id, _)) = self.groups.renaming.clone() else {
            return;
        };
        let Some(app) = self.app() else { return };
        let (x, y) = self.groups.pointer;
        let top = f64::from(super::BAR_H + 50.0 + app.get_side_list_scroll());
        let head = id.strip_prefix(HEAD_FIELD);
        let at = self.view.rows.iter().position(|r| match head {
            Some(key) => matches!(&r.group.over, Over::Header(h) if h.key == key),
            None => r.id == id,
        });
        let slot = at.and_then(|i| self.row_slots(top).get(i).copied());
        let on_card = slot.is_some_and(|s| {
            let y = f64::from(y);
            let (from, tall) = if head.is_some() {
                (s.head, 30.0)
            } else {
                (s.card, 46.0)
            };
            y >= from && y < from + tall && x >= 8.0 && x < app.get_sidebar_width() - 8.0
        });
        if !on_card {
            self.rename_done();
        }
    }
}
