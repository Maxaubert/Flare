//! The sidebar quick view's items as data (issue #354, rules 1403 to 1407): the item table, what each item reads now,
//! the card's rows and the popover's checklist. The card and the popover draw any item the same way, so a later item
//! needs no new drawing. Pure: the facts come in, the words and fractions go out.

use flare_settings::quick_view::DEFAULT_ITEMS;

use crate::usage_api::Failure;
use crate::usage_feed::{Limit, LimitsFrom};

/// The ticks of a row: each one is 5 %.
pub const TICKS: i32 = 20;
/// Dials show this many items; the rest are ticked but not drawn (the popover says so).
pub const DIALS_MAX: usize = 3;
/// From here a value is drawn in `Theme.warn` (rule 1406).
pub const WARN_AT: f32 = 0.80;
/// From here a value is drawn in `Theme.danger` (rule 1406).
pub const DANGER_AT: f32 = 0.95;
/// What the card and the popover show for no reading.
pub const NONE: &str = "\u{2013}";

/// The headings of the popover, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Claude,
    Pc,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Claude => "Claude",
            Group::Pc => "This PC",
        }
    }
}

/// One item of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemDef {
    pub id: &'static str,
    pub group: Group,
    /// The popover's name.
    pub name: &'static str,
    /// The card's label (46 px wide).
    pub label: &'static str,
}

/// Every item of v1, in the popover's order (the spec's table).
pub const ITEMS: [ItemDef; 6] = [
    ItemDef {
        id: "claude.five_hour",
        group: Group::Claude,
        name: "5-hour limit",
        label: "5-hour",
    },
    ItemDef {
        id: "claude.weekly",
        group: Group::Claude,
        name: "Weekly limit",
        label: "Weekly",
    },
    ItemDef {
        id: "claude.context",
        group: Group::Claude,
        name: "Context",
        label: "Context",
    },
    ItemDef {
        id: "claude.agents",
        group: Group::Claude,
        name: "Agents working",
        label: "Agents",
    },
    ItemDef {
        id: "pc.ram",
        group: Group::Pc,
        name: "RAM",
        label: "RAM",
    },
    ItemDef {
        id: "pc.cpu",
        group: Group::Pc,
        name: "CPU",
        label: "CPU",
    },
];

/// The item an id names, if this Flare knows it.
pub fn def(id: &str) -> Option<&'static ItemDef> {
    ITEMS.iter().find(|d| d.id == id)
}

/// The ids that need the PC sampler (rule 1407).
pub fn is_pc(id: &str) -> bool {
    def(id).is_some_and(|d| d.group == Group::Pc)
}

/// The known ticked items, in the card's order. Unknown ids are skipped (and kept in the pref).
pub fn ticked(raw: &[String]) -> Vec<&'static ItemDef> {
    raw.iter().filter_map(|id| def(id)).collect()
}

/// The items in force: the stored ones, or (when none of them is known to this Flare, say all came from a newer one)
/// the defaults after them, so the card always has an item to click (rule 1404). Unknown ids stay as they were.
pub fn in_force(raw: &[String]) -> Vec<String> {
    let mut out = raw.to_vec();
    if ticked(raw).is_empty() {
        out.extend(DEFAULT_ITEMS.iter().map(|s| (*s).to_string()));
    }
    out
}

/// The popover's order, fixed while it is open so a row never jumps under the pointer: the ticked items in the card's
/// order, then each other item right after the last listed item of its group (at the defaults, the table).
pub fn list_order(raw: &[String]) -> Vec<&'static str> {
    let mut order: Vec<&'static str> = ticked(raw).iter().map(|d| d.id).collect();
    let rest: Vec<&ItemDef> = ITEMS.iter().filter(|d| !order.contains(&d.id)).collect();
    for d in rest {
        let after = order
            .iter()
            .rposition(|id| def(id).is_some_and(|o| o.group == d.group));
        match after {
            Some(i) => order.insert(i + 1, d.id),
            None => order.push(d.id),
        }
    }
    order
}

/// The pref for the list `order` with the ticked set `on`: the ticked ids in the list's order (the card's order), then
/// the unknown ids of `raw` as they were.
fn stored(order: &[&'static str], on: &[&str], raw: &[String]) -> Vec<String> {
    order
        .iter()
        .filter(|id| on.contains(id))
        .map(|id| (*id).to_string())
        .chain(raw.iter().filter(|r| def(r).is_none()).cloned())
        .collect()
}

/// The pref with `id` ticked or unticked, the list's order kept. `None` when refused: the last known ticked item
/// cannot be unticked (rule 1404), so the card can always be clicked again; nor can an id the list does not hold.
pub fn flip(order: &[&'static str], raw: &[String], id: &str) -> Option<Vec<String>> {
    if !order.contains(&id) {
        return None;
    }
    let mut on: Vec<&str> = ticked(raw).iter().map(|d| d.id).collect();
    if let Some(i) = on.iter().position(|o| *o == id) {
        if on.len() <= 1 {
            return None;
        }
        on.remove(i);
    } else {
        on.push(id);
    }
    Some(stored(order, &on, raw))
}

/// The list with `id` moved `delta` places (any row, across the groups too). `None` when it cannot move.
pub fn moved(order: &[&'static str], id: &str, delta: i32) -> Option<Vec<&'static str>> {
    let at = order.iter().position(|o| *o == id)?;
    let to = at as i64 + i64::from(delta);
    if delta == 0 || to < 0 || to >= order.len() as i64 {
        return None;
    }
    let mut out = order.to_vec();
    let item = out.remove(at);
    out.insert(to as usize, item);
    Some(out)
}

/// The pref that follows a reordered list: the same ticked set, in the list's new order.
pub fn stored_for(order: &[&'static str], raw: &[String]) -> Vec<String> {
    let on: Vec<&str> = ticked(raw).iter().map(|d| d.id).collect();
    stored(order, &on, raw)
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
    /// The front tab's context, 0 to 100.
    pub context: Option<f32>,
    /// (working, agent tabs), hidden sessions left out.
    pub agents: (usize, usize),
    /// (used, total) bytes of RAM.
    pub ram: Option<(u64, u64)>,
    /// Busy share of the CPU, 0 to 1, over the last sample.
    pub cpu: Option<f32>,
    /// When the newest limits reading came.
    pub limits_at: Option<i64>,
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
    pub group: Group,
    pub name: &'static str,
    pub label: &'static str,
    /// The card's value: "62%", "2/5", or the dash.
    pub value: String,
    /// The dial's value: "62", "2/5", or the dash.
    pub dial: String,
    /// The popover's value: "62% · 14:40", "2 of 5", "21 / 64 GB".
    pub detail: String,
    /// 0 to 1, or `None` for no reading (empty ticks).
    pub fraction: Option<f32>,
    pub tone: i32,
}

fn pct_text(p: f32) -> String {
    format!("{}%", p.round() as i64)
}

/// An item read from the facts; `tz` turns a reset time into local fields (`[y, mo, d, h, mi, s, ms]`).
pub fn item(d: &'static ItemDef, f: &Facts, tz: &dyn Fn(i64) -> [i32; 7]) -> Item {
    let limit = |l: Option<Limit>| match l {
        Some(l) => {
            let v = pct_text(l.used);
            let detail = format!("{v} \u{b7} {}", reset_text(l.resets_at, f.now_unix, tz));
            (Some(l.used / 100.0), v, detail)
        }
        None => (None, NONE.to_string(), NONE.to_string()),
    };
    let (fraction, value, detail) = match d.id {
        "claude.five_hour" => limit(f.five_hour),
        "claude.weekly" => limit(f.weekly),
        "claude.context" => match f.context {
            Some(c) => (Some(c / 100.0), pct_text(c), pct_text(c)),
            None => (None, NONE.to_string(), NONE.to_string()),
        },
        "claude.agents" => {
            let (w, n) = f.agents;
            let frac = if n > 0 { w as f32 / n as f32 } else { 0.0 };
            (Some(frac), format!("{w}/{n}"), format!("{w} of {n}"))
        }
        "pc.ram" => match f.ram {
            Some((used, total)) if total > 0 => {
                let frac = used as f32 / total as f32;
                let gb = |b: u64| (b as f64 / (1u64 << 30) as f64).round() as u64;
                (
                    Some(frac),
                    pct_text(frac * 100.0),
                    format!("{} / {} GB", gb(used), gb(total)),
                )
            }
            _ => (None, NONE.to_string(), NONE.to_string()),
        },
        "pc.cpu" => match f.cpu {
            Some(c) => (Some(c), pct_text(c * 100.0), pct_text(c * 100.0)),
            None => (None, NONE.to_string(), NONE.to_string()),
        },
        _ => (None, NONE.to_string(), NONE.to_string()),
    };
    let fraction = fraction.map(|x| x.clamp(0.0, 1.0));
    Item {
        id: d.id,
        group: d.group,
        name: d.name,
        label: d.label,
        dial: value.trim_end_matches('%').to_string(),
        value,
        detail,
        fraction,
        // The count of agents is not a limit: it never turns warn (5 of 5 working is good news).
        tone: if d.id == "claude.agents" {
            0
        } else {
            tone(fraction)
        },
    }
}

/// The card's rows: the known ticked items in order (Dials: the first three).
pub fn card_items(
    raw: &[String],
    dials: bool,
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Vec<Item> {
    let mut defs = ticked(raw);
    if dials {
        defs.truncate(DIALS_MAX);
    }
    defs.into_iter().map(|d| item(d, f, tz)).collect()
}

/// One row of the popover's checklist.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub item: Item,
    pub ticked: bool,
    /// The last ticked item: its box is faint and a press does nothing.
    pub locked: bool,
    /// The heading drawn above the row ("" for none): whenever the group changes.
    pub heading: &'static str,
}

/// The checklist in the list's `order`, each row ticked as `raw` says, a heading whenever the group changes (at the
/// defaults this is the table with its two headings).
pub fn picks(
    order: &[&'static str],
    raw: &[String],
    f: &Facts,
    tz: &dyn Fn(i64) -> [i32; 7],
) -> Vec<Pick> {
    let on = ticked(raw);
    let alone = on.len() == 1;
    let mut out: Vec<Pick> = Vec::new();
    let mut last: Option<Group> = None;
    for d in order.iter().filter_map(|id| def(id)) {
        let is_on = on.iter().any(|o| o.id == d.id);
        let heading = if last != Some(d.group) {
            d.group.title()
        } else {
            ""
        };
        last = Some(d.group);
        out.push(Pick {
            item: item(d, f, tz),
            ticked: is_on,
            locked: is_on && alone,
            heading,
        });
    }
    out
}

/// The popover's geometry, in css px: a heading's height and a row's.
pub const HEADING_H: f32 = 22.0;
pub const PICK_H: f32 = 28.0;

/// Each pick's top in the list (a heading sits above its row), and the list's height.
pub fn pick_tops(p: &[Pick]) -> (Vec<f32>, f32) {
    let mut y = 0.0;
    let mut tops = Vec::with_capacity(p.len());
    for pick in p {
        if !pick.heading.is_empty() {
            y += HEADING_H;
        }
        tops.push(y);
        y += PICK_H;
    }
    (tops, y)
}

/// Where a row dropped at `y` (in the list) lands: the place of the row nearest to it, as a `moved` delta. `None` for no
/// move.
pub fn drop_delta(p: &[Pick], from: &str, y: f32) -> Option<i32> {
    let (tops, _) = pick_tops(p);
    let at = p.iter().position(|q| q.item.id == from)?;
    let to = tops
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let da = (*a + PICK_H / 2.0 - y).abs();
            let db = (*b + PICK_H / 2.0 - y).abs();
            da.total_cmp(&db)
        })
        .map(|(k, _)| k)?;
    let delta = to as i32 - at as i32;
    (delta != 0).then_some(delta)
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

/// The popover's quiet line: where the newest limits came from and how old they are, or what waits for them.
pub fn source_line(
    limits_at: Option<i64>,
    from: LimitsFrom,
    account: AccountNote,
    now_unix: i64,
) -> String {
    let Some(at) = limits_at else {
        return match account {
            AccountNote::Off => "Limits need the status line feed.",
            AccountNote::Asking => "Asking your Claude account.",
            AccountNote::Fine | AccountNote::Failed(..) => "No limits yet.",
        }
        .to_string();
    };
    let s = (now_unix - at).max(0);
    let ago = if s < 60 {
        "just now".to_string()
    } else if s < 3600 {
        format!("{} m ago", s / 60)
    } else if s < 86_400 {
        format!("{} h ago", s / 3600)
    } else {
        format!("{} d ago", s / 86_400)
    };
    let from = match from {
        LimitsFrom::StatusLine => "From the status line",
        LimitsFrom::Account => "From your Claude account",
    };
    format!("{from}, {ago}")
}

/// Why the account gave no reading on its last try, on the line under the source; "" when it is off or fine. The
/// time of the next try is local `HH:MM` through `tz` (as the reset times).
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

/// The card's accessible name: "Quick view: 5-hour 62 %, weekly 84 %, context 41 %. Opens the choices."
pub fn accessible(items: &[Item]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|i| {
            let mut label = i.label.to_string();
            // "Weekly" reads "weekly"; "RAM" and "CPU" stay as they are.
            if label.chars().nth(1).is_some_and(char::is_lowercase) {
                label = label[..1].to_lowercase() + &label[1..];
            }
            let value = if i.value == NONE {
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

    const NOW: i64 = 1_796_000_000;
    const DEFAULTS: [&str; 3] = ["claude.five_hour", "claude.weekly", "claude.context"];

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
            context: Some(41.0),
            agents: (2, 5),
            ram: Some((21 << 30, 64 << 30)),
            cpu: Some(0.12),
            limits_at: Some(NOW - 180),
        }
    }

    #[test]
    fn the_defaults_draw_the_mockup_values() {
        let raw = ids(&DEFAULTS);
        let rows = card_items(&raw, false, &facts(), &utc);
        let got: Vec<(&str, &str, i32, i32)> = rows
            .iter()
            .map(|r| (r.label, r.value.as_str(), ticks_on(r.fraction), r.tone))
            .collect();
        assert_eq!(
            got,
            vec![
                ("5-hour", "62%", 12, 0),
                ("Weekly", "84%", 16, 1),
                ("Context", "41%", 8, 0)
            ]
        );
        assert_eq!(
            accessible(&rows),
            "Quick view: 5-hour 62 %, weekly 84 %, context 41 %. Opens the choices."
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
    fn no_reading_is_a_dash_with_empty_ticks() {
        let f = Facts {
            now_unix: NOW,
            ..Facts::default()
        };
        for d in ITEMS.iter().filter(|d| d.id != "claude.agents") {
            let i = item(d, &f, &utc);
            assert_eq!((i.value.as_str(), i.fraction), (NONE, None), "{}", d.id);
            assert_eq!(i.dial, NONE);
        }
        let none = card_items(&ids(&["claude.weekly"]), false, &f, &utc);
        assert_eq!(
            accessible(&none),
            "Quick view: weekly no reading. Opens the choices."
        );
    }

    #[test]
    fn the_popover_values_carry_the_reset_time_and_the_units() {
        let f = facts();
        let detail = |id: &str| item(def(id).unwrap(), &f, &utc).detail;
        // NOW is 2026-11-30 00:53:20 UTC, a Monday.
        assert_eq!(utc(NOW * 1000)[..5], [2026, 11, 30, 0, 53]);
        assert_eq!(detail("claude.five_hour"), "62% \u{b7} 03:03");
        assert_eq!(detail("claude.weekly"), "84% \u{b7} Thu 00:53");
        assert_eq!(detail("claude.agents"), "2 of 5");
        assert_eq!(detail("pc.ram"), "21 / 64 GB");
        assert_eq!(detail("pc.cpu"), "12%");
        let card = |id: &str| item(def(id).unwrap(), &f, &utc);
        assert_eq!(card("claude.agents").value, "2/5");
        assert_eq!(card("claude.agents").tone, 0, "agents never warn");
        assert_eq!(card("pc.ram").value, "33%");
        assert_eq!(card("pc.ram").dial, "33");
    }

    #[test]
    fn the_weekday_is_right_across_years() {
        assert_eq!(weekday(1970, 1, 1), 3, "a Thursday");
        assert_eq!(weekday(2026, 12, 3), 3, "a Thursday");
        assert_eq!(weekday(2024, 2, 29), 3, "a Thursday");
        assert_eq!(weekday(2000, 1, 1), 5, "a Saturday");
    }

    #[test]
    fn the_last_ticked_item_cannot_be_unticked() {
        let raw = ids(&["claude.weekly", "plugin.ci"]);
        let order = list_order(&raw);
        assert_eq!(
            flip(&order, &raw, "claude.weekly"),
            None,
            "the last known one"
        );
        assert_eq!(
            flip(&order, &raw, "plugin.ci"),
            None,
            "unknown ids are not in the list"
        );
        // RAM joins the card where the list holds it (after Agents working), the unknown id kept at the end.
        assert_eq!(
            flip(&order, &raw, "pc.ram"),
            Some(ids(&["claude.weekly", "pc.ram", "plugin.ci"]))
        );
        let two = ids(&["claude.weekly", "plugin.ci", "pc.ram"]);
        assert_eq!(
            flip(&list_order(&two), &two, "claude.weekly"),
            Some(ids(&["pc.ram", "plugin.ci"]))
        );
        let p = picks(&order, &raw, &facts(), &utc);
        let weekly = p.iter().find(|p| p.item.id == "claude.weekly").unwrap();
        assert!(weekly.ticked && weekly.locked);
        assert!(
            p.iter()
                .filter(|p| p.item.id != "claude.weekly")
                .all(|p| !p.locked)
        );
    }

    #[test]
    fn a_tick_keeps_every_row_where_it_is() {
        let raw = ids(&DEFAULTS);
        let order = list_order(&raw);
        let rows = |raw: &[String]| -> Vec<&str> {
            picks(&order, raw, &facts(), &utc)
                .iter()
                .map(|p| p.item.id)
                .collect()
        };
        let before = rows(&raw);
        let ticked = flip(&order, &raw, "pc.ram").unwrap();
        assert_eq!(rows(&ticked), before, "the list does not move");
        assert_eq!(
            ticked,
            ids(&[
                "claude.five_hour",
                "claude.weekly",
                "claude.context",
                "pc.ram"
            ])
        );
        let back = flip(&order, &ticked, "pc.ram").unwrap();
        assert_eq!(back, raw, "a second tick undoes the first");
    }

    #[test]
    fn a_move_goes_anywhere_and_the_card_follows_the_list() {
        let raw = ids(&["claude.weekly", "plugin.ci", "pc.ram"]);
        let order = list_order(&raw);
        assert_eq!(
            order,
            vec![
                "claude.weekly",
                "claude.five_hour",
                "claude.context",
                "claude.agents",
                "pc.ram",
                "pc.cpu"
            ]
        );
        // RAM up past the Claude rows, to the top: across the groups.
        let up = moved(&order, "pc.ram", -4).unwrap();
        assert_eq!(up[0], "pc.ram");
        assert_eq!(
            stored_for(&up, &raw),
            ids(&["pc.ram", "claude.weekly", "plugin.ci"])
        );
        // An unticked row moves too; the card is unchanged.
        let agents = moved(&order, "claude.agents", -3).unwrap();
        assert_eq!(agents[0], "claude.agents");
        assert_eq!(
            stored_for(&agents, &raw),
            ids(&["claude.weekly", "pc.ram", "plugin.ci"])
        );
        assert_eq!(moved(&order, "claude.weekly", -1), None);
        assert_eq!(moved(&order, "pc.cpu", 1), None);
    }

    #[test]
    fn the_checklist_follows_the_list_with_a_heading_where_the_group_changes() {
        let raw = ids(&DEFAULTS);
        let p = picks(&list_order(&raw), &raw, &facts(), &utc);
        let rows: Vec<(&str, &str, bool)> =
            p.iter().map(|p| (p.heading, p.item.id, p.ticked)).collect();
        assert_eq!(
            rows,
            vec![
                ("Claude", "claude.five_hour", true),
                ("", "claude.weekly", true),
                ("", "claude.context", true),
                ("", "claude.agents", false),
                ("This PC", "pc.ram", false),
                ("", "pc.cpu", false),
            ]
        );
        // RAM first on the card: This PC opens the list, then Claude.
        let raw = ids(&["pc.ram", "claude.weekly"]);
        let p = picks(&list_order(&raw), &raw, &facts(), &utc);
        let heads: Vec<(&str, &str)> = p.iter().map(|p| (p.heading, p.item.id)).collect();
        assert_eq!(
            heads,
            vec![
                ("This PC", "pc.ram"),
                ("", "pc.cpu"),
                ("Claude", "claude.weekly"),
                ("", "claude.five_hour"),
                ("", "claude.context"),
                ("", "claude.agents"),
            ]
        );
        let (tops, h) = pick_tops(&p);
        assert_eq!(tops[0], HEADING_H);
        assert_eq!(tops[2], HEADING_H * 2.0 + PICK_H * 2.0);
        assert_eq!(h, HEADING_H * 2.0 + PICK_H * 6.0);
    }

    #[test]
    fn a_drop_lands_on_the_nearest_row() {
        let raw = ids(&DEFAULTS);
        let p = picks(&list_order(&raw), &raw, &facts(), &utc);
        let (tops, _) = pick_tops(&p);
        assert_eq!(drop_delta(&p, "claude.context", tops[0] + 2.0), Some(-2));
        assert_eq!(drop_delta(&p, "claude.five_hour", tops[1] + 14.0), Some(1));
        assert_eq!(
            drop_delta(&p, "claude.five_hour", 500.0),
            Some(5),
            "past the end"
        );
        assert_eq!(drop_delta(&p, "claude.five_hour", tops[0] + 3.0), None);
        assert_eq!(
            drop_delta(&p, "pc.ram", tops[0]),
            Some(-4),
            "an unticked row moves too"
        );
    }

    #[test]
    fn only_unknown_ids_bring_the_defaults_in() {
        assert_eq!(
            in_force(&ids(&["plugin.ci"])),
            ids(&[
                "plugin.ci",
                "claude.five_hour",
                "claude.weekly",
                "claude.context"
            ])
        );
        assert_eq!(in_force(&ids(&["pc.cpu"])), ids(&["pc.cpu"]));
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

    #[test]
    fn dials_show_the_first_three() {
        let raw = ids(&[
            "claude.five_hour",
            "claude.weekly",
            "claude.context",
            "pc.cpu",
        ]);
        assert_eq!(card_items(&raw, true, &facts(), &utc).len(), 3);
        assert_eq!(card_items(&raw, false, &facts(), &utc).len(), 4);
    }

    #[test]
    fn the_source_line_says_how_old_the_limits_are() {
        let line = |at| source_line(at, LimitsFrom::StatusLine, AccountNote::Off, NOW);
        assert_eq!(line(None), "Limits need the status line feed.");
        assert_eq!(line(Some(NOW - 180)), "From the status line, 3 m ago");
        assert_eq!(line(Some(NOW - 5)), "From the status line, just now");
        assert_eq!(line(Some(NOW - 7200)), "From the status line, 2 h ago");
    }

    /// Rule 1411: the line names the source of the newest limits, and what the account source waits for.
    #[test]
    fn the_source_line_names_the_account_and_its_problem() {
        assert_eq!(
            source_line(Some(NOW - 60), LimitsFrom::Account, AccountNote::Fine, NOW),
            "From your Claude account, 1 m ago"
        );
        let busy = AccountNote::Failed(Failure::Busy, NOW + 600);
        assert_eq!(
            source_line(Some(NOW - 180), LimitsFrom::StatusLine, busy, NOW),
            "From the status line, 3 m ago"
        );
        assert_eq!(
            source_line(None, LimitsFrom::StatusLine, AccountNote::Asking, NOW),
            "Asking your Claude account."
        );
        assert_eq!(
            source_line(None, LimitsFrom::StatusLine, busy, NOW),
            "No limits yet."
        );
        // 2026-11-30 00:53:20 UTC + 600 s, read in UTC.
        assert_eq!(
            account_problem(busy, &utc),
            "Anthropic is busy, trying again at 01:03."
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
