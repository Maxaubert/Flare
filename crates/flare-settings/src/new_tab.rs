//! The new-tab folder (Task 3): where the + button opens a tab. Key `flare.newtab.folder` (the folder a new
//! tab opens in; "" is the user's own folder). Also the recent folders' count and whether open folders are hidden
//! from the folder menu (rule 1470).
//!
//! There is no "ask where each time" mode any more (2026-10-27): the folder menu's "Choose a folder…" row took
//! its place. The old key `flare.newtab.mode` is no longer read, so a stored "ask" opens in the folder like
//! "folder" does; Settings' reset still clears it.

use crate::kv::{PrefStore, Subscription, on_any_change};

/// The retired mode key: kept only so the import and the row's reset know its name.
pub const MODE_KEY: &str = "flare.newtab.mode";
const FOLDER_KEY: &str = "flare.newtab.folder";

/// The folder a new tab opens in; "" means the user's own folder.
pub fn new_tab_folder(s: &PrefStore) -> String {
    s.get(FOLDER_KEY).unwrap_or_default()
}

/// Stores the folder a new tab opens in; "" goes back to the user's own folder.
pub fn set_new_tab_folder(s: &PrefStore, folder: &str) {
    s.set(FOLDER_KEY, folder);
}

/// Fires when the folder changes.
pub fn on_new_tab_change(s: &PrefStore, cb: impl Fn() + Send + Sync + 'static) -> Subscription {
    on_any_change(s, &[FOLDER_KEY], cb)
}

/// How many recent folders the folder menu and the start screen list (rule 1470, Max 2026-12-05: "maybe 30 folders
/// with 5 as default"). Key `flare.newtab.recentShown`, a whole number from [`RECENT_SHOWN_MIN`] to
/// [`RECENT_SHOWN_MAX`]; nothing stored, or junk, reads as [`RECENT_SHOWN_DEFAULT`].
const RECENT_SHOWN_KEY: &str = "flare.newtab.recentShown";
pub const RECENT_SHOWN_MIN: u32 = 1;
pub const RECENT_SHOWN_MAX: u32 = 30;
pub const RECENT_SHOWN_DEFAULT: u32 = 5;

/// Whether the folder menu leaves out the folders that already have a tab (rule 1470, off by default: "so that u
/// still see folders in that list even if they are open as tabs"). Key `flare.newtab.hideOpen`, "1" is on.
const HIDE_OPEN_KEY: &str = "flare.newtab.hideOpen";

/// The count shown, clamped to 1..=30.
pub fn recent_shown(s: &PrefStore) -> u32 {
    s.get(RECENT_SHOWN_KEY)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(RECENT_SHOWN_DEFAULT, |n| {
            n.clamp(RECENT_SHOWN_MIN, RECENT_SHOWN_MAX)
        })
}

/// Stores the count shown, clamped to 1..=30.
pub fn set_recent_shown(s: &PrefStore, n: u32) {
    let n = n.clamp(RECENT_SHOWN_MIN, RECENT_SHOWN_MAX);
    s.set(RECENT_SHOWN_KEY, &n.to_string());
}

/// What the count field's typed text means: a whole number, clamped to 1..=30 (a huge one is 30, zero or a negative
/// one is 1). Anything else is `None`, and the field goes back to the count in force.
pub fn parse_recent_shown(text: &str) -> Option<u32> {
    let t = text.trim();
    let (neg, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if neg {
        return Some(RECENT_SHOWN_MIN);
    }
    let n = digits.parse::<u64>().unwrap_or(u64::MAX);
    Some(n.clamp(u64::from(RECENT_SHOWN_MIN), u64::from(RECENT_SHOWN_MAX)) as u32)
}

/// Whether open folders are left out of the folder menu; off unless "1" is stored.
pub fn hide_open_folders(s: &PrefStore) -> bool {
    s.get(HIDE_OPEN_KEY).as_deref() == Some("1")
}

pub fn set_hide_open_folders(s: &PrefStore, on: bool) {
    s.set(HIDE_OPEN_KEY, if on { "1" } else { "0" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_is_five_until_set_and_stays_in_one_to_thirty() {
        let s = PrefStore::memory();
        assert_eq!(recent_shown(&s), 5);
        set_recent_shown(&s, 12);
        assert_eq!(recent_shown(&s), 12);
        set_recent_shown(&s, 0);
        assert_eq!(recent_shown(&s), 1);
        set_recent_shown(&s, 31);
        assert_eq!(recent_shown(&s), 30);
        // Junk and an out-of-range number written by hand read as the default or the nearest end.
        s.set(RECENT_SHOWN_KEY, "x");
        assert_eq!(recent_shown(&s), 5);
        s.set(RECENT_SHOWN_KEY, "400");
        assert_eq!(recent_shown(&s), 30);
        s.set(RECENT_SHOWN_KEY, "0");
        assert_eq!(recent_shown(&s), 1);
    }

    #[test]
    fn typed_counts_are_clamped_and_words_are_refused() {
        assert_eq!(parse_recent_shown("7"), Some(7));
        assert_eq!(parse_recent_shown(" 30 "), Some(30));
        assert_eq!(parse_recent_shown("+3"), Some(3));
        assert_eq!(parse_recent_shown("31"), Some(30));
        assert_eq!(parse_recent_shown("99999999999999999999999"), Some(30));
        assert_eq!(parse_recent_shown("0"), Some(1));
        assert_eq!(parse_recent_shown("-4"), Some(1));
        for junk in ["", " ", "abc", "5a", "1.5", "-", "+", "five"] {
            assert_eq!(parse_recent_shown(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn open_folders_are_shown_until_hiding_is_switched_on() {
        let s = PrefStore::memory();
        assert!(!hide_open_folders(&s));
        set_hide_open_folders(&s, true);
        assert!(hide_open_folders(&s));
        set_hide_open_folders(&s, false);
        assert!(!hide_open_folders(&s));
        s.set(HIDE_OPEN_KEY, "x");
        assert!(!hide_open_folders(&s));
    }

    #[test]
    fn new_tab_defaults_to_the_users_folder() {
        let s = PrefStore::memory();
        assert_eq!(new_tab_folder(&s), "");
    }

    #[test]
    fn new_tab_clearing_the_folder_reads_the_users_own() {
        let s = PrefStore::memory();
        set_new_tab_folder(&s, "D:/work");
        assert_eq!(new_tab_folder(&s), "D:/work");
        set_new_tab_folder(&s, "");
        assert_eq!(new_tab_folder(&s), "");
    }

    #[test]
    fn a_stored_ask_mode_keeps_the_folder() {
        // A profile from before 2026-10-27 may still say "ask": the folder is what counts.
        let s = PrefStore::memory();
        s.set(MODE_KEY, "ask");
        set_new_tab_folder(&s, "D:/work");
        assert_eq!(new_tab_folder(&s), "D:/work");
    }
}
