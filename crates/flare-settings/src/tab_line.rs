//! TabLine pref (issue #442): what a sidebar row shows under its name.
//! Key `flare.window.tabLine`; words `path`, `context`, `branch` and `hidden`; `path` until somebody chooses.

use crate::kv::{EnumPref, PrefStore};

const PREF: EnumPref = EnumPref {
    key: "flare.window.tabLine",
    allowed: &["path", "context", "branch", "hidden"],
    fallback: "path",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabLine {
    Path,
    Context,
    Branch,
    Hidden,
}

impl TabLine {
    pub fn word(self) -> &'static str {
        match self {
            TabLine::Path => "path",
            TabLine::Context => "context",
            TabLine::Branch => "branch",
            TabLine::Hidden => "hidden",
        }
    }
}

pub fn tab_line(s: &PrefStore) -> TabLine {
    match PREF.get(s) {
        "context" => TabLine::Context,
        "branch" => TabLine::Branch,
        "hidden" => TabLine::Hidden,
        _ => TabLine::Path,
    }
}

pub fn set_tab_line(s: &PrefStore, v: TabLine) {
    PREF.set(s, v.word());
}

/// Stores a word as given, or the fallback when it is not one of the four.
pub fn set_tab_line_word(s: &PrefStore, word: &str) {
    PREF.set(s, word);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_line_is_the_path_until_chosen_and_each_choice_is_kept() {
        let s = PrefStore::memory();
        assert_eq!(tab_line(&s), TabLine::Path);
        for v in [
            TabLine::Context,
            TabLine::Branch,
            TabLine::Hidden,
            TabLine::Path,
        ] {
            set_tab_line(&s, v);
            assert_eq!(s.get("flare.window.tabLine").as_deref(), Some(v.word()));
            assert_eq!(tab_line(&s), v);
        }
    }

    #[test]
    fn an_unknown_second_line_reads_as_the_path_and_is_never_stored() {
        let s = PrefStore::memory();
        s.set("flare.window.tabLine", "model");
        assert_eq!(tab_line(&s), TabLine::Path);
        set_tab_line_word(&s, "cost");
        assert_eq!(s.get("flare.window.tabLine").as_deref(), Some("path"));
    }
}
