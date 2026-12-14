//! The sidebar quick view's settings (issue #354, rules 1403 to 1407, 1412 to 1417 and 1462 to 1469): the switch in
//! Settings > Agents > Quick view, the AI tabs (the last AI shown, the hidden ones, the found ones), and the card's sections (quick view v2): each section's style (Bars or Dials), its items in
//! their order, and which of them are ticked; the sections themselves in their order.
//!
//! `flare.quickview.sections` is JSON: `[{"id":"usage","style":"bars","items":[...],"on":[...]}, ...]`. An id this
//! Flare does not know (an item or a whole section) is kept as it is, so a newer or an older Flare does not lose a
//! choice; the window skips it when it draws. Junk reads as the defaults, never a crash. Before v2 the card kept
//! `flare.quickview.items` (the ticked ids in order) and `flare.quickview.look` (ticks or dials); until v2 writes its
//! own key, those are read into sections (`migrate`), and they are never rewritten, so an older Flare still reads them.

use serde_json::{Value, json};

use crate::kv::{PrefStore, bool_pref_get, bool_pref_set};
use crate::tab_layout::{TabLayout, tab_layout};

/// "Usage in the sidebar": on until somebody switches it off.
pub const ON_KEY: &str = "flare.quickview.on";
/// The sections (v2).
pub const SECTIONS_KEY: &str = "flare.quickview.sections";
/// v1: the ticked items in the card's order. Read only, to migrate.
pub const ITEMS_KEY: &str = "flare.quickview.items";
/// v1: "ticks" or "dials" for the whole card. Read only, to migrate.
pub const LOOK_KEY: &str = "flare.quickview.look";

/// The Claude usage section's id.
pub const USAGE: &str = "usage";
/// The Performance section's id.
pub const PERF: &str = "perf";

/// The usage section before anybody chose (provider tabs, rule 1462: one list for every AI): Weekly and Model limits
/// ticked (as Weekly and Fable were, rule 1419); the 5-hour limit unticked (most plans have none); Account (which shows
/// the plan, so there is no Plan item) and Credits before Agents.
/// No per-session number is offered: the card is app-wide (rule 1418).
pub const USAGE_ITEMS: [&str; 6] = [
    "ai.weekly",
    "ai.models",
    "ai.five_hour",
    "ai.account",
    "ai.credits",
    "ai.agents",
];
pub const USAGE_ON: [&str; 3] = ["ai.weekly", "ai.models", "ai.account"];
/// Items added after people had stored their lists, each ticked by default (rule 1537): a stored usage section that does
/// not list one yet gets it after the item named here (else at the end), ticked, once. From then on it is in the list,
/// so an untick stays. The item named may be a retired one (`ai.plan`): the new item takes its place, and the retired
/// id is dropped only after that.
pub const ADDED_ON: [(&str, &str); 1] = [("ai.account", "ai.plan")];

/// A stored usage section without an item of [`ADDED_ON`] gets it, ticked.
fn add_new_items(s: &mut QuickSection) {
    if s.id != USAGE {
        return;
    }
    for (id, after) in ADDED_ON {
        if s.items.iter().any(|i| i == id) {
            continue;
        }
        let at = s
            .items
            .iter()
            .position(|i| i == after)
            .map_or(s.items.len(), |k| k + 1);
        s.items.insert(at, id.to_string());
        if !s.on.iter().any(|o| o == id) {
            s.on.push(id.to_string());
        }
    }
}
/// Ids an earlier build offered and this one dropped for good: a stored list loses them silently (never kept as an
/// unknown id, never counted as ticked). `claude.context` went on 2026-11-30: context is per session, not app-wide.
/// `ai.plan` went on 2026-12-13: the Account row shows the plan (Max, rule 1555).
pub const RETIRED: [&str; 2] = ["claude.context", "ai.plan"];

fn retired(id: &str) -> bool {
    RETIRED.contains(&id)
}

/// The usage ids before the provider tabs (2026-12-10) and the shared ids they became; read on every load, written
/// only when the person next changes the list (rule 1462).
pub const RENAMED: [(&str, &str); 4] = [
    ("claude.five_hour", "ai.five_hour"),
    ("claude.weekly", "ai.weekly"),
    ("claude.fable", "ai.models"),
    ("claude.agents", "ai.agents"),
];

/// An id as this build names it.
pub fn current_id(id: &str) -> &str {
    RENAMED
        .iter()
        .find(|(old, _)| *old == id)
        .map_or(id, |(_, new)| new)
}

/// The AI the card last showed (`claude`, `codex` or `agy`).
pub const PROVIDER_KEY: &str = "flare.quickview.provider";
/// The AIs hidden in Settings (a JSON list of `claude`, `codex`, `agy`; unknown values kept).
pub const HIDDEN_AIS_KEY: &str = "flare.quickview.hidden_ais";
/// The AIs, in the strip's order: the ids of `flare_agent::kinds::RESUMABLE_AGENTS` (this crate cannot depend on it;
/// the flare crate's `the_settings_ais_are_the_agent_list` pins the two together).
pub const AIS: [&str; 3] = [AI_CLAUDE, AI_CODEX, AI_AGY];
const AI_CLAUDE: &str = "claude";
const AI_CODEX: &str = "codex";
pub const AI_AGY: &str = "agy";

/// The AI the card last showed, if it is one of [`AIS`] (junk reads as none: the first shown AI).
pub fn quickview_provider(s: &PrefStore) -> Option<String> {
    s.get(PROVIDER_KEY)
        .map(|p| p.trim().to_string())
        .filter(|p| AIS.contains(&p.as_str()))
}

pub fn set_quickview_provider(s: &PrefStore, ai: &str) {
    if AIS.contains(&ai) {
        s.set(PROVIDER_KEY, ai);
    }
}

/// The AIs hidden in Settings. Junk reads as none hidden.
pub fn hidden_ais(s: &PrefStore) -> Vec<String> {
    s.get(HIDDEN_AIS_KEY)
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| id_list(Some(&v)))
        .unwrap_or_default()
}

pub fn set_hidden_ais(s: &PrefStore, list: &[String]) {
    s.set(HIDDEN_AIS_KEY, &json!(list).to_string());
}

/// The AIs the window found on this computer (written by the window after its look at start, read by Settings).
pub const FOUND_AIS_KEY: &str = "flare.quickview.found_ais";

/// The AIs found on this computer; `None` before the window first looked.
pub fn found_ais(s: &PrefStore) -> Option<Vec<String>> {
    s.get(FOUND_AIS_KEY)
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| {
            id_list(Some(&v))
                .into_iter()
                .filter(|a| AIS.contains(&a.as_str()))
                .collect()
        })
}

pub fn set_found_ais(s: &PrefStore, list: &[&str]) {
    let now = json!(list).to_string();
    if s.get(FOUND_AIS_KEY).as_deref() != Some(now.as_str()) {
        s.set(FOUND_AIS_KEY, &now);
    }
}

/// The last plan each AI reported, so the card has it before a fresh reading and after a restart (rule 1529):
/// JSON `{"claude":"Max 20x","agy":"Google AI Pro"}`. Plan names only, never anything from a login.
pub const PLANS_KEY: &str = "flare.quickview.plans";
/// The longest plan text kept.
pub const PLAN_MAX: usize = 40;

fn plans_map(s: &PrefStore) -> serde_json::Map<String, Value> {
    s.get(PLANS_KEY)
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn plan_ok(p: &str) -> Option<&str> {
    let p = p.trim();
    (!p.is_empty() && p.chars().count() <= PLAN_MAX).then_some(p)
}

/// The plan `ai` last reported; `None` for none, an AI that is not one of [`AIS`] or junk.
pub fn remembered_plan(s: &PrefStore, ai: &str) -> Option<String> {
    if !AIS.contains(&ai) {
        return None;
    }
    plans_map(s)
        .get(ai)
        .and_then(Value::as_str)
        .and_then(plan_ok)
        .map(str::to_string)
}

/// Keeps `plan` as `ai`'s plan (`None` forgets it). Written only when it changes; an AI that is not one of [`AIS`],
/// an empty or an over-long plan is never written.
pub fn remember_plan(s: &PrefStore, ai: &str, plan: Option<&str>) {
    if !AIS.contains(&ai) {
        return;
    }
    let plan = plan.and_then(plan_ok);
    let mut map = plans_map(s);
    if map.get(ai).and_then(Value::as_str) == plan {
        return;
    }
    match plan {
        Some(p) => map.insert(ai.to_string(), json!(p)),
        None => map.remove(ai),
    };
    s.set(PLANS_KEY, &Value::Object(map).to_string());
}

/// The AIs whose tab shows (rule 1469): found and not hidden, in the strip's order; Claude alone when none is left.
pub fn shown_ais(found: &[String], hidden: &[String]) -> Vec<&'static str> {
    let shown: Vec<&'static str> = AIS
        .into_iter()
        .filter(|a| found.iter().any(|f| f == a) && !hidden.iter().any(|h| h == a))
        .collect();
    if shown.is_empty() {
        vec!["claude"]
    } else {
        shown
    }
}

/// Shows or hides one AI's tab. Hiding the last tab shown is refused (false); so is an id that is no AI.
pub fn set_ai_shown(s: &PrefStore, ai: &str, on: bool) -> bool {
    if !AIS.contains(&ai) {
        return false;
    }
    let found = found_ais(s).unwrap_or_else(|| AIS.iter().map(|a| a.to_string()).collect());
    let mut hidden = hidden_ais(s);
    if !on && shown_ais(&found, &hidden) == [ai] {
        return false;
    }
    hidden.retain(|h| h != ai);
    if !on {
        hidden.push(ai.to_string());
    }
    set_hidden_ais(s, &hidden);
    true
}
/// The Performance section before anybody chose: CPU, RAM and GPU ticked. CPU temp is listed but not ticked (it shows
/// only where a hardware monitor reads it, rule 1460; Max, 2026-12-05). An item a machine cannot read is left out by
/// the window; one this list does not name yet joins at the end.
pub const PERF_ITEMS: [&str; 12] = [
    "pc.cpu",
    "pc.cores",
    "pc.ram",
    "pc.gpu",
    "pc.vram",
    "pc.gpu_temp",
    "pc.cpu_temp",
    "pc.disk",
    "pc.disk_io",
    "pc.net",
    "pc.battery",
    "pc.uptime",
];
pub const PERF_ON: [&str; 3] = ["pc.cpu", "pc.ram", "pc.gpu"];

/// How a section draws its items on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionStyle {
    /// A row per item: label, 20 ticks, value.
    Bars,
    /// Half dials, three to a row.
    Dials,
}

impl SectionStyle {
    fn key(self) -> &'static str {
        match self {
            SectionStyle::Bars => "bars",
            SectionStyle::Dials => "dials",
        }
    }

    fn from_key(s: &str) -> Option<Self> {
        match s {
            "bars" | "ticks" => Some(SectionStyle::Bars),
            "dials" => Some(SectionStyle::Dials),
            _ => None,
        }
    }
}

/// One section of the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickSection {
    pub id: String,
    pub style: SectionStyle,
    /// Its items in the popover's (and the card's) order, ticked or not; unknown ids kept where they are.
    pub items: Vec<String>,
    /// The ticked ones (a subset of `items`).
    pub on: Vec<String>,
}

impl QuickSection {
    pub fn is_on(&self, id: &str) -> bool {
        self.on.iter().any(|o| o == id)
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

/// The sections before anybody chose: usage (Bars) above Performance (Dials).
pub fn default_sections() -> Vec<QuickSection> {
    vec![
        QuickSection {
            id: USAGE.into(),
            style: SectionStyle::Bars,
            items: strings(&USAGE_ITEMS),
            on: strings(&USAGE_ON),
        },
        QuickSection {
            id: PERF.into(),
            style: SectionStyle::Dials,
            items: strings(&PERF_ITEMS),
            on: strings(&PERF_ON),
        },
    ]
}

/// The section an item id belongs to by its prefix: `pc.` is Performance; `ai.` (and anything else) the usage
/// section, which every AI shares.
pub fn section_of(id: &str) -> &'static str {
    if id.starts_with("pc.") { PERF } else { USAGE }
}

pub fn quickview_on(s: &PrefStore) -> bool {
    bool_pref_get(s, ON_KEY, true)
}

pub fn set_quickview_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, ON_KEY, on);
}

/// The switch can be changed only with vertical tabs: the quick view lives in the sidebar.
pub fn quickview_switch_open(s: &PrefStore) -> bool {
    tab_layout(s) == TabLayout::Vertical
}

/// The ids of a JSON array, blanks, repeats and retired ids dropped; anything else in it is skipped.
fn id_list(v: Option<&Value>) -> Vec<String> {
    let mut out = id_list_with_retired(v);
    out.retain(|id| !retired(id));
    out
}

/// [`id_list`] with the retired ids still in, so [`add_new_items`] can put a new item where a retired one was.
fn id_list_with_retired(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in v
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(current_id)
    {
        if !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    }
    out
}

/// The sections as stored, or `None` when the text is not a list of sections. A section with no id, or a repeated
/// one, is dropped; a style that is not known reads Bars; a ticked id missing from the items joins them at the end.
fn parse(raw: &str) -> Option<Vec<QuickSection>> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let mut out: Vec<QuickSection> = Vec::new();
    for s in v.as_array()? {
        let Some(id) = s.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() || out.iter().any(|o| o.id == id) {
            continue;
        }
        let style = s
            .get("style")
            .and_then(Value::as_str)
            .and_then(SectionStyle::from_key)
            .unwrap_or(SectionStyle::Bars);
        let mut items = id_list_with_retired(s.get("items"));
        let on = id_list(s.get("on"));
        for o in &on {
            if !items.contains(o) {
                items.push(o.clone());
            }
        }
        let mut sec = QuickSection {
            id: id.to_string(),
            style,
            items,
            on,
        };
        add_new_items(&mut sec);
        sec.items.retain(|i| !retired(i));
        out.push(sec);
    }
    Some(out)
}

/// The two known sections are always there (a missing one joins with its defaults at the end); unknown sections are
/// kept where they are.
fn complete(mut list: Vec<QuickSection>) -> Vec<QuickSection> {
    for d in default_sections() {
        if !list.iter().any(|s| s.id == d.id) {
            list.push(d);
        }
    }
    list
}

/// v1's prefs as sections: the ticked items keep their order at the head of their own section (the rest of the
/// defaults after them), the old look goes to both sections, and the section of the first ticked item comes first.
/// Unknown ids stay, ticked, in the section their prefix names. With no items stored (v1's defaults, never chosen)
/// v2's defaults are used, with the old look if one was stored.
pub fn migrate(items: Option<&str>, look: Option<&str>) -> Vec<QuickSection> {
    let mut out = default_sections();
    if let Some(style) = look.and_then(|l| SectionStyle::from_key(l.trim())) {
        for s in &mut out {
            s.style = style;
        }
    }
    let Some(raw) = items else {
        return out;
    };
    let mut ticked: Vec<String> = Vec::new();
    for id in raw
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty() && !retired(id))
        .map(current_id)
    {
        if !ticked.iter().any(|o| o == id) {
            ticked.push(id.to_string());
        }
    }
    for s in &mut out {
        let mine: Vec<String> = ticked
            .iter()
            .filter(|id| section_of(id) == s.id)
            .cloned()
            .collect();
        let mut order = mine.clone();
        for d in &s.items {
            if !order.contains(d) {
                order.push(d.clone());
            }
        }
        s.items = order;
        s.on = mine;
        // v1 never offered the new items: they are on as for anybody new.
        for (id, _) in ADDED_ON {
            if s.id == USAGE && !s.on.iter().any(|o| o == id) {
                s.on.push(id.to_string());
            }
        }
    }
    if ticked.first().is_some_and(|id| section_of(id) == PERF) {
        out.reverse();
    }
    out
}

/// The sections in force: v2's key when it reads, else v1's prefs migrated (or the defaults).
pub fn quickview_sections(s: &PrefStore) -> Vec<QuickSection> {
    if let Some(list) = s.get(SECTIONS_KEY).as_deref().and_then(parse) {
        return complete(list);
    }
    migrate(s.get(ITEMS_KEY).as_deref(), s.get(LOOK_KEY).as_deref())
}

pub fn set_quickview_sections(s: &PrefStore, list: &[QuickSection]) {
    let v: Vec<Value> = list
        .iter()
        .map(|q| {
            json!({
                "id": q.id,
                "style": q.style.key(),
                "items": q.items,
                "on": q.on,
            })
        })
        .collect();
    s.set(SECTIONS_KEY, &Value::Array(v).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_layout::set_tab_layout;

    /// Rule 1529: a plan is kept per AI, forgotten on `None`, and junk or an unknown AI is never kept or read.
    #[test]
    fn plans_are_kept_per_ai() {
        let s = PrefStore::memory();
        assert_eq!(remembered_plan(&s, AI_CLAUDE), None);
        remember_plan(&s, AI_CLAUDE, Some("Max 20x"));
        remember_plan(&s, AI_AGY, Some(" Google AI Pro "));
        assert_eq!(remembered_plan(&s, AI_CLAUDE).as_deref(), Some("Max 20x"));
        assert_eq!(
            remembered_plan(&s, AI_AGY).as_deref(),
            Some("Google AI Pro")
        );
        assert_eq!(remembered_plan(&s, AI_CODEX), None);
        remember_plan(&s, "other", Some("x"));
        remember_plan(&s, AI_CODEX, Some(&"x".repeat(PLAN_MAX + 1)));
        remember_plan(&s, AI_CODEX, Some("  "));
        assert_eq!(remembered_plan(&s, AI_CODEX), None);
        assert_eq!(remembered_plan(&s, "other"), None);
        remember_plan(&s, AI_AGY, None);
        assert_eq!(remembered_plan(&s, AI_AGY), None);
        assert_eq!(remembered_plan(&s, AI_CLAUDE).as_deref(), Some("Max 20x"));
        for junk in ["", "[]", "{", r#"{"claude":5}"#] {
            s.set(PLANS_KEY, junk);
            assert_eq!(remembered_plan(&s, AI_CLAUDE), None, "{junk}");
        }
    }

    #[test]
    fn the_defaults_are_on_usage_bars_above_performance_dials() {
        let s = PrefStore::memory();
        assert!(quickview_on(&s));
        let list = quickview_sections(&s);
        assert_eq!(list, default_sections());
        assert_eq!(list[0].id, USAGE);
        assert_eq!(list[0].style, SectionStyle::Bars);
        assert_eq!(
            list[0].items,
            vec![
                "ai.weekly",
                "ai.models",
                "ai.five_hour",
                "ai.account",
                "ai.credits",
                "ai.agents"
            ]
        );
        assert_eq!(list[0].on, vec!["ai.weekly", "ai.models", "ai.account"]);
        assert!(!list[0].is_on("ai.five_hour"), "5-hour is off");
        assert_eq!(list[1].id, PERF);
        assert_eq!(list[1].style, SectionStyle::Dials);
        assert_eq!(list[1].on, vec!["pc.cpu", "pc.ram", "pc.gpu"]);
        assert!(
            list[1].items.iter().any(|i| i == "pc.cpu_temp") && !list[1].is_on("pc.cpu_temp"),
            "CPU temp is listed, not ticked (rule 1460)"
        );
    }

    /// Rule 1414: the sections round-trip, unknown items and unknown sections kept where they are.
    #[test]
    fn sections_round_trip_with_unknown_ids_kept_in_place() {
        let s = PrefStore::memory();
        let list = vec![
            QuickSection {
                id: PERF.into(),
                style: SectionStyle::Bars,
                items: strings(&["pc.ram", "pc.future", "pc.cpu"]),
                on: strings(&["pc.future", "pc.cpu"]),
            },
            QuickSection {
                id: "plugins".into(),
                style: SectionStyle::Dials,
                items: strings(&["plugin.ci"]),
                on: strings(&["plugin.ci"]),
            },
            QuickSection {
                id: USAGE.into(),
                style: SectionStyle::Dials,
                items: strings(&["ai.weekly", "ai.account"]),
                on: vec![],
            },
        ];
        set_quickview_sections(&s, &list);
        assert_eq!(quickview_sections(&s), list);
    }

    /// Rule 1414: junk never crashes; it reads as the defaults (or v1's prefs), and a missing known section joins.
    #[test]
    fn junk_reads_as_the_defaults_and_a_missing_section_joins() {
        let s = PrefStore::memory();
        for junk in ["", "{", "42", "{\"id\":\"usage\"}", "null"] {
            s.set(SECTIONS_KEY, junk);
            assert_eq!(quickview_sections(&s), default_sections(), "{junk:?}");
        }
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"perf","style":"pie","items":["pc.cpu","pc.cpu",3,""],"on":["pc.ram"]},{"id":"perf"},{"style":"bars"}]"#,
        );
        let list = quickview_sections(&s);
        assert_eq!(list.len(), 2, "the repeat and the nameless one are dropped");
        assert_eq!(list[0].id, PERF);
        assert_eq!(
            list[0].style,
            SectionStyle::Bars,
            "an unknown style reads Bars"
        );
        assert_eq!(
            list[0].items,
            vec!["pc.cpu", "pc.ram"],
            "a ticked id joins the items"
        );
        assert_eq!(list[1], default_sections()[0], "usage joins at the end");
    }

    /// Rule 1414: v1's ticked items and look carry over: the items keep their order at the head of their section, the
    /// look goes to both, and the first ticked item's section comes first.
    #[test]
    fn v1_prefs_migrate_to_sections() {
        let s = PrefStore::memory();
        s.set(ITEMS_KEY, "pc.ram,claude.weekly,plugin.ci,claude.five_hour");
        s.set(LOOK_KEY, "dials");
        let list = quickview_sections(&s);
        assert_eq!(list[0].id, PERF, "RAM came first");
        assert_eq!(list[0].on, vec!["pc.ram"]);
        assert_eq!(
            list[0].items[..4],
            ["pc.ram", "pc.cpu", "pc.cores", "pc.gpu"]
        );
        assert_eq!(list[1].id, USAGE);
        assert_eq!(
            list[1].on,
            vec!["ai.weekly", "plugin.ci", "ai.five_hour", "ai.account"]
        );
        assert_eq!(
            list[1].items,
            vec![
                "ai.weekly",
                "plugin.ci",
                "ai.five_hour",
                "ai.models",
                "ai.account",
                "ai.credits",
                "ai.agents"
            ]
        );
        assert!(list.iter().all(|q| q.style == SectionStyle::Dials));
        // Only the look stored: v2's defaults in that look.
        let s = PrefStore::memory();
        s.set(LOOK_KEY, "ticks");
        let list = quickview_sections(&s);
        assert_eq!(list[1].style, SectionStyle::Bars);
        assert_eq!(list[0].on, default_sections()[0].on);
        // v2's key wins over v1's, and v1's keys are never rewritten.
        set_quickview_sections(&s, &default_sections());
        assert_eq!(s.get(LOOK_KEY).as_deref(), Some("ticks"));
        assert_eq!(quickview_sections(&s), default_sections());
    }

    /// Rule 1537: Account joins a stored list once, ticked, where Plan was (Plan is retired, rule 1555); an untick then
    /// stays.
    #[test]
    fn the_account_item_joins_a_stored_list_once_ticked() {
        let s = PrefStore::memory();
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","items":["ai.weekly","ai.plan","ai.agents"],"on":["ai.weekly"]},{"id":"perf","items":["pc.cpu"],"on":[]}]"#,
        );
        let list = quickview_sections(&s);
        assert_eq!(list[0].items, vec!["ai.weekly", "ai.account", "ai.agents"]);
        assert_eq!(list[0].on, vec!["ai.weekly", "ai.account"]);
        let mut next = list.clone();
        next[0].on.retain(|o| o != "ai.account");
        set_quickview_sections(&s, &next);
        let list = quickview_sections(&s);
        assert!(!list[0].is_on("ai.account"), "the untick stays");
        assert_eq!(list[0].items, vec!["ai.weekly", "ai.account", "ai.agents"]);
    }

    /// Rule 1555: the Plan item is gone. A stored list with it, ticked or not, loads fine and drops it silently; the
    /// rest keeps its order and ticks, and Account is not added twice.
    #[test]
    fn a_stored_plan_item_drops_silently() {
        let s = PrefStore::memory();
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","items":["ai.weekly","ai.plan","ai.account","ai.agents"],"on":["ai.weekly","ai.plan","ai.account"]},{"id":"perf","items":["pc.cpu"],"on":[]}]"#,
        );
        let list = quickview_sections(&s);
        assert_eq!(list[0].items, vec!["ai.weekly", "ai.account", "ai.agents"]);
        assert_eq!(list[0].on, vec!["ai.weekly", "ai.account"]);
        // Plan ticked but not listed: it does not join the items.
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","items":["ai.account"],"on":["ai.plan"]},{"id":"perf","items":["pc.cpu"],"on":[]}]"#,
        );
        let list = quickview_sections(&s);
        assert_eq!(list[0].items, vec!["ai.account"]);
        assert!(list[0].on.is_empty(), "an untick of Account stays");
    }

    /// Rule 1418: a stored `claude.context` (v2's key or v1's) drops silently: not kept as an unknown id, not ticked.
    #[test]
    fn a_stored_context_item_drops_silently() {
        let s = PrefStore::memory();
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","style":"bars","items":["claude.context","claude.weekly","claude.agents"],"on":["claude.context"]},{"id":"perf","style":"dials","items":["pc.cpu"],"on":["pc.cpu"]}]"#,
        );
        let list = quickview_sections(&s);
        // Rule 1537: a list from before the Account item gets it, ticked.
        assert_eq!(list[0].items, vec!["ai.weekly", "ai.agents", "ai.account"]);
        assert_eq!(
            list[0].on,
            vec!["ai.account"],
            "only the new Account item is ticked"
        );
        assert_eq!(list[1].on, vec!["pc.cpu"]);
        // The only ticked item anywhere: nothing is ticked at all.
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","items":["claude.weekly"],"on":["claude.context"]},{"id":"perf","items":["pc.cpu"],"on":[]}]"#,
        );
        let list = quickview_sections(&s);
        assert!(list[1].on.is_empty() && list[0].on == vec!["ai.account"]);
        assert!(list[0].items == vec!["ai.weekly", "ai.account"]);
        // v1's list.
        let s = PrefStore::memory();
        s.set(ITEMS_KEY, "claude.context,pc.cpu");
        let list = quickview_sections(&s);
        assert_eq!(list[0].id, PERF, "the first ticked item left is CPU");
        assert_eq!(list[1].on, vec!["ai.account"]);
        assert!(!list[1].items.iter().any(|i| i == "claude.context"));
    }

    /// Rule 1462: the ids before the provider tabs read as the shared ids, ticks and order kept.
    #[test]
    fn claude_ids_migrate_to_the_shared_ids() {
        let s = PrefStore::memory();
        s.set(
            SECTIONS_KEY,
            r#"[{"id":"usage","style":"dials","items":["claude.agents","claude.fable","claude.weekly","claude.five_hour"],"on":["claude.fable","claude.agents"]},{"id":"perf","items":["pc.cpu"],"on":[]}]"#,
        );
        let list = quickview_sections(&s);
        assert_eq!(
            list[0].items,
            vec![
                "ai.agents",
                "ai.models",
                "ai.weekly",
                "ai.five_hour",
                "ai.account"
            ]
        );
        assert_eq!(list[0].on, vec!["ai.models", "ai.agents", "ai.account"]);
        assert_eq!(list[0].style, SectionStyle::Dials);
        assert!(
            s.get(SECTIONS_KEY).unwrap().contains("claude.fable"),
            "not rewritten on read"
        );
        assert_eq!(current_id("pc.cpu"), "pc.cpu");
    }

    #[test]
    fn the_provider_and_hidden_ais_read_junk_as_none() {
        let s = PrefStore::memory();
        assert_eq!(quickview_provider(&s), None);
        set_quickview_provider(&s, "codex");
        assert_eq!(quickview_provider(&s).as_deref(), Some("codex"));
        set_quickview_provider(&s, "gemini");
        assert_eq!(
            quickview_provider(&s).as_deref(),
            Some("codex"),
            "not one of the AIs: not stored"
        );
        s.set(PROVIDER_KEY, "junk");
        assert_eq!(quickview_provider(&s), None);
        assert!(hidden_ais(&s).is_empty());
        set_hidden_ais(&s, &["agy".to_string(), "future".to_string()]);
        assert_eq!(
            hidden_ais(&s),
            vec!["agy", "future"],
            "unknown values are kept"
        );
        for junk in ["", "{", "5", "{\"a\":1}"] {
            s.set(HIDDEN_AIS_KEY, junk);
            assert!(hidden_ais(&s).is_empty(), "{junk}");
        }
    }

    #[test]
    fn the_switch_opens_only_with_vertical_tabs_and_keeps_its_value() {
        let s = PrefStore::memory();
        assert!(quickview_switch_open(&s));
        set_quickview_on(&s, false);
        set_tab_layout(&s, TabLayout::Horizontal);
        assert!(!quickview_switch_open(&s));
        assert!(
            !quickview_on(&s),
            "the layout never rewrites the stored choice"
        );
    }
}
