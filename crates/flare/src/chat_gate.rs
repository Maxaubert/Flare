//! Whether this Flare has the chat of an agent's tab at all (docs/surfaces/chat-page.md): the build switch alone. What a
//! new tab opens in is a setting (`flare_settings::chat_prefs`), and a tab that is a chat stays one whatever that says.

/// Whether a tab may be a chat. False: every tab is a terminal, also one saved as a chat. A Mac's window cannot show a
/// chat yet; the tests run everywhere.
pub const fn chat_usable() -> bool {
    cfg!(any(test, all(feature = "chat", not(target_os = "macos"))))
}
