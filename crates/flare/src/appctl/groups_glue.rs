//! The sidebar's groups by computer and the name typed in a tab's row, on the UI thread (2026-12-26): the headers the
//! rows wear, a group carried or folded by its header, and a name's start, end and escape. The sums are `tab_groups`'s.

use std::collections::HashSet;
use std::ops::Range;

use flare_settings::sidebar::{folded_computers, set_computer_folded};
use flare_tabs::tab_drag::Release;
use flare_tabs::tab_drop::Lane;
use flare_tabs::tabs::{TabKind, computer};

use super::AppCtl;
use crate::tab_groups::{
    GroupDrag, GroupFacts, HERE, Over, Slot, SlotIn, groups, hair_at, slots, wear_groups,
};
use crate::tabs_ui::RowData;

/// What the controller keeps for the groups and the typed name.
#[derive(Default)]
pub(super) struct Groups {
    pub drag: GroupDrag,
    /// The header a press was on, for the click.
    pressed: Option<String>,
    /// The tabs seen since the restore: a new one in front opens its folded group.
    seen: Option<HashSet<String>>,
    /// The tab whose name is typed now.
    renaming: Option<String>,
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
            .is_some_and(|id| !rows.iter().any(|r| &r.id == id))
        {
            self.end_rename();
        }
        let folded = folded_computers(&self.prefs);
        let offline = self.offline_machines();
        wear_groups(
            rows,
            &self.model.state.tabs,
            &GroupFacts {
                folded: &folded,
                offline: &offline,
                machine: &|id| {
                    let m = self.machines.iter().find(|m| m.id == id)?;
                    Some((m.name.clone(), m.kind))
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

    // ---- the name typed in the row ------------------------------------------------------------------------------

    /// "Rename tab": the row's name becomes a field with the name selected. It has the keys until it is done.
    pub(crate) fn begin_rename(&mut self, id: &str) {
        self.rename_done();
        let at = self.model.state.tabs.iter().position(|t| t.id == id);
        let Some(at) = at.filter(|&i| self.model.state.tabs[i].kind == TabKind::Shell) else {
            return;
        };
        let label = self.model.labels().get(at).cloned().unwrap_or_default();
        let Some(app) = self.app() else { return };
        // The page may hold the Windows keyboard focus: the field could not have the keys.
        let hwnd = crate::window::hwnd_of(&app);
        self.web.release_focus(hwnd);
        self.groups.renaming = Some(id.to_string());
        app.set_rename_text(label.into());
        app.set_rename_id(id.into());
        self.refresh();
    }

    /// The field goes; what was typed in it.
    fn end_rename(&mut self) -> Option<(String, String)> {
        let id = self.groups.renaming.take()?;
        let app = self.app()?;
        let typed = app.get_rename_text().to_string();
        app.set_rename_id("".into());
        Some((id, typed))
    }

    /// The name is kept as it stands (a press elsewhere, another menu): whoever took the keys has them.
    pub(super) fn rename_done(&mut self) {
        let Some((id, typed)) = self.end_rename() else {
            return;
        };
        self.keep_name(&id, &typed);
        self.refresh();
    }

    /// A name left as it was stays automatic: it goes on with the folder.
    fn keep_name(&mut self, id: &str, typed: &str) {
        let shown = self
            .model
            .state
            .tabs
            .iter()
            .position(|t| t.id == id)
            .and_then(|i| self.model.labels().get(i).cloned());
        if shown.as_deref() != Some(typed.trim()) {
            self.model.set_name(id, typed);
        }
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
        let Some(id) = self.groups.renaming.clone() else {
            return;
        };
        let Some(app) = self.app() else { return };
        let (x, y) = self.groups.pointer;
        let top = f64::from(super::BAR_H + 50.0 + app.get_side_list_scroll());
        let at = self.view.rows.iter().position(|r| r.id == id);
        let slot = at.and_then(|i| self.row_slots(top).get(i).copied());
        let on_card = slot.is_some_and(|s| {
            let y = f64::from(y);
            y >= s.card && y < s.card + 46.0 && x >= 8.0 && x < app.get_sidebar_width() - 8.0
        });
        if !on_card {
            self.rename_done();
        }
    }
}
