//! Whether this Flare has the chat of an agent's tab at all (docs/surfaces/chat-page.md): the build switch, then the
//! setting. A build without it never reads the setting.

use flare_settings::kv::PrefStore;

/// Whether a tab may be a chat now. False: every tab is a terminal, also one saved as a chat.
pub fn chat_usable(prefs: &PrefStore) -> bool {
    #[cfg(any(test, feature = "chat"))]
    {
        flare_settings::chat_prefs::chat_on(prefs)
    }
    #[cfg(not(any(test, feature = "chat")))]
    {
        let _ = prefs;
        false
    }
}
