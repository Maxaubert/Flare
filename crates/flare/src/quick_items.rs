//! The sidebar quick view's items as data (issue #354, rules 1403 to 1407 and 1412 to 1417): the item table, what each
//! item reads now, the card's sections and the popover's list, with their geometry. The card and the popover draw any
//! item the same way, so a later item needs no new drawing. Pure: the facts come in, the words, fractions and places
//! go out.
//!
//! Quick view v2: the items live in sections (Claude usage, Performance), each with its own style (Bars or Dials) and
//! order; the sections have an order too. An item never leaves its own section. An item this machine cannot read (no
//! NVIDIA GPU for its temperature, no hardware monitor for the CPU's, no battery) is left out of the popover and the
//! card, never drawn as a dash.

use flare_settings::quick_view::{
    PERF, QuickSection, SectionStyle, USAGE, default_sections, section_of,
};

use crate::pc_stats::{Caps, PcReading};
use crate::usage_api::Failure;
use crate::usage_feed::{AgentKind, AiUsage, NamedLimit, Window};

/// The ticks of a row: each one is 5 %.
pub const TICKS: i32 = 20;
/// From here a value is drawn in `Theme.warn` (rule 1406).
pub const WARN_AT: f32 = 0.80;
/// From here a value is drawn in `Theme.danger` (rule 1406).
pub const DANGER_AT: f32 = 0.95;
/// A reading older than this (seconds) is no longer fresh: nothing is said of its pace.
pub const FRESH_FOR_S: i64 = 300;
/// The part of a window that must have passed before anything is said of its pace.
const PACE_FROM: f64 = 0.05;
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
    /// A group's heading on the card (a Codex model group's name): 14 px of dim words, no value.
    Heading,
    /// The AI strip's place on the card (provider tabs): drawn by the card itself, never as a row.
    Strip,
    /// The account in use's row (rule 1534): its avatar, email and plan, drawn by the card from the accounts (the item
    /// itself carries no email), and a press opens the account menu.
    Account,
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

/// Every item, each section's in its default order. CPU temperature comes from a hardware monitor the user runs
/// (LibreHardwareMonitor or HWiNFO), else the board's ACPI zone; Windows has no driver-free reader of its own, and macOS
/// only private interfaces, so on most machines without a monitor it is left out (rules 1417 and 1460).
///
/// The usage items are shared by every AI (provider tabs, rule 1462): one list, one order, one set of ticks; each AI
/// fills them from its own numbers.
pub const ITEMS: [ItemDef; 18] = [
    def_of("ai.weekly", USAGE, "Weekly limit", "Weekly", Kind::Percent),
    def_of("ai.models", USAGE, "Model limits", "Models", Kind::Percent),
    def_of(
        "ai.five_hour",
        USAGE,
        "5-hour limit",
        "5-hour",
        Kind::Percent,
    ),
    def_of("ai.account", USAGE, "Account", "Account", Kind::Account),
    def_of("ai.credits", USAGE, "Credits", "Credits", Kind::Text),
    def_of("ai.agents", USAGE, "Agents working", "Agents", Kind::Count),
    def_of("pc.cpu", PERF, "CPU", "CPU", Kind::Percent),
    def_of("pc.cores", PERF, "CPU cores", "Cores", Kind::Cores),
    def_of("pc.ram", PERF, "RAM", "RAM", Kind::Percent),
    def_of("pc.gpu", PERF, "GPU", "GPU", Kind::Percent),
    def_of("pc.vram", PERF, "VRAM", "VRAM", Kind::Percent),
    def_of("pc.gpu_temp", PERF, "GPU temp", "GPU \u{b0}C", Kind::Temp),
    def_of("pc.cpu_temp", PERF, "CPU temp", "CPU \u{b0}C", Kind::Temp),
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

/// Whether this machine can read the item (rule 1417): the shared usage items always (each AI fills them, rule 1462);
/// a PC item as the probe found.
pub fn readable(id: &str, caps: &Caps) -> bool {
    def(id).is_some_and(|d| match d.section {
        PERF => caps.has(d.id),
        _ => true,
    })
}

/// The heading of a known section, `None` for one this Flare does not know.
pub fn section_title(id: &str) -> Option<&'static str> {
    match id {
        USAGE => Some("USAGE"),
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
/// working (the sets overlap, see `agent_hub::tab_state`), and a hidden session (rule 1302) is not counted at all. Only
/// tabs whose agent is the selected AI count (`mine`, rule 1463).
pub fn agents_count(
    agents: &std::collections::HashSet<String>,
    working: &std::collections::HashSet<String>,
    question: &std::collections::HashSet<String>,
    failed: &std::collections::HashSet<String>,
    hidden: &dyn Fn(&str) -> bool,
    mine: &dyn Fn(&str) -> bool,
) -> (usize, usize) {
    let shown: Vec<&String> = agents.iter().filter(|id| !hidden(id) && mine(id)).collect();
    let busy = shown
        .iter()
        .filter(|id| working.contains(**id) && !question.contains(**id) && !failed.contains(**id))
        .count();
    (busy, shown.len())
}

/// What the items read now, gathered by the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub now_unix: i64,
    /// The AI the usage section shows (provider tabs).
    pub ai: AgentKind,
    /// That AI's numbers as of `now_unix` (`UsageState::ai`): a limit whose reset passed reads as no reading.
    pub usage: AiUsage,
    /// The strip of AIs shows at the top of the usage section (more than one AI is shown, rule 1469).
    pub strip: bool,
    /// Usage items this AI never reports: drawn "n/a" (rule 1462). None today (agy's credits come from `/credits`).
    pub na: Vec<&'static str>,
    /// (working, agent tabs) of this AI, hidden sessions left out.
    pub agents: (usize, usize),
    /// The PC's numbers (none while the sampler is off).
    pub pc: PcReading,
    /// When the newest limits reading came.
    pub limits_at: Option<i64>,
    /// The selected AI has an account to show (rule 1534): the Account item draws its row.
    pub account: bool,
}

impl Default for Facts {
    fn default() -> Self {
        Facts {
            now_unix: 0,
            ai: AgentKind::Claude,
            usage: AiUsage::default(),
            strip: false,
            na: Vec::new(),
            agents: (0, 0),
            pc: PcReading::default(),
            limits_at: None,
            account: false,
        }
    }
}

/// What the card shows for an item an AI never reports.
pub const NA: &str = "n/a";
/// A heading row and the room under it.
pub const HEADING_H: f32 = 14.0;
pub const HEADING_GAP: f32 = 6.0;
/// The account row (rule 1534): 30 px, in Bars and in Dials (a full row), at its place in the list.
pub const ACCOUNT_ROW_H: f32 = 30.0;

/// The strip: 22 px, and 8 px under it.
pub const STRIP_ROW_H: f32 = 22.0;
pub const STRIP_GAP: f32 = 8.0;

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
    /// The card's label: the item's, or a limit's own ("Fable", a group's "5-hour"), or a heading's words.
    pub label: String,
    pub kind: Kind,
    /// This AI never reports the item: dim "n/a", no ticks, tone 0 (rule 1462).
    pub na: bool,
    /// The card's value: "62%", "2/5", "71°", the words of a text item, or the dash.
    pub value: String,
    /// The dial's value: "62", "2/5", "71", or the dash.
    pub dial: String,
    /// The popover's value: "62% · 14:40 · in 2 h 10 m · will last", "2 of 5", "21 / 64 GB", "↓ 4.2 · ↑ 0.3 MB/s".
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
    if f.na.contains(&d.id) {
        return Item {
            id: d.id,
            name: d.name,
            label: d.label.to_string(),
            kind: d.kind,
            na: true,
            value: NA.into(),
            dial: NA.into(),
            detail: NA.into(),
            fraction: None,
            tone: 0,
            cores: Vec::new(),
        };
    }
    let none = || (None, NONE.to_string(), NONE.to_string());
    let limit = |l: Option<&NamedLimit>| match l {
        Some(l) => limit_parts(l, f.now_unix, tz),
        None => none(),
    };
    let text = |t: Option<&String>| match t {
        Some(t) => (None, t.clone(), t.clone()),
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
    let temp = |t: Option<f32>| match t {
        Some(t) => (
            Some(t / 100.0),
            format!("{}\u{b0}", t.round() as i64),
            format!("{} \u{b0}C", t.round() as i64),
        ),
        None => none(),
    };
    let p = &f.pc;
    let mut cores = Vec::new();
    let (fraction, value, detail) = match d.id {
        "ai.five_hour" => limit(f.usage.main(Window::FiveHour)),
        "ai.weekly" => limit(f.usage.main(Window::Weekly)),
        // The popover's one row for the list: its first limit (the card draws each).
        "ai.models" => limit(
            crate::usage_feed::ordered(f.usage.models())
                .first()
                .copied(),
        ),
        "ai.credits" => text(f.usage.credits.as_ref()),
        "ai.agents" => {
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
        "pc.gpu_temp" => temp(p.gpu_temp),
        "pc.cpu_temp" => temp(p.cpu_temp),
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
        Kind::Count | Kind::Text | Kind::Cores | Kind::Heading | Kind::Strip | Kind::Account => 0,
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
        label: d.label.to_string(),
        kind: d.kind,
        na: false,
        dial,
        value,
        detail,
        fraction,
        tone,
        cores,
    }
}

/// Whether a limit lasts until it resets, at the pace so far: the used share against the share of the window that had
/// passed when it was read. Words only, never a colour. `None` when that cannot be known (no reset time, no window
/// length, no time of the reading), early in the window, on an old reading, and at 100 %, where it has run out already.
pub fn pace(l: &NamedLimit, now_unix: i64) -> Option<&'static str> {
    let used = l.used.filter(|u| u.round() < 100.0)?;
    let span = l.span.filter(|s| *s > 0)?;
    let read_at = l.read_at?;
    if !(0..=FRESH_FOR_S).contains(&now_unix.saturating_sub(read_at)) {
        return None;
    }
    let elapsed = span.saturating_sub(l.resets_at?.saturating_sub(read_at));
    if !(0..=span).contains(&elapsed) {
        return None;
    }
    let passed = elapsed as f64 / span as f64;
    if passed < PACE_FROM {
        return None;
    }
    Some(if f64::from(used) / 100.0 > passed {
        "runs out early"
    } else {
        "will last"
    })
}

/// One limit's fraction, card value and popover detail: "62%" and "62% · 14:40 · in 2 h 10 m · runs out early" (rule
/// 1815, [`pace`]); agy's reads "70% left" first in the popover; an amount with no fraction reads "12 left"; no reading
/// reads the dash.
pub fn limit_parts(
    l: &NamedLimit,
    now_unix: i64,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> (Option<f32>, String, String) {
    let reset = l
        .resets_at
        .map(|t| {
            format!(
                " \u{b7} {} \u{b7} in {}",
                reset_text(t, now_unix, tz),
                left_text(t, now_unix)
            )
        })
        .unwrap_or_default();
    match (l.used, l.left) {
        (Some(u), _) => {
            let v = pct_text(u);
            let shown = if l.as_left {
                format!("{}% left", (100.0 - u).round() as i64)
            } else {
                v.clone()
            };
            let pace = pace(l, now_unix)
                .map(|p| format!(" \u{b7} {p}"))
                .unwrap_or_default();
            (Some(u / 100.0), v, format!("{shown}{reset}{pace}"))
        }
        (None, Some(n)) => {
            let t = format!("{} left", n.trunc() as i64);
            (None, t.clone(), format!("{t}{reset}"))
        }
        (None, None) => (None, NONE.to_string(), NONE.to_string()),
    }
}

/// One card row of a limit, under the shared item `d` ("ai.models").
fn limit_item(
    d: &'static ItemDef,
    l: &NamedLimit,
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Item {
    let (fraction, value, detail) = limit_parts(l, f.now_unix, tz);
    let kind = if l.used.is_none() && l.left.is_some() {
        Kind::Text
    } else {
        Kind::Percent
    };
    let fraction = fraction.map(|x| x.clamp(0.0, 1.0));
    Item {
        id: d.id,
        name: d.name,
        label: l.name.clone(),
        kind,
        na: false,
        dial: value.trim_end_matches('%').to_string(),
        value,
        detail,
        fraction,
        tone: if kind == Kind::Percent {
            tone(fraction)
        } else {
            0
        },
        cores: Vec::new(),
    }
}

fn heading(words: &str) -> Item {
    Item {
        id: "ai.heading",
        name: "",
        label: words.to_string(),
        kind: Kind::Heading,
        na: false,
        value: String::new(),
        dial: String::new(),
        detail: String::new(),
        fraction: None,
        tone: 0,
        cores: Vec::new(),
    }
}

/// One thing the usage section draws, in order, and whether a hairline goes above it.
struct Entry {
    item: Item,
    rule: bool,
}

/// The usage section's rows for the selected AI, in one order for every AI (rule 1462, Max 2026-12-11: "one order
/// everywhere"): the main limits first, 5-hour then Weekly, whatever the ticks' order; then the Model limits, a named
/// group under its own heading, each group 5-hour, then Weekly, then any other window; then the words (Account, Credits,
/// Agents) in the ticks' order. The Account row comes only when the AI has an account to show (rule 1534). A hairline comes before the words when a heading came before them, so no row reads as
/// under a model heading that is not its own. agy goes the same way as every AI (rule 1530): it reports only its
/// Gemini group, so it draws no headings and no Model limits, and its card is never taller for being agy.
fn usage_entries(
    s: &QuickSection,
    caps: &Caps,
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Vec<Entry> {
    let ticked = shown_in(s, caps);
    let on = |id: &str| ticked.iter().any(|d| d.id == id);
    let mut out: Vec<Entry> = Vec::new();
    let push = |out: &mut Vec<Entry>, item: Item| out.push(Entry { item, rule: false });
    let models_def = def("ai.models").unwrap_or(&ITEMS[1]);
    for d in ["ai.five_hour", "ai.weekly"]
        .iter()
        .filter_map(|id| ticked.iter().find(|d| d.id == *id))
    {
        push(&mut out, item(d, f, tz));
    }
    if on("ai.models") {
        let mut group: Option<&Option<String>> = None;
        for l in crate::usage_feed::ordered(f.usage.models()) {
            if !l.group_name.is_empty() && group != Some(&l.group) {
                push(&mut out, heading(&l.group_name));
            }
            group = Some(&l.group);
            push(&mut out, limit_item(models_def, l, f, tz));
        }
    }
    let had = out.iter().any(|e| e.item.kind == Kind::Heading);
    for (k, d) in ticked
        .iter()
        .filter(|d| {
            !matches!(d.id, "ai.weekly" | "ai.five_hour" | "ai.models")
                && (d.id != "ai.account" || f.account)
        })
        .enumerate()
    {
        out.push(Entry {
            item: item(d, f, tz),
            rule: had && k == 0,
        });
    }
    out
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
/// with nothing to draw takes no room. The usage section draws the selected AI (provider tabs): the strip of AIs at
/// its top when more than one shows (a [`Kind::Strip`] row the glue takes out), group headings, and a hairline before
/// the words when a heading came before them.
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
        let mut entries: Vec<Entry> = if s.id == USAGE {
            usage_entries(s, caps, f, tz)
        } else {
            shown_in(s, caps)
                .into_iter()
                .map(|d| Entry {
                    item: item(d, f, tz),
                    rule: false,
                })
                .collect()
        };
        if entries.is_empty() {
            continue;
        }
        if !first {
            y += SECTION_GAP + 1.0 + SECTION_GAP;
        }
        let mut section_rule = !first;
        first = false;
        if s.id == USAGE && f.strip {
            rows.push(CardRow {
                item: Item {
                    kind: Kind::Strip,
                    ..heading("")
                },
                style: s.style,
                col: -1,
                y,
                h: STRIP_ROW_H,
                rule: section_rule,
            });
            section_rule = false;
            y += STRIP_ROW_H + STRIP_GAP;
        }
        // Segments: a heading or a hairline starts a new one; dials wrap inside a segment.
        let mut segs: Vec<(Option<Item>, bool, Vec<Item>)> = Vec::new();
        for e in entries.drain(..) {
            if e.item.kind == Kind::Heading {
                segs.push((Some(e.item), e.rule, Vec::new()));
            } else if e.rule || segs.is_empty() {
                segs.push((None, e.rule, vec![e.item]));
            } else if let Some(last) = segs.last_mut() {
                last.2.push(e.item);
            }
        }
        for (k, (head, rule, items)) in segs.into_iter().enumerate() {
            if k > 0 {
                y += if rule {
                    SECTION_GAP + 1.0 + SECTION_GAP
                } else {
                    BAR_GAP
                };
            }
            let mut first_rule = section_rule || rule;
            section_rule = false;
            if let Some(h) = head {
                rows.push(CardRow {
                    item: h,
                    style: s.style,
                    col: -1,
                    y,
                    h: HEADING_H,
                    rule: first_rule,
                });
                first_rule = false;
                y += HEADING_H;
                if items.is_empty() {
                    continue;
                }
                y += HEADING_GAP;
            }
            y = lay_items(&mut rows, items, s.style, y, first_rule);
        }
    }
    if rows.iter().all(|r| r.item.kind == Kind::Strip) {
        // Only Model limits ticked and none to draw (an empty list): one dim "–" row, so the card can always be
        // clicked (rule 1404).
        if let Some(s) = list.iter().find(|s| s.id == USAGE)
            && s.is_on("ai.models")
            && let Some(d) = def("ai.models")
        {
            let mut i = item(d, f, tz);
            i.value = NONE.into();
            i.dial = NONE.into();
            i.fraction = None;
            i.tone = 0;
            i.label = d.label.to_string();
            let y = rows.last().map_or(CARD_PAD, |r| r.y + r.h + STRIP_GAP);
            rows.push(CardRow {
                item: i,
                style: s.style,
                col: -1,
                y,
                h: BAR_H,
                rule: false,
            });
            return (rows, y + BAR_H + CARD_PAD);
        }
        return (Vec::new(), 0.0);
    }
    (rows, y + CARD_PAD)
}

/// Lays `items` out from `y` in `style`; the first row carries `rule`. Returns the bottom.
fn lay_items(
    rows: &mut Vec<CardRow>,
    items: Vec<Item>,
    style: SectionStyle,
    mut y: f32,
    mut rule: bool,
) -> f32 {
    match style {
        SectionStyle::Bars => {
            for (k, it) in items.into_iter().enumerate() {
                if k > 0 {
                    y += BAR_GAP;
                }
                let h = if it.kind == Kind::Account {
                    ACCOUNT_ROW_H
                } else {
                    BAR_H
                };
                rows.push(CardRow {
                    item: it,
                    style,
                    col: -1,
                    y,
                    h,
                    rule,
                });
                rule = false;
                y += h;
            }
            y
        }
        SectionStyle::Dials => {
            // Cells fill three to a row first, in the list's order; the strips and text items, which take a row of
            // their own, come after them, so a wide item never leaves a dial alone on its row. The account row is
            // wide too.
            let is_wide =
                |i: &Item| matches!(i.kind, Kind::Cores | Kind::Text | Kind::Account) || i.na;
            let (narrow, wide): (Vec<Item>, Vec<Item>) =
                items.into_iter().partition(|i| !is_wide(i));
            let mut col = 0;
            let mut row_open = false;
            for it in narrow.into_iter().chain(wide) {
                let w = is_wide(&it);
                if w || col == DIALS_PER_ROW {
                    if row_open {
                        y += DIAL_H + DIAL_GAP;
                    }
                    row_open = false;
                    col = 0;
                }
                if w {
                    let h = match it.kind {
                        Kind::Cores => STRIP_H,
                        Kind::Account => ACCOUNT_ROW_H,
                        _ => BAR_H,
                    };
                    rows.push(CardRow {
                        item: it,
                        style,
                        col: -1,
                        y,
                        h,
                        rule,
                    });
                    y += h + DIAL_GAP;
                } else {
                    rows.push(CardRow {
                        item: it,
                        style,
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
            y
        }
    }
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

/// The reset time as every list reads it: "14:40" today, "Thu 09:00" on one of the next six days, "8 Jan 03:25" after
/// that, where the day's name would be today's again or say the wrong week (rule 2220; local time).
pub fn reset_text(resets_at: i64, now_unix: i64, tz: &dyn Fn(i64) -> [i32; 7]) -> String {
    let at = tz(resets_at.saturating_mul(1000));
    let now = tz(now_unix.saturating_mul(1000));
    let hm = format!("{:02}:{:02}", at[3], at[4]);
    if at[..3] == now[..3] {
        hm
    } else {
        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let [y, m, d, ..] = at;
        if day_number(y, m, d) - day_number(now[0], now[1], now[2]) < 7 {
            format!("{} {hm}", DAYS[weekday(y, m, d)])
        } else {
            format!("{d} {} {hm}", MONTHS[(m - 1).clamp(0, 11) as usize])
        }
    }
}

/// The time left until a reset, rounded up to a whole minute so it never reads "0 m": "2 h 10 m", "3 d 0 h".
fn left_text(resets_at: i64, now_unix: i64) -> String {
    let left = resets_at.saturating_sub(now_unix).max(1) as u64;
    uptime_text(left.div_ceil(60) * 60)
}

/// Monday 0 to Sunday 6 of a calendar date (1970-01-01 is a Thursday).
fn weekday(y: i32, m: i32, d: i32) -> usize {
    (day_number(y, m, d) + 3).rem_euclid(7) as usize
}

/// The days from 1970-01-01 to a calendar date.
fn day_number(y: i32, m: i32, d: i32) -> i64 {
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    i64::from(era) * 146_097 + i64::from(doe) - 719_468
}

/// What the account source (rules 1408 to 1411) has to say in the popover's foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccountNote {
    /// No try has ended since Flare started.
    Asking,
    /// The last try gave a reading.
    Fine,
    /// The last try failed; the next try is at the Unix time.
    Failed(Failure, i64),
}

/// The popover's foot (rule 1416): nothing in the normal state. It shows only when something is wrong or missing, and
/// only while a limit is ticked on the card: why the account gave no reading, or, with no limits reading at all, what
/// waits for one and the links that get one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Foot {
    /// "Asking your Claude account." or "No limits yet."; "" for none.
    pub missing: String,
    /// Why the account's last try failed; "" for none.
    pub problem: String,
    /// "How to set it up".
    pub link: bool,
}

/// The foot for the newest limits reading's time, the account source's state and whether a limit is ticked. The
/// account is always read (rule 1408, 2026-12-04: no switch).
pub fn foot(
    limits_at: Option<i64>,
    account: AccountNote,
    limits_ticked: bool,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Foot {
    if !limits_ticked {
        return Foot::default();
    }
    let missing = if limits_at.is_none() {
        match account {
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
    }
}

/// Why the account gave no reading on its last try; "" while asking or fine. The time of the next try is local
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

/// The foot's problem line for Codex or agy (rule 1416, provider tabs): what the selected AI's source lacks. `note`
/// is how its last try went (`None`: fine or not tried).
pub fn other_problem(ai: AgentKind, note: Option<Failure>) -> String {
    match (ai, note) {
        (AgentKind::Codex, Some(Failure::NoLogin | Failure::Expired | Failure::Refused)) => {
            "Open Codex to refresh its login.".into()
        }
        (AgentKind::Codex, Some(Failure::Busy)) => "ChatGPT is busy, trying again later.".into(),
        (AgentKind::Codex, Some(Failure::Network)) => "No connection, trying again later.".into(),
        (AgentKind::Codex, Some(Failure::Unexpected)) => {
            "Unexpected answer, trying again later.".into()
        }
        (AgentKind::Agy, Some(Failure::NoLogin)) => "agy was not found.".into(),
        (AgentKind::Agy, Some(_)) => "agy gave no limits, trying again later.".into(),
        _ => String::new(),
    }
}

/// The card's accessible name: "Quick view: weekly 84 %, CPU 12 %. Opens the choices."; with the strip, the AI first:
/// "Quick view, Codex: 5-hour 18 %, ...".
pub fn accessible(items: &[Item], ai: Option<&str>) -> String {
    let parts: Vec<String> = items
        .iter()
        .filter(|i| !matches!(i.kind, Kind::Heading | Kind::Strip | Kind::Account))
        .map(|i| {
            // A temperature reads its name ("CPU temp 58 °C"), not its label ("CPU °C 58 °C").
            let mut label = if i.kind == Kind::Temp {
                i.name.to_string()
            } else {
                i.label.to_string()
            };
            // "Weekly" reads "weekly"; "RAM", "CPU" and a model's name ("Fable") stay as they are.
            if ITEMS.iter().any(|d| d.label == label)
                && label.chars().nth(1).is_some_and(char::is_lowercase)
            {
                label = label[..1].to_lowercase() + &label[1..];
            }
            let value = if i.na {
                "not reported".to_string()
            } else if i.value == NONE || i.detail == NONE {
                "no reading".to_string()
            } else if let Some(p) = i.value.strip_suffix('%') {
                format!("{p} %")
            } else if matches!(i.id, "ai.five_hour" | "ai.weekly" | "ai.models") {
                // An amount-only limit's words ("12 left"), without the popover's countdown (rule 1815).
                i.value.clone()
            } else {
                i.detail.clone()
            };
            format!("{label} {value}")
        })
        .collect();
    match ai {
        Some(ai) => format!("Quick view, {ai}: {}. Opens the choices.", parts.join(", ")),
        None => format!("Quick view: {}. Opens the choices.", parts.join(", ")),
    }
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
            cpu_temp: true,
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
            ai: AgentKind::Claude,
            usage: AiUsage {
                limits: vec![
                    NamedLimit::pct(None, Window::FiveHour, "5-hour", 62.0, Some(NOW + 7800)),
                    NamedLimit::pct(None, Window::Weekly, "Weekly", 84.0, Some(NOW + 3 * 86_400)),
                    NamedLimit::pct(
                        Some("fable"),
                        Window::Weekly,
                        "Fable",
                        16.0,
                        Some(NOW + 3 * 86_400),
                    ),
                ],
                plan: Some("Max 20x".into()),
                credits: Some("Off".into()),
                at: Some(NOW - 180),
            },
            strip: false,
            na: Vec::new(),
            agents: (2, 5),
            pc: PcReading {
                ram: Some((21 << 30, 64 << 30)),
                cpu: Some(0.23),
                cores: Some(vec![0.12, 0.9, 0.08]),
                gpu: Some(0.47),
                vram: Some(((93 << 30) / 10, 16 << 30)),
                gpu_temp: Some(71.0),
                cpu_temp: Some(58.0),
                disk: Some((812 << 30, 1000 << 30)),
                disk_io: Some((1_200_000.0, 300_000.0)),
                net: Some((4_200_000.0, 300_000.0)),
                battery: Some((76.0, true)),
                uptime: Some(3 * 86_400 + 4 * 3600 + 120),
            },
            limits_at: Some(NOW - 180),
            account: false,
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
        // Bars: Weekly and Fable, 20 px rows 8 apart; then 9, the rule, 9; then CPU, RAM, GPU on one dial row. CPU
        // temp is readable here but not ticked by default (rule 1460).
        assert_eq!(
            got,
            vec![
                ("ai.weekly", -1, 10.0, false),
                ("ai.models", -1, 38.0, false),
                ("pc.cpu", 0, 77.0, true),
                ("pc.ram", 1, 77.0, false),
                ("pc.gpu", 2, 77.0, false),
            ]
        );
        assert_eq!(h, 77.0 + DIAL_H + CARD_PAD);
        assert_eq!(
            accessible(
                &rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>(),
                None
            ),
            "Quick view: weekly 84 %, Fable 16 %, CPU 23 %, RAM 33 %, GPU 47 %. Opens the choices."
        );
        // It is still offered in the popover, unticked.
        let (p, _) = picks(&list, &all_caps(), &facts(), &utc);
        let temp = p.iter().find(|p| p.id() == "pc.cpu_temp").unwrap();
        assert!(temp.item.is_some() && !list[1].is_on("pc.cpu_temp"));
    }

    /// Rule 1419: each of Claude's models draws its own row under the one tick, with no heading; the popover's one row
    /// reads Fable's.
    #[test]
    fn two_claude_models_draw_two_rows_and_no_heading() {
        use crate::usage_feed::{Limit, ModelLimit, Report, UsageState};
        let l = |used: f32| Limit {
            used,
            resets_at: NOW + 3 * 86_400,
        };
        let m = |name: &str, used: f32| ModelLimit {
            name: name.into(),
            limit: Some(l(used)),
        };
        let mut s = UsageState::default();
        s.account(
            Report {
                five_hour: Some(l(62.0)),
                weekly: Some(l(84.0)),
                models: Some(vec![m("Opus", 30.0), m("Fable", 16.0)]),
            },
            NOW,
        );
        let f = Facts {
            usage: s.ai(AgentKind::Claude, NOW),
            ..facts()
        };
        let mut list = in_force(&default_sections(), &all_caps());
        list[0].on = ids(&["ai.weekly", "ai.models", "ai.five_hour"]);
        list[1].on.clear();
        let (rows, h) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(&str, &str, f32)> = rows
            .iter()
            .map(|r| (r.item.label.as_str(), r.item.value.as_str(), r.y))
            .collect();
        assert_eq!(
            got,
            vec![
                ("5-hour", "62%", 10.0),
                ("Weekly", "84%", 38.0),
                ("Fable", "16%", 66.0),
                ("Opus", "30%", 94.0),
            ]
        );
        assert_eq!(h, 94.0 + BAR_H + CARD_PAD);
        let models = item(def("ai.models").unwrap(), &f, &utc);
        assert!(models.detail.starts_with("16%"), "{}", models.detail);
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
        list[1].on = ids(&["ai.weekly", "ai.five_hour"]);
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
                // One order everywhere (rule 1462): 5-hour, then Weekly, whatever the ticks' order.
                ("ai.five_hour", 0, 199.0),
                ("ai.weekly", 1, 199.0),
            ]
        );
        assert_eq!(h, 199.0 + DIAL_H + CARD_PAD);
        // Nothing ticked in Performance: only usage, no rule.
        list[0].on.clear();
        let (rows, _) = card_layout(&list, &all_caps(), &facts(), &utc);
        assert!(rows.iter().all(|r| !r.rule && r.item.id.starts_with("ai.")));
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
    fn no_reading_is_a_dash_with_empty_ticks() {
        let f = Facts {
            now_unix: NOW,
            ..Facts::default()
        };
        for d in ITEMS.iter().filter(|d| d.id != "ai.agents") {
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
        assert_eq!(d("ai.five_hour"), "62% \u{b7} 03:03 \u{b7} in 2 h 10 m");
        assert_eq!(d("ai.weekly"), "84% \u{b7} Thu 00:53 \u{b7} in 3 d 0 h");
        assert_eq!(d("ai.agents"), "2 of 5");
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
        assert_eq!(d("pc.cpu_temp"), "58 \u{b0}C");
        assert_eq!(val("pc.cpu_temp").value, "58\u{b0}");
        assert_eq!(val("pc.cpu_temp").dial, "58");
        assert_eq!(val("pc.cpu_temp").label, "CPU \u{b0}C");
        assert_eq!(val("pc.cpu_temp").fraction, Some(0.58));
        assert_eq!(val("ai.agents").value, "2/5");
        assert_eq!(val("ai.agents").tone, 0, "agents never warn");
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
        f.pc.cpu_temp = Some(83.4);
        let t = item(def("pc.cpu_temp").unwrap(), &f, &utc);
        assert_eq!((t.value.as_str(), t.tone), ("83\u{b0}", 1), "80 C and over");
        // No reading yet (the first tick): the dash, like every item.
        f.pc.cpu_temp = None;
        assert_eq!(item(def("pc.cpu_temp").unwrap(), &f, &utc).value, NONE);
    }

    /// Rule 1815: the popover counts down to a limit's reset in whole minutes, rounded up; no reset time gives no
    /// countdown, a passed one the dash, and the card's value and accessible name never carry it.
    #[test]
    fn a_limits_popover_value_counts_down_to_its_reset() {
        assert_eq!(left_text(NOW + 30, NOW), "1 m");
        assert_eq!(left_text(NOW + 60, NOW), "1 m");
        assert_eq!(left_text(NOW + 61, NOW), "2 m");
        assert_eq!(left_text(NOW + 59 * 60 + 30, NOW), "1 h 0 m");
        assert_eq!(left_text(NOW + 86_400 - 1, NOW), "1 d 0 h");

        let five = def("ai.five_hour").unwrap();
        let mut f = facts();
        f.now_unix += 60;
        let i = item(five, &f, &utc);
        assert_eq!(i.detail, "62% \u{b7} 03:03 \u{b7} in 2 h 9 m");
        assert_eq!(i.value, "62%", "the card's value stays short");
        f.usage.limits[0].as_left = true;
        assert_eq!(
            item(five, &f, &utc).detail,
            "38% left \u{b7} 03:03 \u{b7} in 2 h 9 m"
        );
        // An amount with no fraction: the card's name says the amount only.
        f.usage.limits[0].used = None;
        f.usage.limits[0].left = Some(12.0);
        let i = item(five, &f, &utc);
        assert_eq!(i.detail, "12 left \u{b7} 03:03 \u{b7} in 2 h 9 m");
        assert_eq!(
            accessible(&[i], None),
            "Quick view: 5-hour 12 left. Opens the choices."
        );
        f.usage = f.usage.live(NOW + 7800);
        assert_eq!(item(five, &f, &utc).detail, NONE);
        f = facts();
        f.usage.limits[0].resets_at = None;
        assert_eq!(item(five, &f, &utc).detail, "62%");
    }

    /// A limit read now, `passed` seconds into a window of `span`.
    fn paced(window: Window, used: f32, passed: i64) -> NamedLimit {
        let span = crate::usage_feed::window_span(window).unwrap();
        NamedLimit {
            read_at: Some(NOW),
            ..NamedLimit::pct(None, window, "x", used, Some(NOW + span - passed))
        }
    }

    /// The used share against the share of the window that had passed at the reading; the popover's detail ends with it.
    #[test]
    fn pace_compares_the_used_share_with_the_time_passed() {
        const EARLY: Option<&str> = Some("runs out early");
        const LASTS: Option<&str> = Some("will last");
        for (window, used, passed, want) in [
            (Window::FiveHour, 62.0, 9_000, EARLY),
            (Window::FiveHour, 40.0, 9_000, LASTS),
            (Window::FiveHour, 50.0, 9_000, LASTS),
            (Window::FiveHour, 0.0, 9_000, LASTS),
            // From 5 percent of the window on.
            (Window::FiveHour, 6.0, 900, EARLY),
            (Window::Weekly, 62.0, 302_400, EARLY),
            (Window::Weekly, 40.0, 302_400, LASTS),
            (Window::Weekly, 99.0, 604_000, LASTS),
        ] {
            let l = paced(window, used, passed);
            assert_eq!(pace(&l, NOW), want, "{window:?} {used} {passed}");
        }
        // It is worked out as of the reading, so it does not change while the reading is fresh.
        let l = paced(Window::FiveHour, 50.0, 9_000);
        assert_eq!(pace(&l, NOW + FRESH_FOR_S), LASTS);

        let mut l = paced(Window::FiveHour, 62.0, 18_000 - 7_800);
        let detail = |l: &NamedLimit| limit_parts(l, NOW, &utc).2;
        assert!(
            detail(&l).ends_with(" \u{b7} in 2 h 10 m \u{b7} runs out early"),
            "{}",
            detail(&l)
        );
        // agy says what is left; its pace is still of what is used.
        l.as_left = true;
        assert!(detail(&l).starts_with("38% left \u{b7} "), "{}", detail(&l));
        assert!(
            detail(&l).ends_with(" \u{b7} runs out early"),
            "{}",
            detail(&l)
        );
    }

    /// No word when Flare cannot tell: nothing is guessed.
    #[test]
    fn pace_is_silent_when_it_cannot_know() {
        let good = paced(Window::FiveHour, 62.0, 9_000);
        assert!(pace(&good, NOW).is_some());
        let with = |f: &dyn Fn(&mut NamedLimit)| {
            let mut l = good.clone();
            f(&mut l);
            pace(&l, NOW)
        };
        assert_eq!(with(&|l| l.used = None), None, "no reading");
        assert_eq!(with(&|l| l.resets_at = None), None, "no reset time");
        assert_eq!(with(&|l| l.span = None), None, "no window length");
        assert_eq!(with(&|l| l.span = Some(0)), None, "an empty window");
        assert_eq!(with(&|l| l.read_at = None), None, "no time of the reading");
        assert_eq!(with(&|l| l.used = Some(99.6)), None, "reads 100%");
        assert_eq!(
            with(&|l| l.resets_at = Some(NOW + 18_001)),
            None,
            "its reset is further away than the window is long"
        );
        assert_eq!(with(&|l| l.resets_at = Some(i64::MAX)), None);
        assert_eq!(with(&|l| l.resets_at = Some(i64::MIN)), None);
        let other = NamedLimit {
            read_at: Some(NOW),
            ..NamedLimit::pct(None, Window::Other, "1 d", 62.0, Some(NOW + 9_000))
        };
        assert_eq!(pace(&other, NOW), None);
        for (window, passed) in [(Window::FiveHour, 899), (Window::Weekly, 30_239)] {
            assert_eq!(pace(&paced(window, 90.0, passed), NOW), None, "too early");
        }
        assert_eq!(pace(&good, NOW + FRESH_FOR_S + 1), None, "an old reading");
        assert_eq!(pace(&good, NOW - 1), None, "read ahead of the clock");
        assert!(
            !limit_parts(&good, NOW + FRESH_FOR_S + 1, &utc)
                .2
                .contains("early")
        );
    }

    /// Pace is a word in the popover's detail and nothing else.
    #[test]
    fn pace_changes_no_colour_no_card_value_and_no_accessible_name() {
        let five = def("ai.five_hour").unwrap();
        let models = def("ai.models").unwrap();
        let mut plain = facts();
        // Both windows are 57 % through: the 5-hour limit has 62 % used, the model's 70 %.
        plain.usage.limits[2].used = Some(70.0);
        let mut paced = plain.clone();
        for l in &mut paced.usage.limits {
            l.read_at = Some(NOW);
        }
        for d in [five, models] {
            let (a, b) = (item(d, &plain, &utc), item(d, &paced, &utc));
            assert_eq!(b.detail, format!("{} \u{b7} runs out early", a.detail));
            assert_eq!(b.tone, 0, "{}: pace alone never warns", d.id);
            assert_eq!(
                accessible(std::slice::from_ref(&a), None),
                accessible(std::slice::from_ref(&b), None)
            );
            assert_eq!(
                Item {
                    detail: a.detail.clone(),
                    ..b
                },
                a
            );
        }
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
        assert!(
            !listed.contains(&"pc.cpu_temp"),
            "no hardware monitor runs: CPU temp is not listed (rule 1460)"
        );
        assert!(listed.contains(&"pc.cpu"));
        // CPU temp ticked by the user (it is not by default), GPU ticked by default; both unreadable here.
        let mut list = list;
        list[1].on.push("pc.cpu_temp".into());
        let (rows, _) = card_layout(&list, &caps, &facts(), &utc);
        assert!(
            rows.iter()
                .all(|r| r.item.id != "pc.gpu" && r.item.id != "pc.cpu_temp"),
            "GPU and CPU temp are ticked but unreadable"
        );
        // Readable again (a monitor found by the probe): the ticked CPU temp is drawn, in every style.
        let temp = Caps {
            cpu_temp: true,
            ..caps
        };
        for style in [SectionStyle::Bars, SectionStyle::Dials] {
            let l = restyle(&list, PERF, style);
            let (rows, _) = card_layout(&l, &temp, &facts(), &utc);
            let r = rows.iter().find(|r| r.item.id == "pc.cpu_temp").unwrap();
            assert_eq!(r.item.value, "58\u{b0}", "{style:?}");
        }
        // Nothing drawable ticked (only GPU, unreadable here): the usage defaults join so the card can be clicked.
        let mut only_gpu = default_sections();
        only_gpu[0].on.clear();
        only_gpu[1].on = ids(&["pc.gpu"]);
        let forced = in_force(&only_gpu, &caps);
        assert_eq!(
            shown_ids(&forced, &caps),
            vec!["ai.weekly", "ai.models", "ai.account"]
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
        for id in ["ai.weekly", "ai.models", "ai.account", "pc.cpu", "pc.ram"] {
            list = flip(&list, &caps, id).unwrap();
        }
        assert_eq!(rows(&list), before, "no row moved");
        assert_eq!(shown_ids(&list, &caps), vec!["pc.gpu"]);
        assert_eq!(flip(&list, &caps, "pc.gpu"), None, "the last one stays");
        let (p, _) = picks(&list, &caps, &facts(), &utc);
        assert!(p.iter().find(|p| p.id() == "pc.gpu").unwrap().locked);
        let back = flip(&list, &caps, "ai.five_hour").unwrap();
        assert!(back[0].is_on("ai.five_hour"));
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
        let usage_h = HEAD_H + 6.0 * PICK_H + SECTION_FOOT;
        assert_eq!(
            heads,
            vec![("USAGE", 0.0), ("PERFORMANCE", usage_h + SECTION_SPACE)]
        );
        let first: Vec<(&str, bool)> = p
            .iter()
            .skip(1)
            .take(6)
            .map(|p| (p.id(), p.ticked))
            .collect();
        assert_eq!(
            first,
            vec![
                ("ai.weekly", true),
                ("ai.models", true),
                ("ai.five_hour", false),
                ("ai.account", true),
                ("ai.credits", false),
                ("ai.agents", false),
            ]
        );
        let perf_items = p.iter().filter(|p| p.sec == 1 && p.item.is_some()).count();
        assert_eq!(perf_items, 12);
        assert_eq!(
            h,
            usage_h + SECTION_SPACE + HEAD_H + 12.0 * PICK_H + SECTION_FOOT
        );
    }

    /// Rule 1413: a reorder touches only its own section, unknown ids keep their places, and a stray item goes home.
    #[test]
    fn reorders_stay_inside_their_section() {
        let mut list = default_sections();
        list[0].items = ids(&["ai.agents", "plugin.ci", "ai.weekly", "pc.cpu"]);
        list[0].on = ids(&["pc.cpu", "ai.weekly"]);
        let n = normalize(&list);
        assert_eq!(
            n[0].items,
            vec![
                "ai.agents",
                "plugin.ci",
                "ai.weekly",
                "ai.models",
                "ai.five_hour",
                "ai.account",
                "ai.credits"
            ],
            "CPU went home; the missing usage items joined"
        );
        assert!(n[1].is_on("pc.cpu"), "its tick went with it");
        let r = reorder_items(
            &n,
            USAGE,
            &[
                "ai.weekly",
                "ai.models",
                "ai.five_hour",
                "ai.account",
                "ai.credits",
                "ai.agents",
            ],
        )
        .unwrap();
        assert_eq!(
            r[0].items,
            vec![
                "ai.weekly",
                "plugin.ci",
                "ai.models",
                "ai.five_hour",
                "ai.account",
                "ai.credits",
                "ai.agents"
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

    /// Rule 2220, with issue #559's own time: Friday 2027-01-01 03:25.
    #[test]
    fn a_reset_a_week_away_never_reads_as_today() {
        // UTC, the fields `reset_text` reads; days are counted from that Friday.
        let now = day_number(2027, 1, 1) * 86_400 + 3 * 3_600 + 25 * 60;
        let utc = |ms: i64| {
            let s = ms.div_euclid(1000);
            let (day, t) = (s.div_euclid(86_400), s.rem_euclid(86_400) as i32);
            let first = day_number(2026, 12, 1);
            let n = (day - first) as i32;
            let (y, m, d) = if n < 31 {
                (2026, 12, n + 1)
            } else {
                (2027, 1, n - 30)
            };
            [y, m, d, t / 3_600, t / 60 % 60, t % 60, 0]
        };
        let at = |s: i64| reset_text(now + s, now, &utc);
        const DAY: i64 = 86_400;
        assert_eq!(at(60), "03:26", "today has no day's name");
        assert_eq!(at(DAY), "Sat 03:25");
        assert_eq!(at(6 * DAY), "Thu 03:25");
        assert_eq!(at(7 * DAY), "8 Jan 03:25", "not the name of today");
        // A week less an hour is still the eighth, unless the hour crosses midnight.
        assert_eq!(at(7 * DAY - 3_600), "8 Jan 02:25");
        assert_eq!(at(7 * DAY - 4 * 3_600), "Thu 23:25");
        // From one year into the next.
        let eve = now - 2 * DAY;
        assert_eq!(reset_text(eve + 2 * DAY, eve, &utc), "Fri 03:25");
        assert_eq!(reset_text(eve + 7 * DAY, eve, &utc), "6 Jan 03:25");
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
            agents_count(&agents, &working, &question, &failed, &hidden, &|id| id
                != "d"),
            (1, 3),
            "a works; b asks, c failed, h is hidden, x is no agent tab, d is another AI's (rule 1463)"
        );
    }

    /// Rule 1416: no foot in the normal state; only a problem, or no limits reading at all (with a limit ticked).
    #[test]
    fn the_foot_shows_only_when_something_is_wrong_or_missing() {
        let fine = foot(Some(NOW - 60), AccountNote::Fine, true, &utc);
        assert_eq!(
            fine,
            Foot::default(),
            "a reading and a fine source: nothing"
        );
        let asking = foot(None, AccountNote::Asking, true, &utc);
        assert_eq!(asking.missing, "Asking your Claude account.");
        assert!(asking.link);
        let busy = AccountNote::Failed(Failure::Busy, NOW + 600);
        let b = foot(Some(NOW - 60), busy, true, &utc);
        assert_eq!(b.missing, "");
        assert_eq!(b.problem, "Anthropic is busy, trying again at 01:03.");
        assert!(!b.link);
        assert_eq!(foot(None, busy, true, &utc).missing, "No limits yet.");
        assert_eq!(
            foot(None, busy, false, &utc),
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
        for quiet in [AccountNote::Asking, AccountNote::Fine] {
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
    /// agy as its source gives it (rule 1530): the Gemini group only, no group, no heading.
    fn agy_facts() -> Facts {
        let mut f = facts();
        f.ai = AgentKind::Agy;
        let lim = |w, label, used| NamedLimit {
            as_left: true,
            ..NamedLimit::pct(None, w, label, used, None)
        };
        f.usage = AiUsage {
            limits: vec![
                lim(Window::FiveHour, "5-hour", 30.0),
                lim(Window::Weekly, "Weekly", 15.0),
            ],
            plan: Some("Pro".into()),
            credits: Some("250 left".into()),
            at: Some(NOW),
        };
        f
    }

    fn usage_list(on: &[&str]) -> Vec<QuickSection> {
        let mut list = in_force(&default_sections(), &all_caps());
        list[0].on = ids(on);
        list[1].on.clear();
        list
    }

    /// Rule 1530 (Max 2026-12-12: "just show weekly, one weekly, drop the other one ... it's taller than the
    /// others"): agy draws its one Weekly with no heading and no hairline before the words, so its card is exactly as
    /// tall as another AI's with the same rows. 5-hour still follows its shared tick, before Weekly (rule 1462).
    #[test]
    fn agy_draws_one_weekly_and_is_never_taller() {
        let f = agy_facts();
        // The default ticks: one Weekly row, nothing for Model limits.
        let list = usage_list(&["ai.weekly", "ai.models"]);
        let (rows, h) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(String, &str, f32, bool)> = rows
            .iter()
            .map(|r| (r.item.label.clone(), r.item.value.as_str(), r.y, r.rule))
            .collect();
        assert_eq!(got, vec![("Weekly".to_string(), "15%", CARD_PAD, false)]);
        assert_eq!(h, CARD_PAD + BAR_H + CARD_PAD);
        assert!(rows.iter().all(|r| r.item.kind != Kind::Heading));
        // Everything ticked: 5-hour, Weekly, then the words 8 px apart, no hairline.
        let list = usage_list(&["ai.weekly", "ai.models", "ai.five_hour", "ai.credits"]);
        let (rows, h) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(String, &str, f32, bool)> = rows
            .iter()
            .map(|r| (r.item.label.clone(), r.item.value.as_str(), r.y, r.rule))
            .collect();
        assert_eq!(
            got,
            vec![
                ("5-hour".into(), "30%", 10.0, false),
                ("Weekly".into(), "15%", 38.0, false),
                ("Credits".into(), "250 left", 66.0, false),
            ]
        );
        assert_eq!(h, 86.0 + CARD_PAD);
        // The popover says what is left.
        assert!(
            rows[1].item.detail.starts_with("85% left"),
            "{}",
            rows[1].item.detail
        );
        // The same rows on Codex take the same height.
        let mut codex = f.clone();
        codex.ai = AgentKind::Codex;
        for l in &mut codex.usage.limits {
            l.as_left = false;
        }
        assert_eq!(card_layout(&list, &all_caps(), &codex, &utc).1, h);
        // Only Model limits ticked: agy has none, so the one "Models –" row keeps the card clickable (rule 1404).
        let list = usage_list(&["ai.models"]);
        let (rows, h) = card_layout(&list, &all_caps(), &f, &utc);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].item.value, NONE);
        assert_eq!(h, CARD_PAD + BAR_H + CARD_PAD);
    }

    /// Rule 1462: one tick list for every AI: the same ticks draw each AI's own numbers; Codex's model limits sit under
    /// their own heading; the strip takes its room at the top of the usage section.
    #[test]
    fn the_shared_ticks_draw_each_ais_numbers() {
        let list = usage_list(&["ai.weekly", "ai.models", "ai.credits"]);
        let mut f = facts();
        f.strip = true;
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(Kind, String, f32)> = rows
            .iter()
            .map(|r| (r.item.kind, r.item.label.clone(), r.y))
            .collect();
        assert_eq!(
            got,
            vec![
                (Kind::Strip, String::new(), 10.0),
                (Kind::Percent, "Weekly".into(), 40.0),
                (Kind::Percent, "Fable".into(), 68.0),
                (Kind::Text, "Credits".into(), 96.0),
            ]
        );
        f.ai = AgentKind::Codex;
        f.usage = AiUsage {
            limits: vec![
                NamedLimit::pct(None, Window::Weekly, "Weekly", 33.0, Some(NOW + 999)),
                NamedLimit {
                    group_name: "Spark".into(),
                    ..NamedLimit::pct(
                        Some("spark"),
                        Window::FiveHour,
                        "5-hour",
                        4.0,
                        Some(NOW + 99),
                    )
                },
            ],
            plan: Some("Plus".into()),
            credits: Some("5 left".into()),
            at: Some(NOW),
        };
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(String, String)> = rows
            .iter()
            .map(|r| (r.item.label.clone(), r.item.value.clone()))
            .collect();
        assert_eq!(
            got,
            vec![
                (String::new(), String::new()),
                ("Weekly".into(), "33%".into()),
                ("Spark".into(), String::new()),
                ("5-hour".into(), "4%".into()),
                ("Credits".into(), "5 left".into()),
            ]
        );
        assert_eq!(
            accessible(
                &rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>(),
                Some("Codex")
            ),
            "Quick view, Codex: weekly 33 %, 5-hour 4 %, credits 5 left. Opens the choices."
        );
    }

    /// Rule 1462, one order everywhere (Max, 2026-12-11): on Codex too the main rows come first, 5-hour then Weekly,
    /// whatever the ticks' order, so the main 5-hour row never lands under a model heading; then each model group under
    /// its heading, 5-hour then Weekly even when the answer gave Weekly first; then the words, after a hairline.
    #[test]
    fn codex_main_rows_come_first_and_every_group_is_5_hour_then_weekly() {
        let list = usage_list(&["ai.weekly", "ai.models", "ai.five_hour", "ai.credits"]);
        let mut f = facts();
        f.ai = AgentKind::Codex;
        let model = |w: Window, name: &str, used: f32| NamedLimit {
            group_name: "Spark".into(),
            ..NamedLimit::pct(Some("spark"), w, name, used, Some(NOW + 99))
        };
        f.usage = AiUsage {
            limits: vec![
                NamedLimit::pct(None, Window::Weekly, "Weekly", 33.0, Some(NOW + 999)),
                NamedLimit::pct(None, Window::FiveHour, "5-hour", 18.0, Some(NOW + 99)),
                model(Window::Weekly, "Weekly", 7.0),
                model(Window::FiveHour, "5-hour", 4.0),
            ],
            plan: Some("Plus".into()),
            credits: Some("12 left".into()),
            at: Some(NOW),
        };
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(String, String, bool)> = rows
            .iter()
            .map(|r| (r.item.label.clone(), r.item.value.clone(), r.rule))
            .collect();
        assert_eq!(
            got,
            vec![
                ("5-hour".into(), "18%".into(), false),
                ("Weekly".into(), "33%".into(), false),
                ("Spark".into(), String::new(), false),
                ("5-hour".into(), "4%".into(), false),
                ("Weekly".into(), "7%".into(), false),
                ("Credits".into(), "12 left".into(), true),
            ]
        );
        // The popover's Model limits value is the first row drawn.
        let models = def("ai.models").unwrap();
        assert_eq!(item(models, &f, &utc).value, "4%");
        // In Dials, a heading starts its own row of dials (held by agy's test before rule 1530).
        let mut list = usage_list(&["ai.weekly", "ai.models", "ai.five_hour"]);
        list[0].style = SectionStyle::Dials;
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        let got: Vec<(i32, f32)> = rows.iter().map(|r| (r.col, r.y)).collect();
        assert_eq!(
            got,
            vec![(0, 10.0), (1, 10.0), (-1, 64.0), (0, 84.0), (1, 84.0)]
        );
    }

    /// Rule 1534: the account row sits at its place in the list among the words, both ways, 30 px tall; none when
    /// the AI has no account to show; a full row in Dials. The main limits still come first (rule 1462).
    #[test]
    fn the_account_row_follows_the_list_order() {
        let mut f = facts();
        f.account = true;
        let got = |list: &[QuickSection], f: &Facts| -> Vec<(&'static str, i32, f32, f32)> {
            card_layout(list, &all_caps(), f, &utc)
                .0
                .iter()
                .map(|r| (r.item.id, r.col, r.y, r.h))
                .collect()
        };
        // Account before Credits, as the defaults list them.
        let list = usage_list(&["ai.weekly", "ai.account", "ai.credits"]);
        assert_eq!(
            got(&list, &f),
            vec![
                ("ai.weekly", -1, 10.0, BAR_H),
                ("ai.account", -1, 38.0, ACCOUNT_ROW_H),
                ("ai.credits", -1, 76.0, BAR_H),
            ]
        );
        assert_eq!(card_layout(&list, &all_caps(), &f, &utc).1, 96.0 + CARD_PAD);
        // Credits moved above Account: the rows follow.
        let mut moved = list.clone();
        moved[0].items = ids(&["ai.weekly", "ai.credits", "ai.account", "ai.agents"]);
        assert_eq!(
            got(&moved, &f),
            vec![
                ("ai.weekly", -1, 10.0, BAR_H),
                ("ai.credits", -1, 38.0, BAR_H),
                ("ai.account", -1, 66.0, ACCOUNT_ROW_H),
            ]
        );
        // No account known: no row and no room.
        let mut none = f.clone();
        none.account = false;
        assert_eq!(
            got(&moved, &none),
            vec![
                ("ai.weekly", -1, 10.0, BAR_H),
                ("ai.credits", -1, 38.0, BAR_H)
            ]
        );
        // Only Account ticked and no account known: the card shows nothing.
        let only = usage_list(&["ai.account"]);
        assert_eq!(
            card_layout(&only, &all_caps(), &none, &utc),
            (Vec::new(), 0.0)
        );
        // Account listed above Weekly: the main limits still come first (rule 1462), then Account.
        let mut first = usage_list(&["ai.account", "ai.weekly"]);
        first[0].items = ids(&["ai.account", "ai.weekly"]);
        assert_eq!(
            got(&first, &f),
            vec![
                ("ai.weekly", -1, 10.0, BAR_H),
                ("ai.account", -1, 38.0, ACCOUNT_ROW_H),
            ]
        );
        // Dials: the dials fill their row, then Account takes a full row of its own, in the list's order with the
        // words.
        let mut dials = usage_list(&["ai.weekly", "ai.account", "ai.credits", "ai.agents"]);
        dials[0].style = SectionStyle::Dials;
        assert_eq!(
            got(&dials, &f),
            vec![
                ("ai.weekly", 0, 10.0, DIAL_H),
                ("ai.agents", 1, 10.0, DIAL_H),
                ("ai.account", -1, 64.0, ACCOUNT_ROW_H),
                ("ai.credits", -1, 102.0, BAR_H),
            ]
        );
        // The account row is never part of the card's accessible label (rule 1534).
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        let label = accessible(
            &rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>(),
            None,
        );
        assert!(!label.to_lowercase().contains("account"), "{label}");
    }

    /// The card is never empty: only Model limits ticked with none to draw shows one "–" row (rule 1404).
    #[test]
    fn an_empty_model_list_alone_still_draws_a_row() {
        let list = usage_list(&["ai.models"]);
        let mut f = facts();
        f.ai = AgentKind::Codex;
        f.usage = AiUsage::default();
        let (rows, h) = card_layout(&list, &all_caps(), &f, &utc);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].item.label.as_str(), rows[0].item.value.as_str()),
            ("Models", NONE)
        );
        assert!(h > 0.0);
        // With other rows there, an empty list draws nothing.
        let list = usage_list(&["ai.models", "ai.weekly"]);
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].item.id, "ai.weekly");
    }

    /// Rule 1462: "n/a" is dim, with no ticks and no warn colour, and the popover says so.
    #[test]
    fn an_item_never_reported_reads_na() {
        let mut f = agy_facts();
        f.na = vec!["ai.credits"];
        let i = item(def("ai.credits").unwrap(), &f, &utc);
        assert!(i.na);
        assert_eq!((i.value.as_str(), i.fraction, i.tone), (NA, None, 0));
        let list = usage_list(&["ai.credits"]);
        let (rows, _) = card_layout(&list, &all_caps(), &f, &utc);
        assert_eq!(rows.len(), 1, "an n/a row alone is still drawn");
        assert_eq!(
            other_problem(AgentKind::Codex, Some(Failure::Expired)),
            "Open Codex to refresh its login."
        );
        assert_eq!(other_problem(AgentKind::Agy, None), "");
        assert_eq!(other_problem(AgentKind::Claude, Some(Failure::Busy)), "");
    }
}
