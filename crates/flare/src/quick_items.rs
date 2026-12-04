//! The sidebar quick view's items as data (issue #354, rules 1403 to 1407 and 1412 to 1417): the item table, what each
//! item reads now, the card's sections and the popover's list, with their geometry. The card and the popover draw any
//! item the same way, so a later item needs no new drawing. Pure: the facts come in, the words, fractions and places
//! go out.
//!
//! Quick view v2: the items live in sections (Claude usage, Performance), each with its own style (Bars or Dials) and
//! order; the sections have an order too. An item never leaves its own section. An item this machine cannot read (no
//! NVIDIA GPU for its temperature, no battery) is left out of the popover and the card, never drawn as a dash.

use flare_settings::quick_view::{
    PERF, QuickSection, SectionStyle, USAGE, default_sections, section_of,
};

use crate::pc_stats::{Caps, PcReading};
use crate::usage_api::Failure;
use crate::usage_feed::Limit;

/// The ticks of a row: each one is 5 %.
pub const TICKS: i32 = 20;
/// From here a value is drawn in `Theme.warn` (rule 1406).
pub const WARN_AT: f32 = 0.80;
/// From here a value is drawn in `Theme.danger` (rule 1406).
pub const DANGER_AT: f32 = 0.95;
/// What the card and the popover show for no reading.
pub const NONE: &str = "\u{2013}";

/// How an item reads and draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 0 to 100 %: ticks or a dial, warn at 80, danger at 95.
    Percent,
    /// "2 of 5": ticks or a dial, never warn.
    Count,
    /// 0 to 100 °C on the dial, warn at 80 °C, danger at 95 °C.
    Temp,
    /// A strip of tiny bars, one per core (a full-width strip in Dials).
    Cores,
    /// Words only, in both styles (rates and uptime: no fake gauge).
    Text,
    /// A battery: a gauge whose tone warns when low, not when full.
    Battery,
}

/// One item of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemDef {
    pub id: &'static str,
    /// The section it lives in (`USAGE` or `PERF`); it never leaves it.
    pub section: &'static str,
    /// The popover's name.
    pub name: &'static str,
    /// The card's label (46 px wide).
    pub label: &'static str,
    pub kind: Kind,
}

const fn def_of(
    id: &'static str,
    section: &'static str,
    name: &'static str,
    label: &'static str,
    kind: Kind,
) -> ItemDef {
    ItemDef {
        id,
        section,
        name,
        label,
        kind,
    }
}

/// Every item, each section's in its default order. CPU temperature is not here: Windows cannot read it without a
/// driver, and macOS has only private interfaces for it (rule 1417).
pub const ITEMS: [ItemDef; 15] = [
    def_of(
        "claude.weekly",
        USAGE,
        "Weekly limit",
        "Weekly",
        Kind::Percent,
    ),
    def_of("claude.fable", USAGE, "Fable limit", "Fable", Kind::Percent),
    def_of(
        "claude.five_hour",
        USAGE,
        "5-hour limit",
        "5-hour",
        Kind::Percent,
    ),
    def_of(
        "claude.agents",
        USAGE,
        "Agents working",
        "Agents",
        Kind::Count,
    ),
    def_of("pc.cpu", PERF, "CPU", "CPU", Kind::Percent),
    def_of("pc.cores", PERF, "CPU cores", "Cores", Kind::Cores),
    def_of("pc.ram", PERF, "RAM", "RAM", Kind::Percent),
    def_of("pc.gpu", PERF, "GPU", "GPU", Kind::Percent),
    def_of("pc.vram", PERF, "VRAM", "VRAM", Kind::Percent),
    def_of("pc.gpu_temp", PERF, "GPU temp", "GPU \u{b0}C", Kind::Temp),
    def_of("pc.disk", PERF, "Disk", "Disk", Kind::Percent),
    def_of("pc.disk_io", PERF, "Disk activity", "Disk I/O", Kind::Text),
    def_of("pc.net", PERF, "Network", "Net", Kind::Text),
    def_of("pc.battery", PERF, "Battery", "Battery", Kind::Battery),
    def_of("pc.uptime", PERF, "Uptime", "Uptime", Kind::Text),
];

/// The item an id names, if this Flare knows it.
pub fn def(id: &str) -> Option<&'static ItemDef> {
    ITEMS.iter().find(|d| d.id == id)
}

/// Whether this machine can read the item (rule 1417): the Claude items always; a PC item as the probe found.
pub fn readable(id: &str, caps: &Caps) -> bool {
    def(id).is_some_and(|d| d.section != PERF || caps.has(d.id))
}

/// The heading of a known section, `None` for one this Flare does not know.
pub fn section_title(id: &str) -> Option<&'static str> {
    match id {
        USAGE => Some("CLAUDE USAGE"),
        PERF => Some("PERFORMANCE"),
        _ => None,
    }
}

/// The sections with every known item in its own section: an item missing from the list joins its section at the end
/// (unticked), an item stored in the other section moves home (its tick kept). Unknown ids and sections stay.
pub fn normalize(list: &[QuickSection]) -> Vec<QuickSection> {
    let mut out: Vec<QuickSection> = list.to_vec();
    // Known items stored in another section than their own, with their ticks.
    let mut strays: Vec<(String, bool)> = Vec::new();
    for s in &mut out {
        let home = s.id.clone();
        let away: Vec<String> = s
            .items
            .iter()
            .filter(|id| def(id).is_some_and(|d| d.section != home))
            .cloned()
            .collect();
        for id in away {
            strays.push((id.clone(), s.is_on(&id)));
            s.items.retain(|i| *i != id);
            s.on.retain(|i| *i != id);
        }
    }
    for (id, ticked) in strays {
        if let Some(s) = out.iter_mut().find(|s| s.id == section_of(&id)) {
            if !s.items.contains(&id) {
                s.items.push(id.clone());
            }
            if ticked && !s.on.contains(&id) {
                s.on.push(id);
            }
        }
    }
    for d in &ITEMS {
        if let Some(s) = out.iter_mut().find(|s| s.id == d.section)
            && !s.items.iter().any(|i| i == d.id)
        {
            s.items.push(d.id.to_string());
        }
    }
    out
}

/// The known, readable, ticked items of a section, in its order.
pub fn shown_in(s: &QuickSection, caps: &Caps) -> Vec<&'static ItemDef> {
    s.items
        .iter()
        .filter(|id| s.is_on(id) && readable(id, caps))
        .filter_map(|id| def(id))
        .collect()
}

/// Every item the card draws now, over all sections.
pub fn shown_ids(list: &[QuickSection], caps: &Caps) -> Vec<&'static str> {
    list.iter()
        .filter(|s| section_title(&s.id).is_some())
        .flat_map(|s| shown_in(s, caps).into_iter().map(|d| d.id))
        .collect()
}

/// The sections in force: when nothing the card can draw is ticked (all of it unknown here, or unreadable on this
/// machine), the usage section's default ticks join, so the card always has an item to click (rule 1404).
pub fn in_force(list: &[QuickSection], caps: &Caps) -> Vec<QuickSection> {
    let mut out = normalize(list);
    if shown_ids(&out, caps).is_empty() {
        let defaults = default_sections();
        if let Some(s) = out.iter_mut().find(|s| s.id == USAGE) {
            for id in &defaults[0].on {
                if !s.on.contains(id) {
                    s.on.push(id.clone());
                }
            }
        }
    }
    out
}

/// The sections with `id` ticked or unticked. `None` when refused: the last item the card draws cannot be unticked
/// (rule 1404), so the card can always be clicked again; nor can an id this machine does not list.
pub fn flip(list: &[QuickSection], caps: &Caps, id: &str) -> Option<Vec<QuickSection>> {
    if !readable(id, caps) {
        return None;
    }
    let shown = shown_ids(list, caps);
    let mut out = list.to_vec();
    let s = out.iter_mut().find(|s| s.items.iter().any(|i| i == id))?;
    if let Some(i) = s.on.iter().position(|o| o == id) {
        if shown.len() <= 1 && shown.contains(&def(id)?.id) {
            return None;
        }
        s.on.remove(i);
    } else {
        s.on.push(id.to_string());
    }
    Some(out)
}

/// A section's items with its listed ones (the popover's rows) in the order `listed`; every other id keeps its place.
pub fn reorder_items(
    list: &[QuickSection],
    sec: &str,
    listed: &[&str],
) -> Option<Vec<QuickSection>> {
    let mut out = list.to_vec();
    let s = out.iter_mut().find(|s| s.id == sec)?;
    let mut next = listed.iter();
    for slot in &mut s.items {
        if listed.contains(&slot.as_str()) {
            *slot = (*next.next()?).to_string();
        }
    }
    Some(out)
}

/// The sections with the listed ones (the popover's) in the order `listed`; unknown sections keep their places.
pub fn reorder_sections(list: &[QuickSection], listed: &[&str]) -> Option<Vec<QuickSection>> {
    let mut next = listed.iter();
    let mut out = Vec::with_capacity(list.len());
    for s in list {
        if listed.contains(&s.id.as_str()) {
            let id = next.next()?;
            out.push(list.iter().find(|q| q.id == *id)?.clone());
        } else {
            out.push(s.clone());
        }
    }
    Some(out)
}

/// The sections with `sec`'s style set.
pub fn restyle(list: &[QuickSection], sec: &str, style: SectionStyle) -> Vec<QuickSection> {
    let mut out = list.to_vec();
    if let Some(s) = out.iter_mut().find(|s| s.id == sec) {
        s.style = style;
    }
    out
}

/// Agents working and agent tabs, as the tab marks read them: a tab with a question or a failure never counts as
/// working (the sets overlap, see `agent_hub::tab_state`), and a hidden session (rule 1302) is not counted at all.
pub fn agents_count(
    agents: &std::collections::HashSet<String>,
    working: &std::collections::HashSet<String>,
    question: &std::collections::HashSet<String>,
    failed: &std::collections::HashSet<String>,
    hidden: &dyn Fn(&str) -> bool,
) -> (usize, usize) {
    let shown: Vec<&String> = agents.iter().filter(|id| !hidden(id)).collect();
    let busy = shown
        .iter()
        .filter(|id| working.contains(**id) && !question.contains(**id) && !failed.contains(**id))
        .count();
    (busy, shown.len())
}

/// What the items read now, gathered by the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub now_unix: i64,
    /// Live limits (`UsageState::five_hour(now)`): `None` before a reading and once its reset passed.
    pub five_hour: Option<Limit>,
    pub weekly: Option<Limit>,
    /// The Fable weekly limit, from the account only (rule 1419).
    pub fable: Option<Limit>,
    /// (working, agent tabs), hidden sessions left out.
    pub agents: (usize, usize),
    /// The PC's numbers (none while the sampler is off).
    pub pc: PcReading,
    /// When the newest limits reading came.
    pub limits_at: Option<i64>,
    /// The account read is off, so the Fable limit can never come (rule 1419).
    pub account_off: bool,
}

/// The tone of a value: 0 neutral, 1 warn, 2 danger.
pub fn tone(fraction: Option<f32>) -> i32 {
    match fraction {
        Some(f) if f >= DANGER_AT - 1e-4 => 2,
        Some(f) if f >= WARN_AT - 1e-4 => 1,
        _ => 0,
    }
}

/// The ticks lit for a fraction: whole 5 % steps (62 % lights 12).
pub fn ticks_on(fraction: Option<f32>) -> i32 {
    fraction.map_or(0, |f| {
        ((f.clamp(0.0, 1.0) * TICKS as f32 + 1e-3).floor() as i32).clamp(0, TICKS)
    })
}

/// One item as the card and the popover draw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: &'static str,
    pub name: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    /// The card's value: "62%", "2/5", "71°", the words of a text item, or the dash.
    pub value: String,
    /// The dial's value: "62", "2/5", "71", or the dash.
    pub dial: String,
    /// The popover's value: "62% · 14:40", "2 of 5", "21 / 64 GB", "↓ 4.2 · ↑ 0.3 MB/s".
    pub detail: String,
    /// 0 to 1, or `None` for no reading (empty ticks).
    pub fraction: Option<f32>,
    pub tone: i32,
    /// Each core's load, 0 to 1 (CPU cores only).
    pub cores: Vec<f32>,
}

fn pct_text(p: f32) -> String {
    format!("{}%", p.round() as i64)
}

/// Bytes as GB: one decimal under 10, whole above ("9.3", "21").
fn gb(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if g < 9.95 {
        format!("{g:.1}")
    } else {
        format!("{}", g.round() as u64)
    }
}

/// Two rates in one unit, the larger's: "4.2 · 0.3 MB/s" as (4.2, 0.3, "MB/s").
fn rates(a: f64, b: f64) -> (String, String, &'static str) {
    let top = a.max(b);
    let (div, unit) = if top >= 1e9 {
        (1e9, "GB/s")
    } else if top >= 1e6 {
        (1e6, "MB/s")
    } else if top >= 1e3 {
        (1e3, "KB/s")
    } else {
        (1.0, "B/s")
    };
    let n = |v: f64| {
        let v = v / div;
        if v < 9.95 && div > 1.0 {
            format!("{v:.1}")
        } else {
            format!("{}", v.round() as u64)
        }
    };
    (n(a), n(b), unit)
}

/// An uptime: "3 d 4 h", "5 h 12 m", "12 m".
pub fn uptime_text(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s / 3600 % 24, s / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} m")
    } else {
        format!("{m} m")
    }
}

/// An item read from the facts; `tz` turns a reset time into local fields (`[y, mo, d, h, mi, s, ms]`).
pub fn item(d: &'static ItemDef, f: &Facts, tz: &dyn Fn(i64) -> [i32; 7]) -> Item {
    let none = || (None, NONE.to_string(), NONE.to_string());
    let limit = |l: Option<Limit>| match l {
        Some(l) => {
            let v = pct_text(l.used);
            let detail = format!("{v} \u{b7} {}", reset_text(l.resets_at, f.now_unix, tz));
            (Some(l.used / 100.0), v, detail)
        }
        None => none(),
    };
    let share = |used: u64, total: u64| -> (Option<f32>, String, String) {
        if total == 0 {
            return none();
        }
        let frac = used as f32 / total as f32;
        (
            Some(frac),
            pct_text(frac * 100.0),
            format!("{} / {} GB", gb(used), gb(total)),
        )
    };
    let p = &f.pc;
    let mut cores = Vec::new();
    let (fraction, value, detail) = match d.id {
        "claude.five_hour" => limit(f.five_hour),
        "claude.weekly" => limit(f.weekly),
        "claude.fable" if f.fable.is_none() && f.account_off => (
            None,
            "off".to_string(),
            "off, turn on Settings > Agents > Read limits from your Claude account".to_string(),
        ),
        "claude.fable" => limit(f.fable),
        "claude.agents" => {
            let (w, n) = f.agents;
            let frac = if n > 0 { w as f32 / n as f32 } else { 0.0 };
            (Some(frac), format!("{w}/{n}"), format!("{w} of {n}"))
        }
        "pc.ram" => p.ram.map_or_else(none, |(u, t)| share(u, t)),
        "pc.vram" => p.vram.map_or_else(none, |(u, t)| share(u, t)),
        "pc.disk" => p.disk.map_or_else(none, |(u, t)| share(u, t)),
        "pc.cpu" | "pc.gpu" => match if d.id == "pc.cpu" { p.cpu } else { p.gpu } {
            Some(c) => (Some(c), pct_text(c * 100.0), pct_text(c * 100.0)),
            None => none(),
        },
        "pc.gpu_temp" => match p.gpu_temp {
            Some(t) => (
                Some(t / 100.0),
                format!("{}\u{b0}", t.round() as i64),
                format!("{} \u{b0}C", t.round() as i64),
            ),
            None => none(),
        },
        "pc.cores" => match &p.cores {
            Some(c) if !c.is_empty() => {
                cores = c.iter().map(|x| x.clamp(0.0, 1.0)).collect();
                (None, String::new(), format!("{} cores", c.len()))
            }
            _ => none(),
        },
        "pc.disk_io" => match p.disk_io {
            Some((r, w)) => {
                let (r, w, unit) = rates(r, w);
                let t = format!("R {r} \u{b7} W {w} {unit}");
                (None, t.clone(), t)
            }
            None => none(),
        },
        "pc.net" => match p.net {
            Some((down, up)) => {
                let (dn, upn, unit) = rates(down, up);
                let t = format!("\u{2193} {dn} \u{b7} \u{2191} {upn} {unit}");
                (None, t.clone(), t)
            }
            None => none(),
        },
        "pc.battery" => match p.battery {
            Some((pct, charging)) => {
                let v = pct_text(pct);
                let detail = if charging {
                    format!("{v}, charging")
                } else {
                    v.clone()
                };
                (Some(pct / 100.0), v, detail)
            }
            None => none(),
        },
        "pc.uptime" => match p.uptime {
            Some(s) => {
                let t = uptime_text(s);
                (None, t.clone(), t)
            }
            None => none(),
        },
        _ => none(),
    };
    let fraction = fraction.map(|x| x.clamp(0.0, 1.0));
    let tone = match d.kind {
        // The count of agents is not a limit: it never turns warn (5 of 5 working is good news).
        Kind::Count | Kind::Text | Kind::Cores => 0,
        // A battery warns when low and not charging: 20 % and under, danger at 10 %.
        Kind::Battery => match (fraction, p.battery) {
            (Some(x), Some((_, false))) if x <= 0.10 + 1e-4 => 2,
            (Some(x), Some((_, false))) if x <= 0.20 + 1e-4 => 1,
            _ => 0,
        },
        Kind::Percent | Kind::Temp => tone(fraction),
    };
    let dial = match d.kind {
        Kind::Temp => value.trim_end_matches('\u{b0}').to_string(),
        _ => value.trim_end_matches('%').to_string(),
    };
    Item {
        id: d.id,
        name: d.name,
        label: d.label,
        kind: d.kind,
        dial,
        value,
        detail,
        fraction,
        tone,
        cores,
    }
}

// ---- the card ----

/// The card's padding.
pub const CARD_PAD: f32 = 10.0;
/// A Bars row, and the space between two.
pub const BAR_H: f32 = 20.0;
pub const BAR_GAP: f32 = 8.0;
/// A row of dials, and the space between two rows.
pub const DIAL_H: f32 = 46.0;
pub const DIAL_GAP: f32 = 8.0;
/// Dials to a row.
pub const DIALS_PER_ROW: i32 = 3;
/// A full-width strip of cores in Dials (the strip and its label under it).
pub const STRIP_H: f32 = 34.0;
/// Between two sections: 9 px, a 1 px rule, 9 px.
pub const SECTION_GAP: f32 = 9.0;

/// One thing the card draws.
#[derive(Clone, Debug, PartialEq)]
pub struct CardRow {
    pub item: Item,
    /// Its section's style.
    pub style: SectionStyle,
    /// Its dial cell, 0 to 2; -1 for the full width (a Bars row, a strip, a text item in Dials).
    pub col: i32,
    /// Its top in the card and its height.
    pub y: f32,
    pub h: f32,
    /// A 1 px rule is drawn `SECTION_GAP + 1` above it: the first row of a section after another.
    pub rule: bool,
}

/// The card's rows, section by section in the list's order, each in its own style; and the card's height. A section
/// with nothing to draw takes no room.
pub fn card_layout(
    list: &[QuickSection],
    caps: &Caps,
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> (Vec<CardRow>, f32) {
    let mut rows: Vec<CardRow> = Vec::new();
    let mut y = CARD_PAD;
    let mut first = true;
    for s in list.iter().filter(|s| section_title(&s.id).is_some()) {
        let defs = shown_in(s, caps);
        if defs.is_empty() {
            continue;
        }
        if !first {
            y += SECTION_GAP + 1.0 + SECTION_GAP;
        }
        let mut rule = !first;
        first = false;
        match s.style {
            SectionStyle::Bars => {
                for (k, d) in defs.iter().enumerate() {
                    if k > 0 {
                        y += BAR_GAP;
                    }
                    rows.push(CardRow {
                        item: item(d, f, tz),
                        style: s.style,
                        col: -1,
                        y,
                        h: BAR_H,
                        rule,
                    });
                    rule = false;
                    y += BAR_H;
                }
            }
            SectionStyle::Dials => {
                // Cells fill three to a row first, in the list's order; the strips and text items, which take a
                // row of their own, come after them, so a wide item never leaves a dial alone on its row.
                let is_wide = |d: &ItemDef| matches!(d.kind, Kind::Cores | Kind::Text);
                let defs: Vec<&'static ItemDef> = defs
                    .iter()
                    .filter(|d| !is_wide(d))
                    .chain(defs.iter().filter(|d| is_wide(d)))
                    .copied()
                    .collect();
                let mut col = 0;
                let mut row_open = false;
                for d in defs {
                    let wide = matches!(d.kind, Kind::Cores | Kind::Text);
                    if wide || col == DIALS_PER_ROW {
                        if row_open {
                            y += DIAL_H + DIAL_GAP;
                        }
                        row_open = false;
                        col = 0;
                    }
                    if wide {
                        let h = if d.kind == Kind::Cores {
                            STRIP_H
                        } else {
                            BAR_H
                        };
                        rows.push(CardRow {
                            item: item(d, f, tz),
                            style: s.style,
                            col: -1,
                            y,
                            h,
                            rule,
                        });
                        y += h + DIAL_GAP;
                    } else {
                        rows.push(CardRow {
                            item: item(d, f, tz),
                            style: s.style,
                            col,
                            y,
                            h: DIAL_H,
                            rule,
                        });
                        col += 1;
                        row_open = true;
                    }
                    rule = false;
                }
                if row_open {
                    y += DIAL_H;
                } else {
                    y -= DIAL_GAP;
                }
            }
        }
    }
    if rows.is_empty() {
        return (rows, 0.0);
    }
    (rows, y + CARD_PAD)
}

// ---- the popover ----

/// A section's heading row (its grip, name and Bars | Dials), an item row, the room under a section's last item, and
/// the space between two sections.
pub const HEAD_H: f32 = 32.0;
pub const PICK_H: f32 = 30.0;
pub const SECTION_FOOT: f32 = 2.0;
pub const SECTION_SPACE: f32 = 6.0;

/// One row of the popover's list: a section's heading or an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// The section's index in the popover's list of sections.
    pub sec: usize,
    pub sec_id: String,
    /// The item, or `None` for the section's heading.
    pub item: Option<Item>,
    /// The heading's name ("CLAUDE USAGE") or the item's.
    pub name: String,
    pub style: SectionStyle,
    pub ticked: bool,
    /// The last item the card draws: its box is faint and a press does nothing.
    pub locked: bool,
    /// Its top in the list and its height.
    pub y: f32,
    pub h: f32,
}

impl Pick {
    pub fn id(&self) -> &str {
        self.item.as_ref().map_or(self.sec_id.as_str(), |i| i.id)
    }
}

/// The popover's list: each known section (in the list's order) as its heading and then its readable items in its
/// order, ticked or not; and the list's height.
pub fn picks(
    list: &[QuickSection],
    caps: &Caps,
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> (Vec<Pick>, f32) {
    let shown = shown_ids(list, caps);
    let alone = shown.len() == 1;
    let mut out = Vec::new();
    let mut y = 0.0;
    for (k, s) in list
        .iter()
        .filter(|s| section_title(&s.id).is_some())
        .enumerate()
    {
        if k > 0 {
            y += SECTION_SPACE;
        }
        out.push(Pick {
            sec: k,
            sec_id: s.id.clone(),
            item: None,
            name: section_title(&s.id).unwrap_or_default().to_string(),
            style: s.style,
            ticked: false,
            locked: false,
            y,
            h: HEAD_H,
        });
        y += HEAD_H;
        for d in s
            .items
            .iter()
            .filter(|id| readable(id, caps))
            .filter_map(|id| def(id))
        {
            let on = s.is_on(d.id);
            out.push(Pick {
                sec: k,
                sec_id: s.id.clone(),
                item: Some(item(d, f, tz)),
                name: d.name.to_string(),
                style: s.style,
                ticked: on,
                locked: on && alone,
                y,
                h: PICK_H,
            });
            y += PICK_H;
        }
        y += SECTION_FOOT;
    }
    (out, y)
}

/// The reset time as the popover reads it: "14:40" today, "Thu 09:00" on another day (local time).
pub fn reset_text(resets_at: i64, now_unix: i64, tz: &dyn Fn(i64) -> [i32; 7]) -> String {
    let at = tz(resets_at.saturating_mul(1000));
    let now = tz(now_unix.saturating_mul(1000));
    let hm = format!("{:02}:{:02}", at[3], at[4]);
    if at[..3] == now[..3] {
        hm
    } else {
        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        format!("{} {hm}", DAYS[weekday(at[0], at[1], at[2])])
    }
}

/// Monday 0 to Sunday 6 of a calendar date (days from 1970-01-01, a Thursday).
fn weekday(y: i32, m: i32, d: i32) -> usize {
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = i64::from(era) * 146_097 + i64::from(doe) - 719_468;
    (days + 3).rem_euclid(7) as usize
}

/// What the account source (rules 1408 to 1411) has to say in the popover's foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccountNote {
    /// "Read limits from your Claude account" is off.
    Off,
    /// On, and no try has ended since.
    Asking,
    /// On, and the last try gave a reading.
    Fine,
    /// On, and the last try failed; the next try is at the Unix time.
    Failed(Failure, i64),
}

/// The popover's foot (rule 1416): nothing in the normal state. It shows only when something is wrong or missing, and
/// only while a limit is ticked on the card: why the account gave no reading, or, with no limits reading at all, what
/// waits for one and the links that get one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Foot {
    /// "Limits need the status line feed.", "Asking your Claude account." or "No limits yet."; "" for none.
    pub missing: String,
    /// Why the account's last try failed; "" for none.
    pub problem: String,
    /// "How to set it up".
    pub link: bool,
    /// "Read from your account".
    pub account_link: bool,
}

/// The foot for the newest limits reading's time, the account source's state, whether a limit is ticked and whether
/// the Fable limit is ticked with no value. Only the account gives the Fable limit (rule 1419), so with the account
/// off a ticked Fable row says so and offers the account link, even when the status line gives the other limits.
pub fn foot(
    limits_at: Option<i64>,
    account: AccountNote,
    limits_ticked: bool,
    fable_waiting: bool,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Foot {
    if !limits_ticked {
        return Foot::default();
    }
    if limits_at.is_some() && fable_waiting && account == AccountNote::Off {
        return Foot {
            missing: "The Fable limit needs your Claude account.".to_string(),
            problem: String::new(),
            link: false,
            account_link: true,
        };
    }
    let missing = if limits_at.is_none() {
        match account {
            AccountNote::Off => "Limits need the status line feed.",
            AccountNote::Asking => "Asking your Claude account.",
            AccountNote::Fine | AccountNote::Failed(..) => "No limits yet.",
        }
    } else {
        ""
    };
    Foot {
        missing: missing.to_string(),
        problem: account_problem(account, tz),
        link: limits_at.is_none(),
        account_link: limits_at.is_none() && account == AccountNote::Off,
    }
}

/// Why the account gave no reading on its last try; "" when it is off or fine. The time of the next try is local
/// `HH:MM` through `tz` (as the reset times).
pub fn account_problem(account: AccountNote, tz: &dyn Fn(i64) -> [i32; 7]) -> String {
    let AccountNote::Failed(f, retry_unix) = account else {
        return String::new();
    };
    let at = tz(retry_unix.saturating_mul(1000));
    let hm = format!("{:02}:{:02}", at[3], at[4]);
    match f {
        Failure::NoLogin => "Not signed in to Claude Code.".to_string(),
        Failure::Expired => "Login expired, renews when Claude Code runs.".to_string(),
        Failure::Refused => format!("Anthropic refused the login, trying again at {hm}."),
        Failure::Busy => format!("Anthropic is busy, trying again at {hm}."),
        Failure::Network => format!("No connection, trying again at {hm}."),
        Failure::Unexpected => format!("Unexpected answer, trying again at {hm}."),
    }
}

/// The card's accessible name: "Quick view: weekly 84 %, CPU 12 %. Opens the choices."
pub fn accessible(items: &[Item]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|i| {
            let mut label = i.label.to_string();
            // "Weekly" reads "weekly"; "RAM", "CPU" and the model name "Fable" stay as they are.
            if label != "Fable" && label.chars().nth(1).is_some_and(char::is_lowercase) {
                label = label[..1].to_lowercase() + &label[1..];
            }
            let value = if i.value == NONE || i.detail == NONE {
                "no reading".to_string()
            } else if let Some(p) = i.value.strip_suffix('%') {
                format!("{p} %")
            } else {
                i.detail.clone()
            };
            format!("{label} {value}")
        })
        .collect();
    format!("Quick view: {}. Opens the choices.", parts.join(", "))
}

/// The dial's arc in the 54 by 30 box (centre 27, 27, radius 20): from the left end over the top, `fraction` of the
/// way. Empty for none or zero.
pub fn arc_path(fraction: Option<f32>) -> String {
    let Some(f) = fraction.filter(|f| *f > 0.001) else {
        return String::new();
    };
    let a = std::f32::consts::PI * (1.0 - f.min(1.0));
    let (x, y) = (27.0 + 20.0 * a.cos(), 27.0 - 20.0 * a.sin());
    format!("M 7 27 A 20 20 0 0 1 {x:.2} {y:.2}")
}

/// Local calendar fields of a Unix time in milliseconds: Windows' zone, the C library's on macOS.
pub fn local_fields(ms: i64) -> [i32; 7] {
    #[cfg(target_os = "macos")]
    if let Some(f) = mac_local(ms.div_euclid(1000)) {
        return f;
    }
    use flare_diag::reader::Tz;
    flare_diag::reader::WinLocal.local(ms)
}

#[cfg(target_os = "macos")]
fn mac_local(secs: i64) -> Option<[i32; 7]> {
    let secs = secs as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills; both pointers are to live locals.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return None;
        }
        Some([
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec,
            0,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pc_stats::PcReading;
    use crate::usage_api::Failure;

    const NOW: i64 = 1_796_000_000;

    /// Every PC item readable (a machine with an NVIDIA GPU and a battery).
    fn all_caps() -> Caps {
        Caps {
            basic: true,
            gpu: true,
            vram: true,
            gpu_temp: true,
            disk_io: true,
            net: true,
            battery: true,
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// UTC fields, so the tests do not depend on the machine's zone.
    fn utc(ms: i64) -> [i32; 7] {
        let days = ms.div_euclid(86_400_000);
        let rem = ms.rem_euclid(86_400_000) / 1000;
        // Civil from days (Howard Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        [
            y as i32,
            m as i32,
            d as i32,
            (rem / 3600) as i32,
            (rem / 60 % 60) as i32,
            (rem % 60) as i32,
            0,
        ]
    }

    fn facts() -> Facts {
        Facts {
            now_unix: NOW,
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: NOW + 7800,
            }),
            weekly: Some(Limit {
                used: 84.0,
                resets_at: NOW + 3 * 86_400,
            }),
            fable: Some(Limit {
                used: 16.0,
                resets_at: NOW + 3 * 86_400,
            }),
            agents: (2, 5),
            pc: PcReading {
                ram: Some((21 << 30, 64 << 30)),
                cpu: Some(0.23),
                cores: Some(vec![0.12, 0.9, 0.08]),
                gpu: Some(0.47),
                vram: Some(((93 << 30) / 10, 16 << 30)),
                gpu_temp: Some(71.0),
                disk: Some((812 << 30, 1000 << 30)),
                disk_io: Some((1_200_000.0, 300_000.0)),
                net: Some((4_200_000.0, 300_000.0)),
                battery: Some((76.0, true)),
                uptime: Some(3 * 86_400 + 4 * 3600 + 120),
            },
            limits_at: Some(NOW - 180),
            account_off: false,
        }
    }

    fn val(id: &str) -> Item {
        item(def(id).unwrap(), &facts(), &utc)
    }

    #[test]
    fn the_defaults_draw_usage_bars_then_performance_dials() {
        let list = in_force(&default_sections(), &all_caps());
        let (rows, h) = card_layout(&list, &all_caps(), &facts(), &utc);
        let got: Vec<(&str, i32, f32, bool)> = rows
            .iter()
            .map(|r| (r.item.id, r.col, r.y, r.rule))
            .collect();
        // Bars: Weekly and Fable, 20 px rows 8 apart; then 9, the rule, 9; then CPU, RAM, GPU on one dial row.
        assert_eq!(
            got,
            vec![
                ("claude.weekly", -1, 10.0, false),
                ("claude.fable", -1, 38.0, false),
                ("pc.cpu", 0, 77.0, true),
                ("pc.ram", 1, 77.0, false),
                ("pc.gpu", 2, 77.0, false),
            ]
        );
        assert_eq!(h, 77.0 + DIAL_H + CARD_PAD);
        assert_eq!(
            accessible(&rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>()),
            "Quick view: weekly 84 %, Fable 16 %, CPU 23 %, RAM 33 %, GPU 47 %. Opens the choices."
        );
    }

    /// Rule 1414: each section draws in its own style, in the list's order; a section with nothing ticked takes no
    /// room; dials wrap three to a row, and a strip or words take a row of their own, after the dials.
    #[test]
    fn sections_draw_in_their_order_and_style_and_dials_wrap() {
        let mut list = in_force(&default_sections(), &all_caps());
        list.reverse();
        list[0].on = ids(&[
            "pc.cpu", "pc.cores", "pc.ram", "pc.gpu", "pc.vram", "pc.net",
        ]);
        list[1].style = SectionStyle::Dials;
        list[1].on = ids(&["claude.weekly", "claude.five_hour"]);
        let (rows, h) = card_layout(&list, &all_caps(), &facts(), &utc);
        let got: Vec<(&str, i32, f32)> = rows.iter().map(|r| (r.item.id, r.col, r.y)).collect();
        assert_eq!(
            got,
            vec![
                // The dials fill their rows first; the strip and the words follow them.
                ("pc.cpu", 0, 10.0),
                ("pc.ram", 1, 10.0),
                ("pc.gpu", 2, 10.0),
                ("pc.vram", 0, 64.0),
                ("pc.cores", -1, 118.0),
                ("pc.net", -1, 160.0),
                ("claude.weekly", 0, 199.0),
                ("claude.five_hour", 1, 199.0),
            ]
        );
        assert_eq!(h, 199.0 + DIAL_H + CARD_PAD);
        // Nothing ticked in Performance: only usage, no rule.
        list[0].on.clear();
        let (rows, _) = card_layout(&list, &all_caps(), &facts(), &utc);
        assert!(
            rows.iter()
                .all(|r| !r.rule && r.item.id.starts_with("claude."))
        );
    }

    #[test]
    fn warn_from_80_and_danger_from_95() {
        assert_eq!(tone(Some(0.79)), 0);
        assert_eq!(tone(Some(0.80)), 1);
        assert_eq!(tone(Some(0.949)), 1);
        assert_eq!(tone(Some(0.95)), 2);
        assert_eq!(tone(None), 0);
        assert_eq!(ticks_on(Some(1.0)), 20);
        assert_eq!(ticks_on(Some(0.85)), 17);
        assert_eq!(ticks_on(Some(0.049)), 0);
        assert_eq!(ticks_on(None), 0);
    }

    #[test]
    fn a_fable_limit_with_the_account_off_reads_off_and_names_the_switch() {
        let mut f = facts();
        f.fable = None;
        f.account_off = true;
        let i = item(def("claude.fable").unwrap(), &f, &utc);
        assert_eq!((i.value.as_str(), i.fraction), ("off", None));
        assert!(i.detail.contains("Read limits from your Claude account"));
        f.account_off = false;
        assert_eq!(item(def("claude.fable").unwrap(), &f, &utc).value, NONE, "account on, no reading yet: the dash");
        let mut f = facts();
        f.account_off = true;
        assert_eq!(item(def("claude.fable").unwrap(), &f, &utc).value, "16%", "a reading wins");
    }

    #[test]
    fn no_reading_is_a_dash_with_empty_ticks() {
        let f = Facts {
            now_unix: NOW,
            ..Facts::default()
        };
        for d in ITEMS.iter().filter(|d| d.id != "claude.agents") {
            let i = item(d, &f, &utc);
            assert_eq!((i.detail.as_str(), i.fraction), (NONE, None), "{}", d.id);
        }
    }

    /// Rule 1417: the readable values, in the units the popover and the card read.
    #[test]
    fn every_item_reads_its_value_and_units() {
        // NOW is 2026-11-30 00:53:20 UTC, a Monday.
        assert_eq!(utc(NOW * 1000)[..5], [2026, 11, 30, 0, 53]);
        let d = |id: &str| val(id).detail;
        assert_eq!(d("claude.five_hour"), "62% \u{b7} 03:03");
        assert_eq!(d("claude.weekly"), "84% \u{b7} Thu 00:53");
        assert_eq!(d("claude.agents"), "2 of 5");
        assert_eq!(d("pc.ram"), "21 / 64 GB");
        assert_eq!(d("pc.vram"), "9.3 / 16 GB");
        assert_eq!(d("pc.disk"), "812 / 1000 GB");
        assert_eq!(d("pc.cpu"), "23%");
        assert_eq!(d("pc.cores"), "3 cores");
        assert_eq!(d("pc.gpu_temp"), "71 \u{b0}C");
        assert_eq!(d("pc.net"), "\u{2193} 4.2 \u{b7} \u{2191} 0.3 MB/s");
        assert_eq!(d("pc.disk_io"), "R 1.2 \u{b7} W 0.3 MB/s");
        assert_eq!(d("pc.battery"), "76%, charging");
        assert_eq!(d("pc.uptime"), "3 d 4 h");
        assert_eq!(val("pc.gpu_temp").value, "71\u{b0}");
        assert_eq!(val("pc.gpu_temp").dial, "71");
        assert_eq!(val("claude.agents").value, "2/5");
        assert_eq!(val("claude.agents").tone, 0, "agents never warn");
        assert_eq!(val("pc.disk").tone, 1, "81 % is warn");
        assert_eq!(val("pc.cores").cores, vec![0.12, 0.9, 0.08]);
        assert_eq!(val("pc.battery").tone, 0, "charging, 76 %");
        assert_eq!(uptime_text(5 * 3600 + 12 * 60), "5 h 12 m");
        assert_eq!(uptime_text(12 * 60 + 5), "12 m");
        let mut f = facts();
        f.pc.battery = Some((9.0, false));
        assert_eq!(
            item(def("pc.battery").unwrap(), &f, &utc).tone,
            2,
            "low and draining"
        );
        f.pc.gpu_temp = Some(96.0);
        assert_eq!(
            item(def("pc.gpu_temp").unwrap(), &f, &utc).tone,
            2,
            "95 C and over"
        );
    }

    /// Rule 1417: an item this machine cannot read is left out of the popover and the card, not drawn as a dash.
    #[test]
    fn unreadable_items_are_left_out() {
        let caps = Caps::basic();
        let list = in_force(&default_sections(), &caps);
        let (p, _) = picks(&list, &caps, &facts(), &utc);
        let listed: Vec<&str> = p
            .iter()
            .filter(|p| p.item.is_some())
            .map(Pick::id)
            .collect();
        assert!(!listed.contains(&"pc.gpu"));
        assert!(!listed.contains(&"pc.battery"));
        assert!(listed.contains(&"pc.cpu"));
        let (rows, _) = card_layout(&list, &caps, &facts(), &utc);
        assert!(
            rows.iter().all(|r| r.item.id != "pc.gpu"),
            "GPU is ticked but unreadable"
        );
        // Nothing drawable ticked (only GPU, unreadable here): the usage defaults join so the card can be clicked.
        let mut only_gpu = default_sections();
        only_gpu[0].on.clear();
        only_gpu[1].on = ids(&["pc.gpu"]);
        let forced = in_force(&only_gpu, &caps);
        assert_eq!(
            shown_ids(&forced, &caps),
            vec!["claude.weekly", "claude.fable"]
        );
        assert_eq!(flip(&forced, &caps, "pc.gpu"), None, "not listed here");
    }

    /// Rule 1404: the last item the card draws cannot be unticked, across both sections; a tick keeps every row where
    /// it is.
    #[test]
    fn the_last_drawn_item_is_locked_and_a_tick_keeps_the_rows() {
        let caps = all_caps();
        let mut list = in_force(&default_sections(), &caps);
        let rows = |l: &[QuickSection]| -> Vec<String> {
            picks(l, &caps, &facts(), &utc)
                .0
                .iter()
                .map(|p| p.id().to_string())
                .collect()
        };
        let before = rows(&list);
        for id in ["claude.weekly", "claude.fable", "pc.cpu", "pc.ram"] {
            list = flip(&list, &caps, id).unwrap();
        }
        assert_eq!(rows(&list), before, "no row moved");
        assert_eq!(shown_ids(&list, &caps), vec!["pc.gpu"]);
        assert_eq!(flip(&list, &caps, "pc.gpu"), None, "the last one stays");
        let (p, _) = picks(&list, &caps, &facts(), &utc);
        assert!(p.iter().find(|p| p.id() == "pc.gpu").unwrap().locked);
        let back = flip(&list, &caps, "claude.five_hour").unwrap();
        assert!(back[0].is_on("claude.five_hour"));
        assert_eq!(rows(&back), before);
    }

    /// The popover: each section's heading then its readable items, the geometry the drag freezes.
    #[test]
    fn the_popover_lists_each_section_under_its_heading() {
        let caps = all_caps();
        let list = in_force(&default_sections(), &caps);
        let (p, h) = picks(&list, &caps, &facts(), &utc);
        let heads: Vec<(&str, f32)> = p
            .iter()
            .filter(|p| p.item.is_none())
            .map(|p| (p.name.as_str(), p.y))
            .collect();
        let usage_h = HEAD_H + 4.0 * PICK_H + SECTION_FOOT;
        assert_eq!(
            heads,
            vec![
                ("CLAUDE USAGE", 0.0),
                ("PERFORMANCE", usage_h + SECTION_SPACE)
            ]
        );
        let first: Vec<(&str, bool)> = p
            .iter()
            .skip(1)
            .take(4)
            .map(|p| (p.id(), p.ticked))
            .collect();
        assert_eq!(
            first,
            vec![
                ("claude.weekly", true),
                ("claude.fable", true),
                ("claude.five_hour", false),
                ("claude.agents", false),
            ]
        );
        let perf_items = p.iter().filter(|p| p.sec == 1 && p.item.is_some()).count();
        assert_eq!(perf_items, 11);
        assert_eq!(
            h,
            usage_h + SECTION_SPACE + HEAD_H + 11.0 * PICK_H + SECTION_FOOT
        );
    }

    /// Rule 1413: a reorder touches only its own section, unknown ids keep their places, and a stray item goes home.
    #[test]
    fn reorders_stay_inside_their_section() {
        let mut list = default_sections();
        list[0].items = ids(&["claude.agents", "plugin.ci", "claude.weekly", "pc.cpu"]);
        list[0].on = ids(&["pc.cpu", "claude.weekly"]);
        let n = normalize(&list);
        assert_eq!(
            n[0].items,
            vec![
                "claude.agents",
                "plugin.ci",
                "claude.weekly",
                "claude.fable",
                "claude.five_hour"
            ],
            "CPU went home; the missing usage items joined"
        );
        assert!(n[1].is_on("pc.cpu"), "its tick went with it");
        let r = reorder_items(
            &n,
            USAGE,
            &[
                "claude.weekly",
                "claude.fable",
                "claude.five_hour",
                "claude.agents",
            ],
        )
        .unwrap();
        assert_eq!(
            r[0].items,
            vec![
                "claude.weekly",
                "plugin.ci",
                "claude.fable",
                "claude.five_hour",
                "claude.agents"
            ]
        );
        assert_eq!(r[1], n[1], "the other section is untouched");
        let mut with_unknown = n.clone();
        with_unknown.insert(
            1,
            QuickSection {
                id: "plugins".into(),
                style: SectionStyle::Bars,
                items: vec![],
                on: vec![],
            },
        );
        let s = reorder_sections(&with_unknown, &[PERF, USAGE]).unwrap();
        let order: Vec<&str> = s.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(order, vec![PERF, "plugins", USAGE]);
        assert_eq!(
            restyle(&n, PERF, SectionStyle::Bars)[1].style,
            SectionStyle::Bars
        );
    }

    #[test]
    fn the_weekday_is_right_across_years() {
        assert_eq!(weekday(1970, 1, 1), 3, "a Thursday");
        assert_eq!(weekday(2026, 12, 3), 3, "a Thursday");
        assert_eq!(weekday(2024, 2, 29), 3, "a Thursday");
        assert_eq!(weekday(2000, 1, 1), 5, "a Saturday");
    }

    #[test]
    fn agents_working_leaves_out_questions_failures_and_hidden_sessions() {
        use std::collections::HashSet;
        let set = |l: &[&str]| -> HashSet<String> { l.iter().map(|s| s.to_string()).collect() };
        let agents = set(&["a", "b", "c", "d", "h"]);
        let working = set(&["a", "b", "c", "h", "x"]);
        let question = set(&["b"]);
        let failed = set(&["c"]);
        let hidden = |id: &str| id == "h";
        assert_eq!(
            agents_count(&agents, &working, &question, &failed, &hidden),
            (1, 4),
            "a works; b asks, c failed, h is hidden, x is no agent tab"
        );
    }

    /// Rule 1416: no foot in the normal state; only a problem, or no limits reading at all (with a limit ticked).
    #[test]
    fn the_foot_shows_only_when_something_is_wrong_or_missing() {
        let fine = foot(Some(NOW - 60), AccountNote::Fine, true, false, &utc);
        assert_eq!(
            fine,
            Foot::default(),
            "a reading and a fine source: nothing"
        );
        assert_eq!(
            foot(Some(NOW - 60), AccountNote::Off, true, false, &utc),
            Foot::default()
        );
        let fable = foot(Some(NOW - 60), AccountNote::Off, true, true, &utc);
        assert_eq!(fable.missing, "The Fable limit needs your Claude account.");
        assert!(
            fable.account_link && !fable.link,
            "the status line gives the others, so only the account link (rule 1419)"
        );
        assert_eq!(
            foot(Some(NOW - 60), AccountNote::Fine, true, true, &utc),
            Foot::default(),
            "the account is on: an account with no Fable limit shows none"
        );
        let none = foot(None, AccountNote::Off, true, false, &utc);
        assert_eq!(none.missing, "Limits need the status line feed.");
        assert!(none.link && none.account_link);
        let asking = foot(None, AccountNote::Asking, true, false, &utc);
        assert_eq!(asking.missing, "Asking your Claude account.");
        assert!(asking.link && !asking.account_link);
        let busy = AccountNote::Failed(Failure::Busy, NOW + 600);
        let b = foot(Some(NOW - 60), busy, true, false, &utc);
        assert_eq!(b.missing, "");
        assert_eq!(b.problem, "Anthropic is busy, trying again at 01:03.");
        assert!(!b.link && !b.account_link);
        assert_eq!(foot(None, busy, true, false, &utc).missing, "No limits yet.");
        assert_eq!(
            foot(None, busy, false, false, &utc),
            Foot::default(),
            "no limit ticked"
        );
        assert_eq!(
            account_problem(AccountNote::Failed(Failure::NoLogin, NOW), &utc),
            "Not signed in to Claude Code."
        );
        assert_eq!(
            account_problem(AccountNote::Failed(Failure::Network, NOW + 120), &utc),
            "No connection, trying again at 00:55."
        );
        for quiet in [AccountNote::Off, AccountNote::Asking, AccountNote::Fine] {
            assert_eq!(account_problem(quiet, &utc), "");
        }
    }

    #[test]
    fn the_arc_ends_where_the_fraction_says() {
        assert_eq!(arc_path(None), "");
        assert_eq!(arc_path(Some(0.0)), "");
        assert_eq!(arc_path(Some(0.5)), "M 7 27 A 20 20 0 0 1 27.00 7.00");
        assert_eq!(arc_path(Some(1.0)), "M 7 27 A 20 20 0 0 1 47.00 27.00");
    }

    #[test]
    fn local_fields_round_trip_a_day() {
        // Whatever the zone, two times a day apart are a day apart in the calendar fields.
        let a = local_fields(NOW * 1000);
        let b = local_fields((NOW + 86_400) * 1000);
        assert_eq!((a[3], a[4]), (b[3], b[4]));
        assert_ne!(a[..3], b[..3]);
    }
}
