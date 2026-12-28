//! The settings sections, by id and heading, as Prism Terminal's core records them (M7 Task 9).
//! A section is drawn the same way everywhere; which page holds it is decided in `pages`.

/// The core's sections (`sectionIds.ts`): id and heading. `dictation` and `diagnostics`
/// have no heading; their page's own title says what they are.
pub const SECTIONS: &[(&str, &str)] = &[
    ("shell", "Shell"),
    ("text", "Text"),
    ("help", "Command help"),
    ("marks", "Tab marks"),
    ("claude", "Claude Code"),
    ("colours", "Mark colours"),
    ("dictation", ""),
    ("listening", "Listening"),
    ("words", "Your words"),
    ("while", "While dictating"),
    ("models", "Voice model"),
    ("gpu", "GPU acceleration"),
    ("anywhere", "From any app"),
    ("diagnostics", ""),
];

/// This app's own sections (`appOptions.ts`, `APP_SECTIONS`). `about` has no heading.
pub const APP_SECTIONS: &[(&str, &str)] = &[
    ("window", "Window"),
    // Rule 1532: the Git info switch and its tick list, on the Appearance page under Window.
    ("sidebar", "Sidebar"),
    // The Colours (2026-12-21: no themes): two cards on the Appearance page, under Sidebar.
    ("window-colours", "Window colours"),
    ("term-colours", "Terminal colours"),
    ("opening", "Opening terminals"),
    ("keys", "Keys"),
    ("links", "Links and previews"),
    // Rule 1819: what a sidebar row shows under its name, on the Tabs page after the marks.
    ("tab-line", "Sidebar rows"),
    // Git worktree tabs: the list of worktrees, last on the Tabs page.
    ("worktrees", "Worktrees"),
    // Surfaces stage 7: the notification switch, on the Agents page after the quick view.
    // Provider tabs (issue #354): the quick view's switch and its AIs, first on the Agents page.
    ("quickview", "Quick view"),
    // The chat of an agent's tab, after the quick view: only in a build that has it.
    ("chat", "Chat"),
    ("notify", "Notifications"),
    // The automatic messages (owner, 2026-12-25): what Flare may type into an agent by itself, after Notifications.
    ("agent-messages", "Automatic messages"),
    // Rule 296: the keep-awake switch, last on the Agents page but for the macOS Device panel.
    ("sleep", "Sleep"),
    // Device panel PR 4b (rule 1319): the shutdown at quit, last on the Agents page, macOS only.
    ("device", "Device panel"),
    // Machine pairing PR 2 (rule 1252): the Machines page's first section, the Computer sharing switch.
    ("this-computer", "This computer"),
    // Remote sessions PR 7: the Machines page's table (its rows are the machines this Flare links to).
    ("machines", "Linked machines"),
    // Accounts (rules 1533 to 1541): the Accounts page's one table.
    ("accounts", "Accounts"),
    ("about", ""),
];

/// The heading of a section, core or app. `None` for an id that is no section; an empty
/// heading (`dictation`, `diagnostics`, `about`) is `Some("")`.
pub fn section_title(id: &str) -> Option<&'static str> {
    SECTIONS
        .iter()
        .chain(APP_SECTIONS.iter())
        .find(|(key, _)| *key == id)
        .map(|(_, title)| *title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_titles_are_the_ts_record() {
        assert_eq!(
            SECTIONS,
            &[
                ("shell", "Shell"),
                ("text", "Text"),
                ("help", "Command help"),
                ("marks", "Tab marks"),
                ("claude", "Claude Code"),
                ("colours", "Mark colours"),
                ("dictation", ""),
                ("listening", "Listening"),
                ("words", "Your words"),
                ("while", "While dictating"),
                ("models", "Voice model"),
                ("gpu", "GPU acceleration"),
                ("anywhere", "From any app"),
                ("diagnostics", ""),
            ]
        );
        assert_eq!(section_title("dictation"), Some(""));
        assert_eq!(section_title("diagnostics"), Some(""));
        assert_eq!(section_title("help"), Some("Command help"));
        assert_eq!(section_title("window"), Some("Window"));
        assert_eq!(section_title("opening"), Some("Opening terminals"));
        assert_eq!(section_title("keys"), Some("Keys"));
        assert_eq!(section_title("about"), Some(""));
        assert_eq!(section_title("nope"), None);
    }

    #[test]
    fn section_ids_are_unique() {
        let mut ids: Vec<&str> = SECTIONS
            .iter()
            .chain(APP_SECTIONS.iter())
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
    }
}
