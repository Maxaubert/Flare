//! The chat of an agent's tab (docs/surfaces/chat-page.md): whether this Flare offers it, and what a new agent tab opens
//! in. Only a build with the `chat` feature shows the rows, and only its code reads the values.

use crate::kv::{PrefStore, bool_pref_get, bool_pref_set};

const CHAT_ON: &str = "flare.chat.on";
const NEW_TABS: &str = "flare.chat.newTabs";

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

#[cfg(test)]
mod tests {
    use super::*;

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
