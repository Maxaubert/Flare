//! The chat of an agent's tab (docs/surfaces/chat-page.md): whether this Flare offers it, and what a new agent tab opens
//! in. Only a build with the `chat` feature shows the rows, and only its code reads the values.

use crate::kv::{PrefStore, bool_pref_get, bool_pref_set};
use crate::recent_roots::{read_list, write_list};

const CHAT_ON: &str = "flare.chat.on";
const NEW_TABS: &str = "flare.chat.newTabs";
const FOLDERS: &str = "flare.chat.folders";
/// The folders kept of [`trust_folder`]; the oldest goes first, and is asked about again.
const FOLDERS_MAX: usize = 500;
/// A line for each session: its id and its mode, the newest last.
const MODES: &str = "flare.chat.modes";
const MODES_MAX: usize = 500;
/// The mode that asks nothing is not among them: it is on again only when the person's own settings or a click say so.
const KEPT_MODES: [&str; 5] = ["default", "acceptEdits", "plan", "auto", "dontAsk"];

/// Whether the Chat rows are drawn: a build with the chat in it.
pub const fn rows_drawn() -> bool {
    cfg!(feature = "chat")
}

/// "Chat": off unless stored on.
pub fn chat_on(s: &PrefStore) -> bool {
    bool_pref_get(s, CHAT_ON, false)
}

pub fn set_chat_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, CHAT_ON, on);
}

/// What a new agent tab opens in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewAgentTab {
    #[default]
    Terminal,
    Chat,
}

impl NewAgentTab {
    pub const fn word(self) -> &'static str {
        match self {
            NewAgentTab::Terminal => "terminal",
            NewAgentTab::Chat => "chat",
        }
    }
}

/// The stored choice, for its row. Anything but "chat" is Terminal.
pub fn new_agent_tab_choice(s: &PrefStore) -> NewAgentTab {
    match s.get(NEW_TABS).as_deref() {
        Some("chat") => NewAgentTab::Chat,
        _ => NewAgentTab::Terminal,
    }
}

/// What a new agent tab opens in now: the choice counts only while Chat is on.
pub fn new_agent_tab(s: &PrefStore) -> NewAgentTab {
    if chat_on(s) {
        new_agent_tab_choice(s)
    } else {
        NewAgentTab::Terminal
    }
}

/// Stores the row's word; another word is not stored.
pub fn set_new_agent_tab_word(s: &PrefStore, word: &str) {
    if [NewAgentTab::Terminal, NewAgentTab::Chat]
        .iter()
        .any(|v| v.word() == word)
    {
        s.set(NEW_TABS, word);
    }
}

/// One folder, however it is written: the slashes one way, none at the end, and on Windows no difference between big and
/// small letters.
pub fn folder_key(folder: &str) -> String {
    let f = if cfg!(windows) {
        folder.replace('\\', "/").to_lowercase()
    } else {
        folder.to_string()
    };
    match f.trim_end_matches('/') {
        "" => f,
        t => t.to_string(),
    }
}

/// The person said yes to a chat in this very folder. A folder under it, or over it, is another one.
pub fn folder_trusted(s: &PrefStore, folder: &str) -> bool {
    let key = folder_key(folder);
    !key.is_empty() && read_list(s, FOLDERS).contains(&key)
}

/// Keeps the person's yes for `folder`.
pub fn trust_folder(s: &PrefStore, folder: &str) {
    let key = folder_key(folder);
    let mut all = read_list(s, FOLDERS);
    if key.is_empty() || all.contains(&key) {
        return;
    }
    all.push(key);
    let more = all.len().saturating_sub(FOLDERS_MAX);
    write_list(s, FOLDERS, &all[more..]);
}

/// The mode that the chat with this session had last, by Claude's own name for it. None: not known, or nothing that is
/// kept.
pub fn chat_mode(s: &PrefStore, session: &str) -> Option<String> {
    let all = read_list(s, MODES);
    let of = all.iter().filter_map(|l| l.split_once(' '));
    let mut of = of.filter(|(id, m)| *id == session && KEPT_MODES.contains(m));
    of.next().map(|(_, m)| m.to_string())
}

/// Keeps it, so that a session that is opened again never asks for less than before.
pub fn keep_chat_mode(s: &PrefStore, session: &str, mode: &str) {
    if session.is_empty() || session.contains(' ') {
        return;
    }
    let mut all = read_list(s, MODES);
    all.retain(|l| l.split_once(' ').is_none_or(|(id, _)| id != session));
    if KEPT_MODES.contains(&mode) {
        all.push(format!("{session} {mode}"));
    }
    let more = all.len().saturating_sub(MODES_MAX);
    write_list(s, MODES, &all[more..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_counts_for_that_folder_alone() {
        let s = PrefStore::memory();
        let (one, same, under, over) = if cfg!(windows) {
            (
                "C:\\work\\App",
                "c:/Work/app/",
                "C:\\work\\App\\lib",
                "C:\\work",
            )
        } else {
            ("/work/app", "/work/app/", "/work/app/lib", "/work")
        };
        assert!(!folder_trusted(&s, one));
        trust_folder(&s, one);
        assert!(folder_trusted(&s, one) && folder_trusted(&s, same));
        assert!(!folder_trusted(&s, under) && !folder_trusted(&s, over));
        trust_folder(&s, same);
        assert_eq!(read_list(&s, FOLDERS).len(), 1);
        // No folder at all is never one.
        trust_folder(&s, "");
        assert!(!folder_trusted(&s, ""));
        assert_ne!(folder_key("/"), "");
        // The list stays small, and the newest stay in it.
        for n in 0..FOLDERS_MAX {
            trust_folder(&s, &format!("/f{n}"));
        }
        assert_eq!(read_list(&s, FOLDERS).len(), FOLDERS_MAX);
        assert!(!folder_trusted(&s, one) && folder_trusted(&s, "/f0"));
    }

    #[test]
    fn a_session_keeps_its_mode_but_never_the_one_that_asks_nothing() {
        let s = PrefStore::memory();
        assert_eq!(chat_mode(&s, "a"), None);
        keep_chat_mode(&s, "a", "plan");
        keep_chat_mode(&s, "b", "auto");
        keep_chat_mode(&s, "a", "default");
        assert_eq!(chat_mode(&s, "a").as_deref(), Some("default"));
        assert_eq!(chat_mode(&s, "b").as_deref(), Some("auto"));
        for m in ["bypassPermissions", "new"] {
            keep_chat_mode(&s, "b", "auto");
            keep_chat_mode(&s, "b", m);
            assert_eq!(chat_mode(&s, "b"), None, "{m}");
        }
        // Also not from a file that somebody changed.
        write_list(&s, MODES, &["b bypassPermissions".to_string()]);
        assert_eq!(chat_mode(&s, "b"), None);
        for n in 0..=MODES_MAX {
            keep_chat_mode(&s, &n.to_string(), "plan");
        }
        assert_eq!(read_list(&s, MODES).len(), MODES_MAX);
        assert_eq!(chat_mode(&s, "0"), None);
    }

    #[test]
    fn the_chat_is_off_and_new_tabs_are_terminals_until_chosen() {
        let s = PrefStore::memory();
        assert!(!chat_on(&s));
        assert_eq!(new_agent_tab(&s), NewAgentTab::Terminal);
        set_new_agent_tab_word(&s, "chat");
        assert_eq!(new_agent_tab_choice(&s), NewAgentTab::Chat);
        assert_eq!(new_agent_tab(&s), NewAgentTab::Terminal, "Chat is off");
        set_chat_on(&s, true);
        assert_eq!(new_agent_tab(&s), NewAgentTab::Chat);
        set_new_agent_tab_word(&s, "junk");
        assert_eq!(new_agent_tab(&s), NewAgentTab::Chat, "junk is not stored");
        s.set(NEW_TABS, "later");
        assert_eq!(new_agent_tab(&s), NewAgentTab::Terminal);
    }
}
