//! Sidebar prefs (Task 3): the tab sidebar's mode (open or collapsed) and its width in logical pixels.
//! Keys `flare.window.sidebar` ("open" | "collapsed", fallback open) and `flare.window.sidebarWidth`
//! (a number, clamped to 150..=420, whole; junk reads the initial 220). The Git info switch and its tick list
//! (rule 1532): `flare.sidebar.git` (off unless "1") and one key a tick (on unless "0").

use crate::kv::{PrefStore, Subscription, bool_pref_get, bool_pref_set, on_any_change};

const MODE_KEY: &str = "flare.window.sidebar";
const WIDTH_KEY: &str = "flare.window.sidebarWidth";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Open,
    Collapsed,
}

pub struct SidebarWidth {
    pub initial: i32,
    pub min: i32,
    pub max: i32,
}

pub const SIDEBAR_WIDTH: SidebarWidth = SidebarWidth {
    initial: 220,
    min: 150,
    max: 420,
};

/// "collapsed" is collapsed; anything else (unset, unknown) is open.
pub fn valid_sidebar_mode(v: Option<&str>) -> SidebarMode {
    match v {
        Some("collapsed") => SidebarMode::Collapsed,
        _ => SidebarMode::Open,
    }
}

/// A number, clamped and rounded; anything that is not a number reads the initial width.
pub fn valid_sidebar_width(v: Option<&str>) -> i32 {
    match v.map(|s| s.trim().parse::<f64>()) {
        Some(Ok(n)) => valid_sidebar_width_num(n),
        _ => SIDEBAR_WIDTH.initial,
    }
}

/// NaN reads the initial width; any other number is clamped to the range and rounded to whole pixels.
pub fn valid_sidebar_width_num(n: f64) -> i32 {
    if n.is_nan() {
        return SIDEBAR_WIDTH.initial;
    }
    n.clamp(f64::from(SIDEBAR_WIDTH.min), f64::from(SIDEBAR_WIDTH.max))
        .round() as i32
}

pub fn sidebar_mode(s: &PrefStore) -> SidebarMode {
    valid_sidebar_mode(s.get(MODE_KEY).as_deref())
}

pub fn set_sidebar_mode_stored(s: &PrefStore, m: SidebarMode) {
    let word = match m {
        SidebarMode::Open => "open",
        SidebarMode::Collapsed => "collapsed",
    };
    s.set(MODE_KEY, word);
}

pub fn sidebar_width(s: &PrefStore) -> i32 {
    valid_sidebar_width(s.get(WIDTH_KEY).as_deref())
}

pub fn set_sidebar_width(s: &PrefStore, px: f64) {
    s.set(WIDTH_KEY, &valid_sidebar_width_num(px).to_string());
}

/// The Git info switch: small marks next to each session's name. Off by default (owner, 2026-12-12).
pub const GIT_KEY: &str = "flare.sidebar.git";

/// The tick list under the switch: (row id, key, label). All ticked by default.
pub const GIT_TICKS: [(&str, &str, &str); 5] = [
    ("git-push", "flare.sidebar.git.push", "Commits to push"),
    ("git-pull", "flare.sidebar.git.pull", "Commits to pull"),
    ("git-pr", "flare.sidebar.git.pr", "Open PR number"),
    (
        "git-fail",
        "flare.sidebar.git.fail",
        "CI failed (PR number in red)",
    ),
    (
        "git-merged",
        "flare.sidebar.git.merged",
        "PR merged (PR number in purple)",
    ),
];

pub fn git_on(s: &PrefStore) -> bool {
    bool_pref_get(s, GIT_KEY, false)
}

pub fn set_git_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, GIT_KEY, on);
}

/// Whether the tick with this row id is on (an unknown id is off).
pub fn git_tick(s: &PrefStore, id: &str) -> bool {
    GIT_TICKS
        .iter()
        .find(|(i, _, _)| *i == id)
        .is_some_and(|(_, k, _)| bool_pref_get(s, k, true))
}

/// Sets the tick with this row id; false for an id that is no tick.
pub fn set_git_tick(s: &PrefStore, id: &str, on: bool) -> bool {
    match GIT_TICKS.iter().find(|(i, _, _)| *i == id) {
        Some((_, k, _)) => {
            bool_pref_set(s, k, on);
            true
        }
        None => false,
    }
}

/// Whether the choices in force need GitHub: Git info on, and a tick that shows a pull request.
pub fn git_asks_github(s: &PrefStore) -> bool {
    git_on(s)
        && ["git-pr", "git-fail", "git-merged"]
            .iter()
            .any(|id| git_tick(s, id))
}

/// Why pull request marks are missing: the GitHub CLI (`gh`) that reads them is of no use now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhTrouble {
    NotFound,
    SignedOut,
}

impl GhTrouble {
    /// The reason in the Sidebar card, with what helps.
    pub fn line(self) -> &'static str {
        match self {
            Self::NotFound => "GitHub CLI not found. PR marks need it.",
            Self::SignedOut => "GitHub CLI signed out. Run gh auth login.",
        }
    }
}

pub fn toggle_sidebar_mode(s: &PrefStore) {
    let next = match sidebar_mode(s) {
        SidebarMode::Open => SidebarMode::Collapsed,
        SidebarMode::Collapsed => SidebarMode::Open,
    };
    set_sidebar_mode_stored(s, next);
}

/// The computers whose tabs are folded in the sidebar (2026-12-26): a JSON array of machine ids, "" for this computer.
const FOLDED_KEY: &str = "flare.sidebar.folded";

pub fn folded_computers(s: &PrefStore) -> Vec<String> {
    s.get(FOLDED_KEY)
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

/// Folds or opens a computer's tabs. A computer with no tabs now keeps its fold for the next time.
pub fn set_computer_folded(s: &PrefStore, id: &str, folded: bool) {
    let mut list = folded_computers(s);
    if list.iter().any(|m| m == id) == folded {
        return;
    }
    if folded {
        list.push(id.to_string());
    } else {
        list.retain(|m| m != id);
    }
    s.set(
        FOLDED_KEY,
        &serde_json::to_string(&list).unwrap_or_default(),
    );
}

/// This computer's name and icon in Flare (2026-12-26), as typed and picked in its header's menu; "" for its own. A
/// linked machine's are in `machines.json`.
const HERE_NAME_KEY: &str = "flare.computer.name";
const HERE_ICON_KEY: &str = "flare.computer.icon";

pub fn here_name(s: &PrefStore) -> String {
    s.get(HERE_NAME_KEY).unwrap_or_default().trim().to_string()
}

pub fn set_here_name(s: &PrefStore, name: &str) {
    s.set(HERE_NAME_KEY, name.trim());
}

pub fn here_icon(s: &PrefStore) -> String {
    s.get(HERE_ICON_KEY).unwrap_or_default()
}

pub fn set_here_icon(s: &PrefStore, word: &str) {
    s.set(HERE_ICON_KEY, word);
}

/// Fires for both the mode and the width.
pub fn on_sidebar_change(s: &PrefStore, cb: impl Fn() + Send + Sync + 'static) -> Subscription {
    on_any_change(s, &[MODE_KEY, WIDTH_KEY], cb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn sidebar_is_open_at_220_until_chosen() {
        let s = PrefStore::memory();
        assert_eq!(sidebar_mode(&s), SidebarMode::Open);
        assert_eq!(sidebar_width(&s), 220);
    }

    #[test]
    fn a_computers_fold_is_remembered() {
        let s = PrefStore::memory();
        assert!(folded_computers(&s).is_empty());
        set_computer_folded(&s, "mini", true);
        set_computer_folded(&s, "", true);
        set_computer_folded(&s, "mini", true);
        assert_eq!(folded_computers(&s), ["mini", ""]);
        set_computer_folded(&s, "mini", false);
        assert_eq!(folded_computers(&s), [""]);
        s.set(FOLDED_KEY, "junk");
        assert!(folded_computers(&s).is_empty());
    }

    #[test]
    fn this_computers_name_and_icon_are_remembered() {
        let s = PrefStore::memory();
        assert_eq!((here_name(&s), here_icon(&s)), Default::default());
        set_here_name(&s, " Desk ");
        set_here_icon(&s, "server");
        assert_eq!(
            (here_name(&s), here_icon(&s)),
            ("Desk".into(), "server".into())
        );
        set_here_name(&s, "");
        assert_eq!(here_name(&s), "");
    }

    #[test]
    fn sidebar_mode_is_remembered() {
        let s = PrefStore::memory();
        set_sidebar_mode_stored(&s, SidebarMode::Collapsed);
        assert_eq!(s.get("flare.window.sidebar"), Some("collapsed".to_string()));
        assert_eq!(sidebar_mode(&s), SidebarMode::Collapsed);
        set_sidebar_mode_stored(&s, SidebarMode::Open);
        assert_eq!(sidebar_mode(&s), SidebarMode::Open);
    }

    #[test]
    fn sidebar_unknown_mode_is_open() {
        assert_eq!(valid_sidebar_mode(Some("floating")), SidebarMode::Open);
        assert_eq!(valid_sidebar_mode(None), SidebarMode::Open);
    }

    #[test]
    fn sidebar_width_is_clamped_whole_and_junk_is_220() {
        let s = PrefStore::memory();
        set_sidebar_width(&s, 260.6);
        assert_eq!(sidebar_width(&s), 261);
        set_sidebar_width(&s, 5.0);
        assert_eq!(sidebar_width(&s), 150);
        set_sidebar_width(&s, 9999.0);
        assert_eq!(sidebar_width(&s), 420);
        s.set("flare.window.sidebarWidth", "wide");
        assert_eq!(sidebar_width(&s), 220);
        assert_eq!(valid_sidebar_width(Some("")), 220);
        assert_eq!(valid_sidebar_width(None), 220);
        assert_eq!(valid_sidebar_width(Some("300")), 300);
        assert_eq!(valid_sidebar_width_num(f64::NAN), 220);
    }

    #[test]
    fn sidebar_listeners_hear_both_keys() {
        let s = PrefStore::memory();
        let hits = Arc::new(AtomicUsize::new(0));
        let h = Arc::clone(&hits);
        let sub = on_sidebar_change(&s, move || {
            h.fetch_add(1, Ordering::SeqCst);
        });
        set_sidebar_mode_stored(&s, SidebarMode::Collapsed);
        set_sidebar_width(&s, 300.0);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        sub.cancel();
        set_sidebar_mode_stored(&s, SidebarMode::Open);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn toggle_sidebar_mode_flips() {
        let s = PrefStore::memory();
        toggle_sidebar_mode(&s);
        assert_eq!(sidebar_mode(&s), SidebarMode::Collapsed);
        toggle_sidebar_mode(&s);
        assert_eq!(sidebar_mode(&s), SidebarMode::Open);
    }

    #[test]
    fn git_info_is_off_and_every_tick_on_until_chosen() {
        let s = PrefStore::memory();
        assert!(!git_on(&s));
        for (id, _, _) in GIT_TICKS {
            assert!(git_tick(&s, id), "{id}");
        }
        set_git_on(&s, true);
        assert!(git_on(&s));
        assert!(set_git_tick(&s, "git-pull", false));
        assert!(!git_tick(&s, "git-pull"));
        assert_eq!(s.get("flare.sidebar.git.pull").as_deref(), Some("0"));
        assert!(!set_git_tick(&s, "git-nope", true));
        assert!(!git_tick(&s, "git-nope"));
    }

    #[test]
    fn github_is_needed_only_with_git_info_and_a_pull_request_tick() {
        let s = PrefStore::memory();
        assert!(!git_asks_github(&s));
        set_git_on(&s, true);
        assert!(git_asks_github(&s));
        for id in ["git-pr", "git-fail"] {
            set_git_tick(&s, id, false);
        }
        assert!(git_asks_github(&s), "the merged tick is still on");
        set_git_tick(&s, "git-merged", false);
        assert!(!git_asks_github(&s));
    }
}
