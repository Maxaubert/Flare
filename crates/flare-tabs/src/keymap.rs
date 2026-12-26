//! ChordId, CHORDS, chord_of, app_owns_key, key_label: the chord table (Task 10).
//! Port of Prism Terminal's keymap.ts: one table for the app's keys, read by the window filter
//! and by the terminal's "owns this key" check, so a chord never reaches the pty while the app
//! acts on it. Pure: what the chords depend on comes in through `KeyContext`.
//!
//! One table for both systems (macOS port phase 3): `KeyContext::os` says whose keys apply. On
//! Windows the app's chords are Ctrl chords; on macOS Cmd takes Ctrl's place (Cmd+T, Cmd+W, Cmd+,),
//! so every Ctrl+letter reaches the shell as a control character there. What stays Ctrl on both:
//! Ctrl+Tab (Mac apps step tabs with it too) and the agent guard's Ctrl+C and Ctrl+D, which guard
//! the shell's own keys. macOS adds Cmd+Shift+[ and ] for the tabs, Ctrl+Cmd+F for full screen and
//! the zoom keys (`MAC_ONLY`); Alt+Space (the Windows system menu) is Windows only.

use flare_term::keys::KeyEvent;
pub use flare_term::keys::KeyOs;

/// The app's chords, in the order the table is searched (PT's CHORDS order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChordId {
    Help,
    Fullscreen,
    NextTab,
    JumpTab,
    Settings,
    FindTab,
    Sidebar,
    NewTab,
    CloseTab,
    Find,
    AgentGuard,
    /// Alt+Space: the system menu of the frameless window.
    SystemMenu,
    /// Ctrl+Shift+P: shows or hides the tab's panel (Surfaces stage 1).
    Panel,
    /// Ctrl+Shift+O: moves the keys between the terminal and the panel.
    PanelFocus,
    /// macOS Cmd+plus: the tab in front one size up (Windows zooms with Ctrl+wheel only).
    ZoomIn,
    /// macOS Cmd+minus: one size down.
    ZoomOut,
    /// macOS Cmd+0: back to the size the settings give.
    ZoomReset,
    /// Ctrl+Shift+T: the tab closed last comes back, its agent session resumed (rule 1236).
    ReopenTab,
    /// Ctrl+Shift+N: the folder picker, then a tab in the folder picked.
    NewTabIn,
    /// Ctrl+Shift+R: the linked machines; a pick opens a tab there.
    RemoteTab,
    /// Ctrl+Shift+L: the browser panel beside the tab, its address field holding the keys.
    Browser,
    /// Ctrl+Shift+E: the tab's folder in Explorer (Finder on a Mac).
    OpenFolder,
    /// Ctrl+Shift+H: the search over every session, by the words said in it.
    SearchSessions,
    /// Ctrl+Shift+J: the second shell, in a drawer under the tab's terminal. Plain Ctrl+J is a new line in agents and
    /// shells and stays theirs.
    Drawer,
}

/// Every chord, in search order.
pub const ORDER: [ChordId; 21] = [
    ChordId::Help,
    ChordId::Fullscreen,
    ChordId::NextTab,
    ChordId::JumpTab,
    ChordId::Settings,
    ChordId::FindTab,
    ChordId::Sidebar,
    ChordId::ReopenTab,
    ChordId::NewTab,
    ChordId::CloseTab,
    ChordId::Find,
    ChordId::AgentGuard,
    ChordId::SystemMenu,
    ChordId::Panel,
    ChordId::PanelFocus,
    ChordId::NewTabIn,
    ChordId::RemoteTab,
    ChordId::Browser,
    ChordId::OpenFolder,
    ChordId::SearchSessions,
    ChordId::Drawer,
];

/// The chords only macOS has, searched after `ORDER` there.
pub const MAC_ONLY: [ChordId; 3] = [ChordId::ZoomIn, ChordId::ZoomOut, ChordId::ZoomReset];

/// What the chords depend on, handed in by the window (never read here).
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyContext {
    /// Whose keys: Windows (the default) or macOS.
    pub os: KeyOs,
    /// Command help is switched on (Settings).
    pub help: bool,
    /// The terminal in front runs a full-screen program (vim, less).
    pub full_screen: bool,
    /// Agent hotkeys are on: a chord's agent key is the app's too.
    pub agent_keys: bool,
    /// Keep agent sessions open is on.
    pub agent_guard: bool,
    /// An agent runs in the tab in front.
    pub agent_here: bool,
    /// That agent is working.
    pub agent_working: bool,
    /// That agent holds a selection of its own (its fullscreen view).
    pub agent_selecting: bool,
}

/// What a chord does under a question or the update window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderModal {
    /// Does nothing, and keeps the key from the shell behind.
    Swallow,
    /// Acts as ever.
    Act,
}

/// A second key for the same action, the app's only while agent hotkeys are on.
pub struct AgentChord {
    pub label: &'static str,
    pub matches: fn(&KeyEvent, &KeyContext) -> bool,
}

/// One chord's definition.
pub struct ChordDef {
    /// What the UI shows on Windows ("" for a chord Windows does not have).
    pub label: &'static str,
    /// What the UI shows on macOS, in the Mac glyphs ("" for a chord the Mac does not have).
    pub mac_label: &'static str,
    /// The agent-hotkey variant's Mac label, when there is one.
    pub mac_agent_label: &'static str,
    /// The shell still hears it.
    pub shell_too: bool,
    /// Behaviour under a question.
    pub under_modal: UnderModal,
    /// Does this key press match the chord?
    pub matches: fn(&KeyEvent, &KeyContext) -> bool,
    /// The agent-hotkey variant, when there is one.
    pub agent: Option<AgentChord>,
}

fn bare(e: &KeyEvent) -> bool {
    !e.ctrl && !e.alt && !e.shift && !e.meta
}

fn ctrl(e: &KeyEvent) -> bool {
    e.ctrl && !e.alt && !e.meta
}

/// The app's modifier for this system: Ctrl on Windows, Cmd on macOS (Shift allowed).
fn primary(e: &KeyEvent, c: &KeyContext) -> bool {
    c.os.primary(e)
}

/// Cmd alone on macOS (never true on Windows).
fn mac_cmd(e: &KeyEvent, c: &KeyContext) -> bool {
    c.os.is_mac() && e.meta && !e.ctrl && !e.alt
}

/// macOS Cmd+Shift+[ or ]: -1 for the tab before, 1 for the one after; None for any other key.
/// The bracket by the typed key ("[" or "{" with Shift) or, for a layout that types something
/// else there, the physical key.
pub fn bracket_step(e: &KeyEvent, c: &KeyContext) -> Option<i32> {
    if !mac_cmd(e, c) || !e.shift {
        return None;
    }
    match (e.key.as_str(), e.code.as_str()) {
        ("[" | "{", _) | (_, "BracketLeft") => Some(-1),
        ("]" | "}", _) | (_, "BracketRight") => Some(1),
        _ => None,
    }
}

/// The key `ch`, by the key the layout types; the physical key `code` answers only for a key named
/// outside ASCII (Russian, Greek), as in flare-term's `is_key` (regression rules 8 and 1330).
fn key_is(e: &KeyEvent, ch: char, code: &str) -> bool {
    let mut chars = e.key.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii()
    {
        return c.to_ascii_lowercase() == ch;
    }
    e.code == code
}

/// The letter, by the key the layout types, else by its physical key (see `key_is`). Every chord
/// on a letter reads its key through here, never through the raw key text (rule 1330).
fn letter(e: &KeyEvent, l: char) -> bool {
    key_is(e, l, &format!("Key{}", l.to_ascii_uppercase()))
}

fn is_digit_1_to_9(e: &KeyEvent) -> bool {
    e.key.len() == 1 && matches!(e.key.as_bytes()[0], b'1'..=b'9')
}

fn help_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    e.key == "F1" && bare(e) && c.help
}

fn fullscreen_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    e.key == "F11" || (c.os.is_mac() && e.ctrl && e.meta && !e.alt && !e.shift && letter(e, 'f'))
}

fn next_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    (ctrl(e) && e.key == "Tab") || bracket_step(e, c).is_some()
}

fn next_tab_agent_matches(e: &KeyEvent, _c: &KeyContext) -> bool {
    ctrl(e) && !e.shift && (e.key == "PageDown" || e.key == "PageUp")
}

fn jump_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && !e.shift && is_digit_1_to_9(e)
}

fn settings_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && !e.shift && key_is(e, ',', "Comma")
}

fn find_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && e.shift && letter(e, 'k')
}

fn sidebar_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && e.shift && letter(e, 'b')
}

fn sidebar_agent_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && !e.shift && letter(e, 's')
}

/// Without Shift: Ctrl+Shift+T reopens the tab closed last (rule 1236).
fn new_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && !e.shift && letter(e, 't')
}

/// The app's modifier with Shift and this letter, by the layout's letter (rule 11): the app keys of rule 1236. With
/// Alt too (AltGr on some layouts) the key is the shell's.
fn shift_letter(e: &KeyEvent, c: &KeyContext, l: char) -> bool {
    primary(e, c) && e.shift && letter(e, l)
}

fn reopen_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 't')
}

fn new_tab_in_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'n')
}

fn remote_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'r')
}

fn browser_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'l')
}

fn open_folder_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'e')
}

fn search_sessions_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'h')
}

fn drawer_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    shift_letter(e, c, 'j')
}

fn close_tab_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && letter(e, 'w')
}

/// Windows: a full-screen program keeps Ctrl+F (Ctrl+Shift+F still finds). macOS: a program never
/// hears a Cmd key, so Cmd+F always finds.
fn find_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && letter(e, 'f') && (e.shift || !c.full_screen || c.os.is_mac())
}

fn agent_guard_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    c.agent_guard
        && c.agent_here
        && ctrl(e)
        && !e.shift
        && (letter(e, 'd') || (letter(e, 'c') && !c.agent_working && !c.agent_selecting))
}

fn system_menu_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    !c.os.is_mac()
        && e.alt
        && !e.ctrl
        && !e.shift
        && !e.meta
        && (e.key == " " || e.key == "Space" || e.code == "Space")
}

fn panel_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && e.shift && letter(e, 'p')
}

fn panel_focus_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    primary(e, c) && e.shift && letter(e, 'o')
}

/// Cmd+= or Cmd+plus (the same key, with or without Shift).
fn zoom_in_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    mac_cmd(e, c)
        && (matches!(e.key.as_str(), "=" | "+") || e.code == "Equal" || e.code == "NumpadAdd")
}

fn zoom_out_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    mac_cmd(e, c) && !e.shift && (e.key == "-" || e.code == "Minus" || e.code == "NumpadSubtract")
}

fn zoom_reset_matches(e: &KeyEvent, c: &KeyContext) -> bool {
    mac_cmd(e, c) && !e.shift && (e.key == "0" || e.code == "Digit0" || e.code == "Numpad0")
}

static HELP: ChordDef = ChordDef {
    label: "F1",
    mac_label: "F1",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Act,
    matches: help_matches,
    agent: None,
};

static FULLSCREEN: ChordDef = ChordDef {
    label: "F11",
    mac_label: "\u{2303}\u{2318}F",
    mac_agent_label: "",
    shell_too: true,
    under_modal: UnderModal::Act,
    matches: fullscreen_matches,
    agent: None,
};

static NEXT_TAB: ChordDef = ChordDef {
    label: "Ctrl+Tab",
    mac_label: "\u{2303}Tab",
    mac_agent_label: "\u{2303}PgDn",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: next_tab_matches,
    agent: Some(AgentChord {
        label: "Ctrl+PgDn",
        matches: next_tab_agent_matches,
    }),
};

static JUMP_TAB: ChordDef = ChordDef {
    label: "Ctrl+1..9",
    mac_label: "\u{2318}1..9",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: jump_tab_matches,
    agent: None,
};

static SETTINGS: ChordDef = ChordDef {
    label: "Ctrl+,",
    mac_label: "\u{2318},",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: settings_matches,
    agent: None,
};

static FIND_TAB: ChordDef = ChordDef {
    label: "Ctrl+Shift+K",
    mac_label: "\u{21e7}\u{2318}K",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: find_tab_matches,
    agent: None,
};

static SIDEBAR: ChordDef = ChordDef {
    label: "Ctrl+Shift+B",
    mac_label: "\u{21e7}\u{2318}B",
    mac_agent_label: "\u{2318}S",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: sidebar_matches,
    agent: Some(AgentChord {
        label: "Ctrl+S",
        matches: sidebar_agent_matches,
    }),
};

static NEW_TAB: ChordDef = ChordDef {
    label: "Ctrl+T",
    mac_label: "\u{2318}T",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: new_tab_matches,
    agent: None,
};

static CLOSE_TAB: ChordDef = ChordDef {
    label: "Ctrl+W",
    mac_label: "\u{2318}W",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Act,
    matches: close_tab_matches,
    agent: None,
};

static FIND: ChordDef = ChordDef {
    label: "Ctrl+F",
    mac_label: "\u{2318}F",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: find_matches,
    agent: None,
};

static AGENT_GUARD: ChordDef = ChordDef {
    label: "Ctrl+D",
    mac_label: "\u{2303}D",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: agent_guard_matches,
    agent: None,
};

static SYSTEM_MENU: ChordDef = ChordDef {
    label: "Alt+Space",
    mac_label: "",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Act,
    matches: system_menu_matches,
    agent: None,
};

static PANEL: ChordDef = ChordDef {
    label: "Ctrl+Shift+P",
    mac_label: "\u{21e7}\u{2318}P",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: panel_matches,
    agent: None,
};

static PANEL_FOCUS: ChordDef = ChordDef {
    label: "Ctrl+Shift+O",
    mac_label: "\u{21e7}\u{2318}O",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: panel_focus_matches,
    agent: None,
};

static ZOOM_IN: ChordDef = ChordDef {
    label: "",
    mac_label: "\u{2318}+",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: zoom_in_matches,
    agent: None,
};

static ZOOM_OUT: ChordDef = ChordDef {
    label: "",
    mac_label: "\u{2318}-",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: zoom_out_matches,
    agent: None,
};

static ZOOM_RESET: ChordDef = ChordDef {
    label: "",
    mac_label: "\u{2318}0",
    mac_agent_label: "",
    shell_too: false,
    under_modal: UnderModal::Swallow,
    matches: zoom_reset_matches,
    agent: None,
};

/// One of the app keys of rule 1236: Ctrl+Shift+letter on Windows, Cmd+Shift+letter on a Mac, always the app's
/// (a full-screen program keeps the same letter without Shift).
const fn app_key(
    label: &'static str,
    mac_label: &'static str,
    matches: fn(&KeyEvent, &KeyContext) -> bool,
) -> ChordDef {
    ChordDef {
        label,
        mac_label,
        mac_agent_label: "",
        shell_too: false,
        under_modal: UnderModal::Swallow,
        matches,
        agent: None,
    }
}

static REOPEN_TAB: ChordDef = app_key("Ctrl+Shift+T", "\u{21e7}\u{2318}T", reopen_tab_matches);
static NEW_TAB_IN: ChordDef = app_key("Ctrl+Shift+N", "\u{21e7}\u{2318}N", new_tab_in_matches);
static REMOTE_TAB: ChordDef = app_key("Ctrl+Shift+R", "\u{21e7}\u{2318}R", remote_tab_matches);
static BROWSER: ChordDef = app_key("Ctrl+Shift+L", "\u{21e7}\u{2318}L", browser_matches);
static OPEN_FOLDER: ChordDef = app_key("Ctrl+Shift+E", "\u{21e7}\u{2318}E", open_folder_matches);
static SEARCH_SESSIONS: ChordDef =
    app_key("Ctrl+Shift+H", "\u{21e7}\u{2318}H", search_sessions_matches);
static DRAWER: ChordDef = app_key("Ctrl+Shift+J", "\u{21e7}\u{2318}J", drawer_matches);

/// The definition of one chord.
pub fn chord(id: ChordId) -> &'static ChordDef {
    match id {
        ChordId::Help => &HELP,
        ChordId::Fullscreen => &FULLSCREEN,
        ChordId::NextTab => &NEXT_TAB,
        ChordId::JumpTab => &JUMP_TAB,
        ChordId::Settings => &SETTINGS,
        ChordId::FindTab => &FIND_TAB,
        ChordId::Sidebar => &SIDEBAR,
        ChordId::NewTab => &NEW_TAB,
        ChordId::CloseTab => &CLOSE_TAB,
        ChordId::Find => &FIND,
        ChordId::AgentGuard => &AGENT_GUARD,
        ChordId::SystemMenu => &SYSTEM_MENU,
        ChordId::Panel => &PANEL,
        ChordId::PanelFocus => &PANEL_FOCUS,
        ChordId::ZoomIn => &ZOOM_IN,
        ChordId::ZoomOut => &ZOOM_OUT,
        ChordId::ZoomReset => &ZOOM_RESET,
        ChordId::ReopenTab => &REOPEN_TAB,
        ChordId::NewTabIn => &NEW_TAB_IN,
        ChordId::RemoteTab => &REMOTE_TAB,
        ChordId::Browser => &BROWSER,
        ChordId::OpenFolder => &OPEN_FOLDER,
        ChordId::SearchSessions => &SEARCH_SESSIONS,
        ChordId::Drawer => &DRAWER,
    }
}

/// The app's chord for this key press, or None when it is the shell's. A key UP is never a chord.
/// The first id in `ORDER` whose `matches` holds; else, while agent keys are on, the first id whose
/// agent key matches.
pub fn chord_of(e: &KeyEvent, c: &KeyContext) -> Option<ChordId> {
    if !e.pressed {
        return None;
    }
    if let Some(id) = ORDER.into_iter().find(|id| (chord(*id).matches)(e, c)) {
        return Some(id);
    }
    if c.os.is_mac()
        && let Some(id) = MAC_ONLY.into_iter().find(|id| (chord(*id).matches)(e, c))
    {
        return Some(id);
    }
    if !c.agent_keys {
        return None;
    }
    ORDER
        .into_iter()
        .find(|id| chord(*id).agent.as_ref().is_some_and(|a| (a.matches)(e, c)))
}

/// Does the app take this key from the shell? The shell hears only the chords marked shell_too.
pub fn app_owns_key(e: &KeyEvent, c: &KeyContext) -> bool {
    match chord_of(e, c) {
        Some(id) => !chord(id).shell_too,
        None => false,
    }
}

/// What the UI calls a chord on Windows: its agent key where agent keys are on and it has one.
pub fn key_label(id: ChordId, agent_keys: bool) -> &'static str {
    key_label_on(KeyOs::Windows, id, agent_keys)
}

/// What the UI calls a chord on this system ("" for a chord the system does not have).
pub fn key_label_on(os: KeyOs, id: ChordId, agent_keys: bool) -> &'static str {
    let def = chord(id);
    match (os, &def.agent, agent_keys) {
        (KeyOs::Windows, Some(a), true) => a.label,
        (KeyOs::Windows, _, _) => def.label,
        (KeyOs::Mac, Some(_), true) => def.mac_agent_label,
        (KeyOs::Mac, _, _) => def.mac_label,
    }
}

/// The copy and paste keys the terminal menu shows (they live in the terminal's rules, not here).
pub fn copy_paste_labels(os: KeyOs) -> (&'static str, &'static str) {
    match os {
        KeyOs::Windows => ("Ctrl+C", "Ctrl+V"),
        KeyOs::Mac => ("\u{2318}C", "\u{2318}V"),
    }
}

/// Every key that copies the terminal's selection, for the hotkeys sheet: the menu's key first.
pub fn copy_labels(os: KeyOs) -> Vec<&'static str> {
    let mut v = vec![copy_paste_labels(os).0];
    if !os.is_mac() {
        v.extend(["Ctrl+Shift+C", "Ctrl+Insert"]);
    }
    v
}

/// The chords that agent hotkeys add (Next tab and Sidebar).
pub fn agent_chords() -> Vec<ChordId> {
    ORDER
        .into_iter()
        .filter(|id| chord(*id).agent.is_some())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> KeyContext {
        KeyContext {
            os: KeyOs::Windows,
            help: true,
            full_screen: false,
            agent_keys: false,
            agent_guard: true,
            agent_here: true,
            agent_working: false,
            agent_selecting: false,
        }
    }

    fn ev(key: &str) -> KeyEvent {
        KeyEvent::new(key, "")
    }

    /// Parses a label such as "Ctrl+Shift+K" into the key press it stands for.
    fn from_label(label: &str) -> KeyEvent {
        let parts: Vec<&str> = label.split('+').collect();
        let (key, mods) = parts.split_last().expect("a label has a key");
        let mut e = KeyEvent::new(&key.replace("1..9", "1"), "");
        for m in mods {
            match *m {
                "Ctrl" => e.ctrl = true,
                "Shift" => e.shift = true,
                "Alt" => e.alt = true,
                other => panic!("unknown modifier {other}"),
            }
        }
        e
    }

    #[test]
    fn the_agent_guard_reads_the_layout_letter_first() {
        let c = on();
        // Dvorak: Ctrl+J sits on the physical C key, Ctrl+E on D: both are Claude's, not the guard's.
        assert_ne!(
            chord_of(&KeyEvent::new("j", "KeyC").ctrl(), &c),
            Some(ChordId::AgentGuard)
        );
        assert_ne!(
            chord_of(&KeyEvent::new("e", "KeyD").ctrl(), &c),
            Some(ChordId::AgentGuard)
        );
        // Dvorak's real Ctrl+C and Ctrl+D (physical J and E) are still the guard's.
        assert_eq!(
            chord_of(&KeyEvent::new("c", "KeyJ").ctrl(), &c),
            Some(ChordId::AgentGuard)
        );
        assert_eq!(
            chord_of(&KeyEvent::new("d", "KeyE").ctrl(), &c),
            Some(ChordId::AgentGuard)
        );
        // A key named outside ASCII (Russian) falls back to the physical key.
        assert_eq!(
            chord_of(&KeyEvent::new("\u{441}", "KeyC").ctrl(), &c),
            Some(ChordId::AgentGuard)
        );
    }

    #[test]
    fn agent_guard_takes_ctrl_d_always_and_ctrl_c_while_idle() {
        let c = on();
        assert_eq!(chord_of(&ev("d").ctrl(), &c), Some(ChordId::AgentGuard));
        assert_eq!(chord_of(&ev("c").ctrl(), &c), Some(ChordId::AgentGuard));
        let working = KeyContext {
            agent_working: true,
            ..c
        };
        assert_eq!(
            chord_of(&ev("d").ctrl(), &working),
            Some(ChordId::AgentGuard)
        );
    }

    #[test]
    fn agent_guard_leaves_ctrl_c_to_an_agent_at_work() {
        let working = KeyContext {
            agent_working: true,
            ..on()
        };
        assert_eq!(chord_of(&ev("c").ctrl(), &working), None);
    }

    #[test]
    fn agent_guard_leaves_ctrl_c_to_an_agent_with_a_selection() {
        let selecting = KeyContext {
            agent_selecting: true,
            ..on()
        };
        assert_eq!(chord_of(&ev("c").ctrl(), &selecting), None);
        assert_eq!(
            chord_of(&ev("d").ctrl(), &selecting),
            Some(ChordId::AgentGuard)
        );
    }

    #[test]
    fn agent_guard_is_off_in_a_plain_shell_and_when_the_setting_is_off() {
        let plain = KeyContext {
            agent_here: false,
            ..on()
        };
        assert_eq!(chord_of(&ev("c").ctrl(), &plain), None);
        assert_eq!(chord_of(&ev("d").ctrl(), &plain), None);
        let off = KeyContext {
            agent_guard: false,
            ..on()
        };
        assert_eq!(chord_of(&ev("c").ctrl(), &off), None);
        assert_eq!(chord_of(&ev("d").ctrl(), &off), None);
    }

    #[test]
    fn agent_guard_matches_the_physical_key_and_leaves_ctrl_shift_c_alone() {
        assert_eq!(
            chord_of(&KeyEvent::new("\u{441}", "KeyC").ctrl(), &on()),
            Some(ChordId::AgentGuard)
        );
        assert_eq!(
            chord_of(&KeyEvent::new("C", "").ctrl().shift(), &on()),
            None
        );
    }

    #[test]
    fn alt_space_is_a_host_chord_and_never_reaches_the_pty() {
        let c = on();
        for e in [
            KeyEvent::new(" ", "Space").alt(),
            KeyEvent::new("Space", "").alt(),
        ] {
            assert_eq!(chord_of(&e, &c), Some(ChordId::SystemMenu));
            assert!(app_owns_key(&e, &c));
        }
        assert_eq!(chord_of(&KeyEvent::new(" ", "Space"), &c), None);
        assert_eq!(
            chord_of(&KeyEvent::new(" ", "Space").alt().ctrl(), &c),
            None
        );
    }

    #[test]
    fn the_panel_chords_are_host_chords_and_plain_ctrl_p_and_o_stay_the_shells() {
        let c = on();
        let p = KeyEvent::new("P", "KeyP").ctrl().shift();
        let o = KeyEvent::new("o", "KeyO").ctrl().shift();
        assert_eq!(chord_of(&p, &c), Some(ChordId::Panel));
        assert_eq!(chord_of(&o, &c), Some(ChordId::PanelFocus));
        assert!(app_owns_key(&p, &c) && app_owns_key(&o, &c));
        // The physical key counts when a layout moves the letter (rule 11).
        assert_eq!(
            chord_of(&KeyEvent::new("\u{437}", "KeyP").ctrl().shift(), &c),
            Some(ChordId::Panel)
        );
        for plain in [
            KeyEvent::new("p", "KeyP").ctrl(),
            KeyEvent::new("o", "KeyO").ctrl(),
        ] {
            assert_eq!(chord_of(&plain, &c), None);
            assert!(!app_owns_key(&plain, &c));
        }
        // With Alt too (AltGr on some layouts) the key is the shell's.
        assert_eq!(
            chord_of(&KeyEvent::new("P", "KeyP").ctrl().shift().alt(), &c),
            None
        );
    }

    #[test]
    fn ctrl_shift_a_is_the_shells_again_since_the_agent_board_was_removed() {
        // The agent board (and its Ctrl+Shift+A) was removed on 2026-10-22; the key reaches the shell.
        let c = on();
        for k in [
            KeyEvent::new("A", "KeyA").ctrl().shift(),
            KeyEvent::new("a", "KeyA").ctrl(),
        ] {
            assert_eq!(chord_of(&k, &c), None);
            assert!(!app_owns_key(&k, &c));
        }
        assert!(
            ORDER.iter().all(|id| chord(*id).label != "Ctrl+Shift+A"),
            "no chord answers to Ctrl+Shift+A"
        );
    }

    #[test]
    fn every_label_is_the_key_that_chord_answers_to() {
        let c = on();
        for id in ORDER {
            let label = key_label(id, false);
            assert_eq!(chord_of(&from_label(label), &c), Some(id), "label {label}");
        }
    }

    #[test]
    fn the_app_takes_exactly_the_chords_it_acts_on() {
        let c = on();
        for id in ORDER {
            let label = key_label(id, false);
            assert_eq!(
                app_owns_key(&from_label(label), &c),
                id != ChordId::Fullscreen,
                "label {label}"
            );
        }
    }

    #[test]
    fn agent_hotkeys_add_second_keys() {
        let agent = KeyContext {
            agent_keys: true,
            ..on()
        };
        let ctrl_s = ev("s").ctrl();
        assert_eq!(chord_of(&ctrl_s, &agent), Some(ChordId::Sidebar));
        assert!(app_owns_key(&ctrl_s, &agent));
        assert_eq!(
            chord_of(&KeyEvent::new("PageDown", "").ctrl(), &agent),
            Some(ChordId::NextTab)
        );
        assert_eq!(
            chord_of(&KeyEvent::new("PageUp", "").ctrl(), &agent),
            Some(ChordId::NextTab)
        );
        assert_eq!(
            chord_of(&KeyEvent::new("K", "").ctrl().shift(), &agent),
            Some(ChordId::FindTab)
        );
        assert_eq!(
            chord_of(&from_label("Ctrl+Shift+B"), &agent),
            Some(ChordId::Sidebar)
        );
        assert_eq!(
            chord_of(&from_label("Ctrl+Tab"), &agent),
            Some(ChordId::NextTab)
        );
        // Off: the three keys are the shell's again.
        let off = on();
        assert_eq!(chord_of(&ctrl_s, &off), None);
        assert!(!app_owns_key(&ctrl_s, &off));
        assert_eq!(chord_of(&KeyEvent::new("PageDown", "").ctrl(), &off), None);
        assert_eq!(chord_of(&KeyEvent::new("PageUp", "").ctrl(), &off), None);
        // Claude Code's own keys with Ctrl and no Shift are not ours.
        for key in ["b", "o", "r", "g", "k", "l", "j"] {
            assert_eq!(chord_of(&ev(key).ctrl(), &agent), None, "ctrl+{key}");
        }
        assert_eq!(key_label(ChordId::Sidebar, true), "Ctrl+S");
        assert_eq!(key_label(ChordId::Sidebar, false), "Ctrl+Shift+B");
    }

    #[test]
    fn the_shell_keeps_its_own_keys() {
        let plain = KeyContext {
            agent_here: false,
            ..on()
        };
        for key in ["b", "s", "k", "c", "v"] {
            assert_eq!(chord_of(&ev(key).ctrl(), &plain), None, "ctrl+{key}");
        }
        assert_eq!(
            chord_of(&KeyEvent::new("B", "").ctrl().shift().alt(), &plain),
            None
        );
        assert_eq!(chord_of(&KeyEvent::new("F1", "").shift(), &plain), None);
    }

    /// Issue #355: the sidebar is the only tab layout, so its key and Find a tab's ask nothing of the window, not even
    /// in a context that says nothing at all.
    #[test]
    fn the_sidebar_and_find_a_tab_keys_work_in_any_window() {
        for c in [KeyContext::default(), on()] {
            assert_eq!(
                chord_of(&KeyEvent::new("B", "").ctrl().shift(), &c),
                Some(ChordId::Sidebar)
            );
            assert_eq!(
                chord_of(&KeyEvent::new("K", "").ctrl().shift(), &c),
                Some(ChordId::FindTab)
            );
        }
        let agent = KeyContext {
            agent_keys: true,
            ..KeyContext::default()
        };
        assert_eq!(chord_of(&ev("s").ctrl(), &agent), Some(ChordId::Sidebar));
    }

    #[test]
    fn f1_and_find_rules() {
        let no_help = KeyContext {
            help: false,
            ..on()
        };
        assert_eq!(chord_of(&ev("F1"), &no_help), None);
        let full = KeyContext {
            full_screen: true,
            ..on()
        };
        assert_eq!(chord_of(&ev("f").ctrl(), &full), None);
        assert_eq!(
            chord_of(&KeyEvent::new("F", "").ctrl().shift(), &full),
            Some(ChordId::Find)
        );
    }

    #[test]
    fn no_slint_file_types_a_shortcut_label_by_hand() {
        let mut labels: Vec<&str> = Vec::new();
        for id in ORDER {
            for agent_keys in [false, true] {
                labels.push(key_label(id, agent_keys));
            }
        }
        let banned: Vec<&str> = labels
            .into_iter()
            .filter(|l| l.contains('+') || *l == "F1" || *l == "F11")
            .collect();

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../flare/ui");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).expect("flare/ui exists") {
            let path = entry.expect("a dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("slint") {
                continue;
            }
            checked += 1;
            // sync-ok: a test reads the Slint sources once
            let text = std::fs::read_to_string(&path).expect("a slint file reads");
            for line in text.lines() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for (i, quoted) in line.split('"').enumerate() {
                    // Odd pieces sit between a pair of quotes.
                    if i % 2 == 1 && banned.contains(&quoted) {
                        panic!("{} types the label {quoted:?}: {line}", path.display());
                    }
                }
            }
        }
        assert!(checked > 0, "no .slint files found");
    }

    #[test]
    fn a_key_up_is_never_a_chord() {
        assert_eq!(chord_of(&ev("t").ctrl().released(), &on()), None);
    }

    #[test]
    fn ctrl_w_and_ctrl_shift_w_both_close_and_ctrl_shift_t_reopens() {
        let c = on();
        assert_eq!(chord_of(&ev("w").ctrl(), &c), Some(ChordId::CloseTab));
        assert_eq!(
            chord_of(&KeyEvent::new("W", "").ctrl().shift(), &c),
            Some(ChordId::CloseTab)
        );
        assert_eq!(chord_of(&ev("t").ctrl(), &c), Some(ChordId::NewTab));
        // Rule 1236: Shift makes it the reopen key, as in a browser.
        assert_eq!(
            chord_of(&KeyEvent::new("T", "").ctrl().shift(), &c),
            Some(ChordId::ReopenTab)
        );
    }

    #[test]
    fn every_chord_works_on_a_russian_layout_by_its_physical_key() {
        // Rule 1330: a Russian layout names the key in Cyrillic and sends the physical code. Every
        // chord on a letter (or the comma) falls back to that code, with or without Shift.
        let c = on();
        let ru = |key: &str, code: &str| KeyEvent::new(key, code).ctrl();
        let cases = [
            (ru("\u{435}", "KeyT"), Some(ChordId::NewTab)),
            (ru("\u{446}", "KeyW"), Some(ChordId::CloseTab)),
            (ru("\u{426}", "KeyW").shift(), Some(ChordId::CloseTab)),
            (ru("\u{430}", "KeyF"), Some(ChordId::Find)),
            (ru("\u{410}", "KeyF").shift(), Some(ChordId::Find)),
            (ru("\u{41b}", "KeyK").shift(), Some(ChordId::FindTab)),
            (ru("\u{418}", "KeyB").shift(), Some(ChordId::Sidebar)),
            (ru("\u{431}", "Comma"), Some(ChordId::Settings)),
            (ru("\u{415}", "KeyT").shift(), Some(ChordId::ReopenTab)),
            (ru("\u{422}", "KeyN").shift(), Some(ChordId::NewTabIn)),
            (ru("\u{41a}", "KeyR").shift(), Some(ChordId::RemoteTab)),
            (ru("\u{414}", "KeyL").shift(), Some(ChordId::Browser)),
            (ru("\u{423}", "KeyE").shift(), Some(ChordId::OpenFolder)),
            (ru("\u{420}", "KeyH").shift(), Some(ChordId::SearchSessions)),
            (ru("\u{41e}", "KeyJ").shift(), Some(ChordId::Drawer)),
            (ru("\u{43e}", "KeyJ"), None),
            (ru("\u{417}", "KeyP").shift(), Some(ChordId::Panel)),
            (ru("\u{429}", "KeyO").shift(), Some(ChordId::PanelFocus)),
            (ru("\u{432}", "KeyD"), Some(ChordId::AgentGuard)),
        ];
        for (e, want) in &cases {
            assert_eq!(chord_of(e, &c), *want, "{e:?}");
        }
        // The agent key Ctrl+S (sidebar) too.
        let agent = KeyContext {
            agent_keys: true,
            agent_here: false,
            ..c
        };
        assert_eq!(
            chord_of(&ru("\u{44b}", "KeyS"), &agent),
            Some(ChordId::Sidebar)
        );
        // On the Mac the same keys with Cmd.
        let m = mac();
        for (key, code, id) in [
            ("\u{435}", "KeyT", ChordId::NewTab),
            ("\u{446}", "KeyW", ChordId::CloseTab),
            ("\u{430}", "KeyF", ChordId::Find),
            ("\u{431}", "Comma", ChordId::Settings),
        ] {
            assert_eq!(
                chord_of(&KeyEvent::new(key, code).meta(), &m),
                Some(id),
                "{key}"
            );
        }
        // An ASCII name still decides alone: Dvorak's "t" sits on physical KeyK, its "," on KeyW.
        assert_eq!(chord_of(&ru("t", "KeyK"), &c), Some(ChordId::NewTab));
        assert_eq!(chord_of(&ru(",", "KeyW"), &c), Some(ChordId::Settings));
        assert_eq!(chord_of(&ru("x", "KeyT"), &c), None);
        assert_eq!(chord_of(&ru("o", "Comma"), &c), None);
    }

    const APP_KEYS: [(ChordId, char); 7] = [
        (ChordId::ReopenTab, 't'),
        (ChordId::NewTabIn, 'n'),
        (ChordId::RemoteTab, 'r'),
        (ChordId::Browser, 'l'),
        (ChordId::OpenFolder, 'e'),
        (ChordId::SearchSessions, 'h'),
        (ChordId::Drawer, 'j'),
    ];

    #[test]
    fn the_app_keys_take_ctrl_shift_letters_everywhere_and_leave_the_plain_letters_to_the_shell() {
        // Rule 1236: always on, agent hotkeys or not, agent or plain shell, full-screen program or prompt.
        let contexts = [
            on(),
            KeyContext {
                agent_here: false,
                agent_keys: false,
                ..on()
            },
            KeyContext {
                agent_keys: true,
                ..on()
            },
            KeyContext {
                full_screen: true,
                agent_here: false,
                ..on()
            },
        ];
        for c in contexts {
            for (id, l) in APP_KEYS {
                let upper = l.to_ascii_uppercase().to_string();
                let code = format!("Key{upper}");
                let e = KeyEvent::new(&upper, &code).ctrl().shift();
                assert_eq!(chord_of(&e, &c), Some(id), "ctrl+shift+{l}");
                assert!(app_owns_key(&e, &c), "ctrl+shift+{l}");
                // The same letter without Shift stays the shell's (Claude's Ctrl+E, Ctrl+L, Ctrl+R; readline's too).
                // Ctrl+T is the app's new tab, as ever (rule 125).
                let plain = KeyEvent::new(&l.to_string(), &code).ctrl();
                assert_eq!(app_owns_key(&plain, &c), l == 't', "ctrl+{l}");
                // With Alt too (AltGr) it is the shell's.
                assert_eq!(
                    chord_of(&KeyEvent::new(&upper, &code).ctrl().shift().alt(), &c),
                    None,
                    "ctrl+alt+shift+{l}"
                );
                assert_eq!(chord(id).under_modal, UnderModal::Swallow);
            }
        }
        // A layout that names the key outside ASCII still finds it by its position (rule 11).
        assert_eq!(
            chord_of(&KeyEvent::new("\u{435}", "KeyT").ctrl().shift(), &on()),
            Some(ChordId::ReopenTab)
        );
        // Dvorak's Ctrl+Shift+L sits on the physical P key: the letter decides, not the place.
        assert_eq!(
            chord_of(&KeyEvent::new("L", "KeyP").ctrl().shift(), &on()),
            Some(ChordId::Browser)
        );
    }

    #[test]
    fn on_the_mac_the_app_keys_are_cmd_shift_and_ctrl_shift_stays_the_shells() {
        let c = mac();
        for (id, l) in APP_KEYS {
            let upper = l.to_ascii_uppercase().to_string();
            let code = format!("Key{upper}");
            let cmd = KeyEvent::new(&upper, &code).meta().shift();
            assert_eq!(chord_of(&cmd, &c), Some(id), "cmd+shift+{l}");
            assert!(app_owns_key(&cmd, &c));
            assert_eq!(
                chord_of(&KeyEvent::new(&upper, &code).ctrl().shift(), &c),
                None,
                "ctrl+shift+{l}"
            );
        }
        // Cmd+T alone is still a new tab.
        assert_eq!(chord_of(&ev("t").meta(), &c), Some(ChordId::NewTab));
    }

    #[test]
    fn ctrl_shift_h_opens_the_search_and_ctrl_h_stays_the_shells() {
        let c = on();
        let search = KeyEvent::new("H", "KeyH").ctrl().shift();
        assert_eq!(chord_of(&search, &c), Some(ChordId::SearchSessions));
        assert!(app_owns_key(&search, &c));
        // Ctrl+H is a Backspace in a shell.
        let shell = KeyEvent::new("h", "KeyH").ctrl();
        assert_eq!(chord_of(&shell, &c), None);
        assert!(!app_owns_key(&shell, &c));
        // Cmd+H hides the app on a Mac: the menu bar has it, never this table.
        assert_eq!(chord_of(&KeyEvent::new("h", "KeyH").meta(), &mac()), None);
        assert_eq!(key_label(ChordId::SearchSessions, false), "Ctrl+Shift+H");
        assert_eq!(
            key_label_on(KeyOs::Mac, ChordId::SearchSessions, false),
            "\u{21e7}\u{2318}H"
        );
    }

    #[test]
    fn the_second_shells_key_is_named_and_plain_j_is_no_chord() {
        assert_eq!(
            key_label_on(KeyOs::Windows, ChordId::Drawer, false),
            "Ctrl+Shift+J"
        );
        assert_eq!(
            key_label_on(KeyOs::Mac, ChordId::Drawer, false),
            "\u{21e7}\u{2318}J"
        );
        // Ctrl+J is a new line in agents and shells; Cmd+J is no key of the app's either.
        let j = KeyEvent::new("j", "KeyJ");
        for c in [on(), mac()] {
            for e in [j.clone(), j.clone().ctrl(), j.clone().meta()] {
                assert_eq!(chord_of(&e, &c), None, "{e:?}");
                assert!(!app_owns_key(&e, &c), "{e:?}");
            }
        }
    }

    #[test]
    fn jump_tab_takes_1_to_9_only_without_shift() {
        let c = on();
        for d in 1..=9 {
            let key = d.to_string();
            assert_eq!(
                chord_of(&KeyEvent::new(&key, "").ctrl(), &c),
                Some(ChordId::JumpTab),
                "ctrl+{key}"
            );
        }
        assert_eq!(chord_of(&ev("0").ctrl(), &c), None);
        assert_eq!(chord_of(&ev("1").ctrl().shift(), &c), None);
    }

    #[test]
    fn under_a_question_these_are_swallowed_and_these_act() {
        for id in ORDER {
            let expected = match id {
                ChordId::Help | ChordId::Fullscreen | ChordId::CloseTab | ChordId::SystemMenu => {
                    UnderModal::Act
                }
                _ => UnderModal::Swallow,
            };
            assert_eq!(chord(id).under_modal, expected, "{id:?}");
        }
    }

    #[test]
    fn agent_chords_are_next_tab_and_sidebar() {
        assert_eq!(agent_chords(), vec![ChordId::NextTab, ChordId::Sidebar]);
    }

    #[test]
    fn the_prompt_keys_are_no_chords() {
        // They are the terminal's (rule 1235): the chord table never takes them, so they reach the prompt.
        use flare_term::prompt_keys::{PROMPT_KEYS, prompt_key_of};
        let agent = KeyContext {
            agent_keys: true,
            ..on()
        };
        let keys = [
            KeyEvent::new("a", "KeyA").ctrl(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").shift(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").ctrl().shift(),
            KeyEvent::new("Home", "Home").shift(),
            KeyEvent::new("ArrowRight", "ArrowRight").ctrl(),
            KeyEvent::new("Home", "Home"),
            KeyEvent::new("Backspace", "Backspace").ctrl(),
            KeyEvent::new("Delete", "Delete").ctrl(),
            KeyEvent::new("z", "KeyZ").ctrl(),
            KeyEvent::new("x", "KeyX").ctrl(),
            KeyEvent::new("Backspace", "Backspace").ctrl().shift(),
            KeyEvent::new("ArrowUp", "ArrowUp").ctrl().shift(),
            KeyEvent::new("ArrowDown", "ArrowDown").ctrl().shift(),
        ];
        let mut seen = std::collections::HashSet::new();
        for e in keys {
            assert_eq!(chord_of(&e, &agent), None, "{e:?}");
            seen.insert(prompt_key_of(&e, KeyOs::Windows).expect("a prompt key"));
        }
        // Every kind of prompt key is reached by one of these or its mirror (Right for Left, End for Home).
        assert!(seen.len() >= 13 && seen.len() <= PROMPT_KEYS.len());
    }

    #[test]
    fn the_mac_prompt_keys_are_no_chords() {
        // The Mac's Cmd and Option keys for the prompt (rule 1235) reach the terminal too.
        use flare_term::prompt_keys::{PROMPT_KEYS, prompt_key_of};
        let agent = KeyContext {
            agent_keys: true,
            ..mac()
        };
        let keys = [
            KeyEvent::new("a", "KeyA").meta(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").shift(),
            KeyEvent::new("ArrowRight", "ArrowRight").shift(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").alt().shift(),
            KeyEvent::new("ArrowRight", "ArrowRight").alt().shift(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").meta().shift(),
            KeyEvent::new("ArrowRight", "ArrowRight").meta().shift(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").alt(),
            KeyEvent::new("ArrowRight", "ArrowRight").alt(),
            KeyEvent::new("ArrowLeft", "ArrowLeft").meta(),
            KeyEvent::new("ArrowRight", "ArrowRight").meta(),
            KeyEvent::new("Backspace", "Backspace").alt(),
            KeyEvent::new("Delete", "Delete").alt(),
            KeyEvent::new("z", "KeyZ").meta(),
            KeyEvent::new("x", "KeyX").meta(),
            KeyEvent::new("Backspace", "Backspace").meta().shift(),
            KeyEvent::new("ArrowUp", "ArrowUp").meta().shift(),
            KeyEvent::new("ArrowDown", "ArrowDown").meta().shift(),
        ];
        let mut seen = std::collections::HashSet::new();
        for e in keys {
            assert_eq!(chord_of(&e, &agent), None, "{e:?}");
            assert!(!app_owns_key(&e, &agent), "{e:?}");
            seen.insert(prompt_key_of(&e, KeyOs::Mac).expect("a prompt key"));
        }
        assert_eq!(seen.len(), PROMPT_KEYS.len());
        // Cmd+Backspace (delete to the line's start) reaches the prompt too.
        let cmd_bs = KeyEvent::new("Backspace", "Backspace").meta();
        assert_eq!(chord_of(&cmd_bs, &agent), None);
        assert!(!app_owns_key(&cmd_bs, &agent));
    }

    // ---- macOS (port phase 3) ---------------------------------------------------------------------

    fn mac() -> KeyContext {
        KeyContext {
            os: KeyOs::Mac,
            ..on()
        }
    }

    /// Parses a Mac label such as "\u{21e7}\u{2318}K" into the key press it stands for.
    fn from_mac_label(label: &str) -> KeyEvent {
        let mut e = KeyEvent::new("", "");
        let mut rest = String::new();
        for c in label.chars() {
            match c {
                '\u{2303}' => e.ctrl = true,
                '\u{2325}' => e.alt = true,
                '\u{21e7}' => e.shift = true,
                '\u{2318}' => e.meta = true,
                other => rest.push(other),
            }
        }
        let key = rest.replace("1..9", "1").replace("PgDn", "PageDown");
        let key = if e.shift || key.chars().count() != 1 {
            key
        } else {
            key.to_lowercase()
        };
        e.key = key;
        e
    }

    #[test]
    fn every_mac_label_is_the_key_that_chord_answers_to() {
        let c = mac();
        for id in ORDER.into_iter().chain(MAC_ONLY) {
            let label = key_label_on(KeyOs::Mac, id, false);
            if id == ChordId::SystemMenu {
                assert_eq!(label, "", "no system menu on a Mac");
                continue;
            }
            assert_eq!(
                chord_of(&from_mac_label(label), &c),
                Some(id),
                "label {label}"
            );
        }
        let agent = KeyContext {
            agent_keys: true,
            ..c
        };
        for id in agent_chords() {
            let label = key_label_on(KeyOs::Mac, id, true);
            assert_eq!(
                chord_of(&from_mac_label(label), &agent),
                Some(id),
                "agent label {label}"
            );
        }
    }

    #[test]
    fn on_the_mac_the_app_takes_exactly_the_chords_it_acts_on() {
        let c = mac();
        for id in ORDER.into_iter().chain(MAC_ONLY) {
            if id == ChordId::SystemMenu {
                continue;
            }
            let label = key_label_on(KeyOs::Mac, id, false);
            assert_eq!(
                app_owns_key(&from_mac_label(label), &c),
                id != ChordId::Fullscreen,
                "label {label}"
            );
        }
    }

    #[test]
    fn on_the_mac_ctrl_letters_and_digits_are_never_app_chords() {
        let c = KeyContext {
            agent_here: false,
            ..mac()
        };
        for key in [
            "t", "w", "f", "k", "b", "p", "o", "s", "1", "9", ",", "a", "e", "c", "v", "d", "u",
        ] {
            assert_eq!(chord_of(&ev(key).ctrl(), &c), None, "ctrl+{key}");
            assert_eq!(
                chord_of(&ev(&key.to_uppercase()).ctrl().shift(), &c),
                None,
                "ctrl+shift+{key}"
            );
        }
    }

    #[test]
    fn on_windows_cmd_keys_are_never_chords() {
        let c = on();
        for key in ["t", "w", "f", ",", "1", "=", "-", "0"] {
            assert_eq!(chord_of(&ev(key).meta(), &c), None, "cmd+{key}");
        }
        assert_eq!(
            chord_of(&KeyEvent::new("}", "BracketRight").meta().shift(), &c),
            None
        );
        assert_eq!(chord_of(&ev("f").meta().ctrl(), &c), None);
        for id in MAC_ONLY {
            assert_eq!(key_label(id, false), "", "{id:?}");
        }
    }

    #[test]
    fn on_the_mac_cmd_f_finds_even_over_a_full_screen_program() {
        let full = KeyContext {
            full_screen: true,
            ..mac()
        };
        assert_eq!(chord_of(&ev("f").meta(), &full), Some(ChordId::Find));
        // Ctrl+F there is the program's (and the shell's on a Mac, always).
        assert_eq!(chord_of(&ev("f").ctrl(), &full), None);
    }

    #[test]
    fn on_the_mac_brackets_step_by_the_typed_or_the_physical_key() {
        let c = mac();
        assert_eq!(
            bracket_step(&KeyEvent::new("{", "").meta().shift(), &c),
            Some(-1)
        );
        assert_eq!(
            bracket_step(&KeyEvent::new("}", "").meta().shift(), &c),
            Some(1)
        );
        // A layout that types another character on the bracket keys.
        assert_eq!(
            bracket_step(&KeyEvent::new("\u{c5}", "BracketLeft").meta().shift(), &c),
            Some(-1)
        );
        assert_eq!(
            bracket_step(&KeyEvent::new("]", "BracketRight").meta(), &c),
            None
        );
        assert_eq!(
            bracket_step(&KeyEvent::new("}", "").ctrl().shift(), &on()),
            None
        );
    }

    #[test]
    fn on_the_mac_the_zoom_keys_take_plus_equals_minus_and_zero() {
        let c = mac();
        assert_eq!(chord_of(&ev("=").meta(), &c), Some(ChordId::ZoomIn));
        assert_eq!(chord_of(&ev("+").meta().shift(), &c), Some(ChordId::ZoomIn));
        assert_eq!(chord_of(&ev("+").meta(), &c), Some(ChordId::ZoomIn));
        assert_eq!(chord_of(&ev("-").meta(), &c), Some(ChordId::ZoomOut));
        assert_eq!(chord_of(&ev("0").meta(), &c), Some(ChordId::ZoomReset));
        assert_eq!(chord_of(&ev("0").ctrl(), &c), None);
    }

    #[test]
    fn copy_and_paste_labels_follow_the_system() {
        assert_eq!(copy_paste_labels(KeyOs::Windows), ("Ctrl+C", "Ctrl+V"));
        assert_eq!(copy_paste_labels(KeyOs::Mac), ("\u{2318}C", "\u{2318}V"));
        assert_eq!(
            copy_labels(KeyOs::Windows),
            ["Ctrl+C", "Ctrl+Shift+C", "Ctrl+Insert"]
        );
        assert_eq!(copy_labels(KeyOs::Mac), ["\u{2318}C"]);
        assert_eq!(
            key_label_on(KeyOs::Mac, ChordId::NewTab, false),
            "\u{2318}T"
        );
        assert_eq!(
            key_label_on(KeyOs::Mac, ChordId::Sidebar, true),
            "\u{2318}S"
        );
        assert_eq!(
            key_label_on(KeyOs::Windows, ChordId::Sidebar, true),
            "Ctrl+S"
        );
    }
}
