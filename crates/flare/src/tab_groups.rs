//! The sidebar's tabs grouped by computer (2026-12-26): what each group's header says, where every row stands with the
//! headers and folds counted in, and the drag of a whole group by its header.
//!
//! The header is drawn in the slot of the group's first row, so the row model keeps one entry a tab and every index
//! means a tab. `TabModel` keeps the tabs of one computer together. Pure.

use crate::tabs_ui::RowData;
use flare_tabs::tab_drag::{Release, TabDrag};
use flare_tabs::tab_drop::Lane;
use flare_tabs::tabs::{Os, Tab, TabKind, computer, on_two_computers};
use std::ops::Range;

/// The key of the group of this computer: no machine has an empty id.
pub const HERE: &str = "";

/// One card, the gap under a row, a header and the gap under it, and the ground on each side of a group's line.
pub const ROW_H: f64 = 46.0;
pub const ROW_GAP: f64 = 4.0;
const HEAD_H: f64 = 30.0;
const HEAD_GAP: f64 = 2.0;
const LINE_PAD: f64 = 4.0;

/// The marks a folded header shows, as bits: a tab that needs you, one that works, one that finished, one that failed.
pub const MARK_QUESTION: i32 = 1;
pub const MARK_WORKING: i32 = 2;
pub const MARK_FINISHED: i32 = 4;
pub const MARK_FAILED: i32 = 8;

/// A computer's header over its first row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Header {
    /// The machine's id, [`HERE`] for this computer.
    pub key: String,
    pub name: String,
    /// As [`crate::tabs_ui::machine_int`]: 1 a Mac, 2 a PC, 3 not known.
    pub logo: i32,
    pub offline: bool,
    pub folded: bool,
    pub count: i32,
    /// The `MARK_*` bits of its tabs.
    pub marks: i32,
    /// The tab in front is one of its tabs.
    pub front: bool,
    /// The first group: no line above it.
    pub first: bool,
    /// Its place while it is carried or makes room, in css pixels.
    pub offset: f32,
}

/// What stands over a row in its slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Over {
    #[default]
    Nothing,
    Header(Header),
    /// The line alone, over Settings: it is on no computer.
    Line,
}

/// A row's part in the groups; the default is a sidebar without groups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowGroup {
    /// The rows are grouped: the header says the computer, so the row does not.
    pub grouped: bool,
    /// Its group is folded: the row is not drawn and takes no room.
    pub folded: bool,
    /// Its computer does not answer: the card is a little dimmer.
    pub away: bool,
    pub over: Over,
}

/// A machine's name and system by its id.
pub type MachineOf<'a> = dyn Fn(&str) -> Option<(String, Option<Os>)> + 'a;

/// What the headers need to know besides the tabs.
pub struct GroupFacts<'a> {
    /// The keys of the folded groups.
    pub folded: &'a [String],
    /// The ids of the machines that do not answer.
    pub offline: &'a [String],
    /// A machine's name and system as they are known now.
    pub machine: &'a MachineOf<'a>,
    /// The find box holds a word: every group is open and one with no match has no header.
    pub searching: bool,
}

/// What this computer's group is called, and its logo.
pub fn here() -> (&'static str, i32) {
    if cfg!(target_os = "macos") {
        ("This Mac", 1)
    } else {
        ("This PC", 2)
    }
}

fn mark_bit(state: i32) -> i32 {
    match state {
        1 => MARK_WORKING,
        2 => MARK_QUESTION,
        3 => MARK_FINISHED,
        4 => MARK_FAILED,
        _ => 0,
    }
}

fn logo_of(kind: Option<Os>) -> i32 {
    match kind {
        Some(Os::Mac) => 1,
        Some(Os::Pc) => 2,
        None => 3,
    }
}

/// The groups in their order: each one's key and its rows. Empty while all tabs are on one computer. Settings is in none.
pub fn groups(tabs: &[Tab]) -> Vec<(String, Range<usize>)> {
    let mut out: Vec<(String, Range<usize>)> = Vec::new();
    if !on_two_computers(tabs) {
        return out;
    }
    for (i, t) in tabs.iter().enumerate() {
        if t.kind == TabKind::Settings {
            continue;
        }
        let key = computer(t).unwrap_or(HERE);
        match out.last_mut() {
            Some((k, r)) if k == key && r.end == i => r.end = i + 1,
            _ => out.push((key.to_string(), i..i + 1)),
        }
    }
    out
}

/// Puts the groups on `rows` (one for each of `tabs`, in their order).
pub fn wear_groups(rows: &mut [RowData], tabs: &[Tab], facts: &GroupFacts<'_>) {
    for r in rows.iter_mut() {
        r.group = RowGroup::default();
    }
    let groups = groups(tabs);
    if groups.is_empty() || rows.len() != tabs.len() {
        return;
    }
    for r in rows.iter_mut() {
        r.group.grouped = true;
    }
    // The first header that is drawn has no line above it.
    let mut first = true;
    for (key, range) in groups {
        let folded = !facts.searching && facts.folded.contains(&key);
        let own = &mut rows[range.clone()];
        if !own.iter().any(|r| r.kept) {
            continue;
        }
        let marks = own.iter().fold(0, |m, r| m | mark_bit(r.mark_state));
        let front = own.iter().any(|r| r.active);
        let away = facts.offline.contains(&key);
        for r in own.iter_mut() {
            r.group.folded = folded;
            r.group.away = away;
        }
        let (name, logo) = if key == HERE {
            let (name, logo) = here();
            (name.to_string(), logo)
        } else {
            let tag = tabs[range.start].remote.as_ref();
            (facts.machine)(&key)
                .map(|(name, kind)| (name, logo_of(kind)))
                .or_else(|| tag.map(|m| (m.name.clone(), logo_of(m.kind))))
                .unwrap_or_else(|| (key.clone(), 3))
        };
        own[0].group.over = Over::Header(Header {
            offline: away,
            count: i32::try_from(range.len()).unwrap_or(i32::MAX),
            key,
            name,
            logo,
            folded,
            marks,
            front,
            first,
            offset: 0.0,
        });
        first = false;
    }
    if let Some(last) = rows.last_mut()
        && last.settings
        && last.kept
        && !first
    {
        last.group.over = Over::Line;
    }
}

/// What a row's slot is made of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotIn {
    pub kept: bool,
    pub folded: bool,
    /// 0 nothing over the row, 1 a header, 2 the line alone.
    pub head: i32,
    /// The first header: no line above it.
    pub first: bool,
}

impl SlotIn {
    pub fn of(r: &RowData) -> Self {
        let (head, first) = match &r.group.over {
            Over::Nothing => (0, false),
            Over::Header(h) => (1, h.first),
            Over::Line => (2, false),
        };
        Self {
            kept: r.kept,
            folded: r.group.folded,
            head,
            first,
        }
    }

    pub fn of_slint(r: &crate::TabRow) -> Self {
        Self {
            kept: r.kept,
            folded: r.folded,
            head: r.head,
            first: r.head_first,
        }
    }
}

/// Where a row stands, in css pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// The slot's own top and foot; the next slot starts at the foot.
    pub top: f64,
    pub foot: f64,
    /// The top of the header's box (with no header, the card's top).
    pub head: f64,
    /// The card's top.
    pub card: f64,
}

/// A hairline at window scale `k`, as `Px.hair` draws it.
pub fn hair_at(k: f64) -> f64 {
    k.floor().max(1.0) / k
}

/// The slots of the rows from `top` down: the same sums as `sidebar.slint`. A row the find box hides keeps the gap under
/// it, a folded one keeps nothing.
pub fn slots(rows: &[SlotIn], top: f64, hair: f64) -> Vec<Slot> {
    let mut y = top;
    rows.iter()
        .map(|r| {
            let line = if r.first { 0.0 } else { 2.0 * LINE_PAD + hair };
            let (head, card) = match r.head {
                1 => (y + line, y + line + HEAD_H + HEAD_GAP),
                2 => (y + 2.0 * LINE_PAD + hair, y + 2.0 * LINE_PAD + hair),
                _ => (y, y),
            };
            let foot = card
                + if r.folded {
                    0.0
                } else if r.kept {
                    ROW_H + ROW_GAP
                } else {
                    ROW_GAP
                };
            let slot = Slot {
                top: y,
                foot,
                head,
                card,
            };
            y = foot;
            slot
        })
        .collect()
}

/// The lanes of a tab's drag: every card where it stands.
pub fn card_lanes(slots: &[Slot]) -> Vec<Lane> {
    slots
        .iter()
        .map(|s| Lane {
            left: s.card,
            width: ROW_H,
            mid: s.card + ROW_H / 2.0,
        })
        .collect()
}

/// The drag of a group by its header.
#[derive(Default)]
pub struct GroupDrag {
    drag: TabDrag,
    /// Each group's rows, as they were at the press.
    blocks: Vec<Range<usize>>,
}

impl GroupDrag {
    /// A press on the header of `key` at `y`; `bounds` are the list's ends on the screen. False when no such group.
    pub fn press(
        &mut self,
        key: &str,
        y: f64,
        groups: &[(String, Range<usize>)],
        slots: &[Slot],
        bounds: (f64, f64),
    ) -> bool {
        self.cancel();
        let Some(at) = groups.iter().position(|(k, _)| k == key) else {
            return false;
        };
        let mut lanes = Vec::with_capacity(groups.len());
        for (_, r) in groups {
            let (Some(a), Some(b)) = (slots.get(r.start), slots.get(r.end - 1)) else {
                return false;
            };
            let width = b.foot - a.top;
            lanes.push(Lane {
                left: a.top,
                width,
                mid: a.top + width / 2.0,
            });
        }
        // A group stays between the first group's top and the last one's foot: Settings is below them.
        let low = lanes.first().map_or(bounds.0, |l| l.left);
        let high = lanes.last().map_or(bounds.1, |l| l.left + l.width);
        self.blocks = groups.iter().map(|(_, r)| r.clone()).collect();
        self.drag.press(key, at, y, lanes, (low, high), false)
    }

    pub fn moved(&mut self, y: f64) {
        self.drag.moved(y);
    }

    /// `Pick` is a click: the group folds or opens. A drop's `slot` is a place among the groups.
    pub fn release(&mut self) -> Release {
        self.drag.release()
    }

    pub fn cancel(&mut self) {
        self.drag.cancel();
    }

    pub fn carrying(&self) -> bool {
        self.drag.carry().is_some_and(|c| c.live)
    }

    /// How far row `i` and what stands over it are moved.
    pub fn offset(&self, i: usize) -> f32 {
        if !self.carrying() {
            return 0.0;
        }
        let Some(g) = self.blocks.iter().position(|b| b.contains(&i)) else {
            return 0.0;
        };
        match self.drag.carry() {
            Some(c) if c.from == g => c.d as f32,
            _ => self.drag.slide(g) as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_tabs::tabs::MachineTag;

    fn tab(id: &str, machine: Option<&str>) -> Tab {
        Tab {
            id: id.into(),
            kind: if id == "settings" {
                TabKind::Settings
            } else {
                TabKind::Shell
            },
            cwd: format!("/{id}"),
            pending: None,
            remote: machine.map(MachineTag::of_id),
        }
    }

    fn rows(tabs: &[Tab]) -> Vec<RowData> {
        tabs.iter()
            .map(|t| RowData {
                id: t.id.clone(),
                kept: true,
                settings: t.kind == TabKind::Settings,
                ..RowData::default()
            })
            .collect()
    }

    fn wear(tabs: &[Tab], rows: &mut [RowData], folded: &[&str], searching: bool) {
        let folded: Vec<String> = folded.iter().map(|s| s.to_string()).collect();
        wear_groups(
            rows,
            tabs,
            &GroupFacts {
                folded: &folded,
                offline: &["office".to_string()],
                machine: &|id| (id == "mini").then(|| ("Mac Mini".to_string(), Some(Os::Mac))),
                searching,
            },
        );
    }

    fn head(r: &RowData) -> Option<&Header> {
        match &r.group.over {
            Over::Header(h) => Some(h),
            _ => None,
        }
    }

    fn mixed() -> Vec<Tab> {
        vec![
            tab("a", None),
            tab("b", None),
            tab("x", Some("mini")),
            tab("y", Some("mini")),
            tab("o", Some("office")),
            tab("settings", None),
        ]
    }

    #[test]
    fn tabs_on_one_computer_wear_no_group() {
        for tabs in [
            vec![tab("a", None), tab("settings", None)],
            vec![tab("x", Some("mini")), tab("settings", None)],
            Vec::new(),
        ] {
            let mut r = rows(&tabs);
            wear(&tabs, &mut r, &["", "mini"], false);
            assert!(r.iter().all(|r| r.group == RowGroup::default()));
        }
    }

    #[test]
    fn each_computers_first_row_carries_its_header() {
        let tabs = mixed();
        let mut r = rows(&tabs);
        r[2].mark_state = 2;
        r[3].mark_state = 1;
        r[3].active = true;
        wear(&tabs, &mut r, &["mini"], false);
        assert!(r.iter().all(|r| r.group.grouped));
        let here_head = head(&r[0]).unwrap();
        assert_eq!((here_head.name.as_str(), here_head.logo), here());
        assert!(here_head.first && !here_head.folded && !here_head.offline);
        assert_eq!(here_head.count, 2);
        assert!(head(&r[1]).is_none());
        let mini = head(&r[2]).unwrap();
        assert_eq!((mini.name.as_str(), mini.logo), ("Mac Mini", 1));
        assert!(mini.folded && mini.front && !mini.first);
        assert_eq!(mini.marks, MARK_QUESTION | MARK_WORKING);
        assert!(r[2].group.folded && r[3].group.folded && !r[4].group.folded);
        // A machine that is not in the list keeps its tag's name; its system is not known.
        let office = head(&r[4]).unwrap();
        assert_eq!((office.name.as_str(), office.logo), ("office", 3));
        assert!(office.offline && r[4].group.away && !r[3].group.away);
        assert_eq!(r[5].group.over, Over::Line);
    }

    #[test]
    fn a_search_opens_every_group_and_leaves_out_one_with_no_match() {
        let tabs = mixed();
        let mut r = rows(&tabs);
        for i in [0, 1, 2, 4, 5] {
            r[i].kept = false;
        }
        wear(&tabs, &mut r, &["mini"], true);
        assert!(head(&r[0]).is_none());
        let mini = head(&r[2]).unwrap();
        assert!(!mini.folded && mini.first, "the first one drawn");
        assert!(!r[3].group.folded);
        assert!(head(&r[4]).is_none());
        assert_eq!(r[5].group.over, Over::Nothing);
    }

    #[test]
    fn the_slots_count_headers_lines_folds_and_hidden_rows() {
        let row = |kept, folded, head, first| SlotIn {
            kept,
            folded,
            head,
            first,
        };
        // No groups: 50 px a row, 4 px for one the find box hides.
        let plain = slots(
            &[
                row(true, false, 0, false),
                row(false, false, 0, false),
                row(true, false, 0, false),
            ],
            100.0,
            1.0,
        );
        assert_eq!(
            plain.iter().map(|s| s.card).collect::<Vec<_>>(),
            [100.0, 150.0, 154.0]
        );
        let s = slots(
            &[
                row(true, false, 1, true),
                row(true, true, 1, false),
                row(true, true, 0, false),
                row(true, false, 1, false),
                row(true, false, 2, false),
            ],
            0.0,
            1.0,
        );
        assert_eq!((s[0].head, s[0].card, s[0].foot), (0.0, 32.0, 82.0));
        assert_eq!((s[1].head, s[1].card, s[1].foot), (91.0, 123.0, 123.0));
        assert_eq!((s[2].top, s[2].foot), (123.0, 123.0));
        assert_eq!((s[3].head, s[3].card), (132.0, 164.0));
        assert_eq!((s[4].top, s[4].card), (214.0, 223.0));
        assert_eq!(hair_at(1.0), 1.0);
        assert_eq!(hair_at(1.5), 1.0 / 1.5);
        assert_eq!(hair_at(2.0), 1.0);
    }

    #[test]
    fn a_header_drag_moves_the_whole_group_and_a_click_is_a_pick() {
        let tabs = mixed();
        let mut r = rows(&tabs);
        wear(&tabs, &mut r, &[], false);
        let s = slots(&r.iter().map(SlotIn::of).collect::<Vec<_>>(), 0.0, 1.0);
        let g = groups(&tabs);
        assert_eq!(
            g.iter()
                .map(|(k, r)| (k.as_str(), r.clone()))
                .collect::<Vec<_>>(),
            [("", 0..2), ("mini", 2..4), ("office", 4..5)]
        );
        let mut d = GroupDrag::default();
        assert!(d.press("mini", 150.0, &g, &s, (0.0, 600.0)));
        d.moved(152.0);
        assert!(!d.carrying());
        assert_eq!(d.release(), Release::Pick);

        assert!(d.press("mini", 150.0, &g, &s, (0.0, 600.0)));
        d.moved(-500.0);
        assert!(d.carrying());
        assert_eq!(d.offset(2), d.offset(3));
        assert_eq!(d.offset(2), -(s[2].top as f32), "it stops at the top");
        assert_eq!(d.offset(0), (s[3].foot - s[2].top) as f32);
        assert_eq!(d.offset(1), d.offset(0));
        assert_eq!((d.offset(4), d.offset(5)), (0.0, 0.0));
        assert_eq!(
            d.release(),
            Release::Drop {
                id: "mini".into(),
                slot: 0
            }
        );
        assert!(d.press("", 10.0, &g, &s, (0.0, 600.0)));
        d.moved(900.0);
        assert_eq!(
            d.release(),
            Release::Drop {
                id: String::new(),
                slot: 3
            }
        );
        assert!(!d.press("gone", 10.0, &g, &s, (0.0, 600.0)));
        assert_eq!(d.offset(0), 0.0);
    }
}
