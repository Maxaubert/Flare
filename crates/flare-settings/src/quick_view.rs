//! The sidebar quick view's settings (issue #354, rules 1403 to 1407): the switch in Settings > Agents > Claude
//! Code, the items the card shows (in their order) and its look.
//!
//! The items are a comma-separated list of ids. An id this Flare does not know is kept as it is, so a newer or an
//! older Flare does not lose a choice; the window skips it when it draws.

use crate::kv::{EnumPref, PrefStore, bool_pref_get, bool_pref_set};
use crate::tab_layout::{TabLayout, tab_layout};

/// "Usage in the sidebar": on until somebody switches it off.
pub const ON_KEY: &str = "flare.quickview.on";
/// "Read limits from your Claude account" (rules 1408 to 1411): off until somebody switches it on.
pub const API_KEY: &str = "flare.quickview.api";
/// The ticked items, in the order the card shows them.
pub const ITEMS_KEY: &str = "flare.quickview.items";
/// The items before anybody chose: the two limits and the front tab's context.
pub const DEFAULT_ITEMS: [&str; 3] = ["claude.five_hour", "claude.weekly", "claude.context"];

const LOOK: EnumPref = EnumPref {
    key: "flare.quickview.look",
    allowed: &["ticks", "dials"],
    fallback: "ticks",
};

/// How the card draws its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickLook {
    /// A row per item: label, 20 ticks, value.
    Ticks,
    /// Up to three half dials side by side.
    Dials,
}

pub fn quickview_on(s: &PrefStore) -> bool {
    bool_pref_get(s, ON_KEY, true)
}

pub fn set_quickview_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, ON_KEY, on);
}

/// Whether the quick view reads the limits from the Claude account too. Off by default: it sends Claude Code's login
/// to Anthropic, so only somebody who asked for it gets it (rule 1408).
pub fn quickview_api(s: &PrefStore) -> bool {
    bool_pref_get(s, API_KEY, false)
}

pub fn set_quickview_api(s: &PrefStore, on: bool) {
    bool_pref_set(s, API_KEY, on);
}

/// The account switch can be changed only while the quick view itself can show: its switch on, with vertical tabs.
pub fn quickview_api_open(s: &PrefStore) -> bool {
    quickview_switch_open(s) && quickview_on(s)
}

/// The switch can be changed only with vertical tabs: the quick view lives in the sidebar.
pub fn quickview_switch_open(s: &PrefStore) -> bool {
    tab_layout(s) == TabLayout::Vertical
}

/// The stored ids, unknown ones included, in order; the defaults until anything is stored. Blanks and repeats are
/// dropped.
pub fn quickview_items(s: &PrefStore) -> Vec<String> {
    let Some(raw) = s.get(ITEMS_KEY) else {
        return DEFAULT_ITEMS.iter().map(|s| (*s).to_string()).collect();
    };
    let mut out: Vec<String> = Vec::new();
    for id in raw.split(',').map(str::trim).filter(|id| !id.is_empty()) {
        if !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    }
    out
}

pub fn set_quickview_items(s: &PrefStore, ids: &[String]) {
    s.set(ITEMS_KEY, &ids.join(","));
}

pub fn quickview_look(s: &PrefStore) -> QuickLook {
    match LOOK.get(s) {
        "dials" => QuickLook::Dials,
        _ => QuickLook::Ticks,
    }
}

pub fn set_quickview_look(s: &PrefStore, look: QuickLook) {
    LOOK.set(
        s,
        match look {
            QuickLook::Ticks => "ticks",
            QuickLook::Dials => "dials",
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_layout::set_tab_layout;

    #[test]
    fn the_defaults_are_on_three_items_and_ticks() {
        let s = PrefStore::memory();
        assert!(quickview_on(&s));
        assert_eq!(
            quickview_items(&s),
            vec!["claude.five_hour", "claude.weekly", "claude.context"]
        );
        assert_eq!(quickview_look(&s), QuickLook::Ticks);
        assert!(!quickview_api(&s), "the account source is off by default");
    }

    #[test]
    fn the_account_switch_opens_only_while_the_quick_view_can_show() {
        let s = PrefStore::memory();
        assert!(quickview_api_open(&s));
        set_quickview_api(&s, true);
        assert!(quickview_api(&s));
        set_quickview_on(&s, false);
        assert!(!quickview_api_open(&s));
        set_quickview_on(&s, true);
        set_tab_layout(&s, TabLayout::Horizontal);
        assert!(!quickview_api_open(&s));
        assert!(quickview_api(&s), "the stored choice is kept");
    }

    #[test]
    fn items_round_trip_with_unknown_ids_kept_in_place() {
        let s = PrefStore::memory();
        let ids: Vec<String> = ["pc.ram", "plugin.ci", "claude.weekly"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        set_quickview_items(&s, &ids);
        assert_eq!(
            s.get(ITEMS_KEY).as_deref(),
            Some("pc.ram,plugin.ci,claude.weekly")
        );
        assert_eq!(quickview_items(&s), ids);
        // Blanks and repeats from a hand edit are dropped.
        s.set(ITEMS_KEY, " pc.ram,,pc.ram , claude.weekly");
        assert_eq!(quickview_items(&s), vec!["pc.ram", "claude.weekly"]);
    }

    #[test]
    fn the_look_is_ticks_or_dials_and_junk_reads_ticks() {
        let s = PrefStore::memory();
        set_quickview_look(&s, QuickLook::Dials);
        assert_eq!(quickview_look(&s), QuickLook::Dials);
        s.set("flare.quickview.look", "pie");
        assert_eq!(quickview_look(&s), QuickLook::Ticks);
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
