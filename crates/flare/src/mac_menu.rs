//! The Mac menu bar's content (port phase 3, step 2): Flare, File, Edit, View, Window and Help, as
//! a `menu_spec` list that `flare_win::menu_bar` builds on macOS. Pure, so it is tested on every
//! system.
//!
//! An item with a key is that key press: choosing it runs the same path a typed key runs
//! (`window::handle_key`: the chord table, the terminal's copy and paste rules, a Slint field that
//! has the keys), and its key equivalent is that very key, so the menu and the keyboard can never
//! disagree. AppKit hands a key equivalent to the menu before the window sees it; a key the menu
//! does not catch (another layout's plus key) still reaches the keymap, which answers to it too.
//! The other items are the app's own (Quit through the window's close route, Command help) or
//! standard AppKit actions (Hide, Minimize, Zoom, Bring All to Front, the About panel).
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use flare_term::keys::KeyEvent;
use flare_win::menu_spec::{Entry, ItemAction, ItemSpec, MenuRole, MenuSpec, Mods, item, native};

/// What an app item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCmd {
    // Keys: each acts as its key press.
    Settings,
    NewTab,
    CloseTab,
    Copy,
    Paste,
    PastePlain,
    SelectAll,
    Find,
    FindTab,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FullScreen,
    PrevTab,
    NextTab,
    ReopenTab,
    NewTabIn,
    RemoteTab,
    Browser,
    OpenFolder,
    /// Tab 1 to 9.
    Tab(u8),
    // The app's own.
    Quit,
    CommandHelp,
    /// The Sessions menu (rule 1723): the Flare mark's rows, as macOS hides the mark behind the traffic lights.
    CompactAllSessions,
    EndAllSessions,
    StartAllSessions,
    /// The search over every session: a key, as the items at the top.
    SearchSessions,
    /// The second shell under the tab's terminal: a key item, as those at the top.
    SecondShell,
}

/// Every app command, in menu order (the tag is the place in this list).
pub const ALL: [MenuCmd; 36] = [
    MenuCmd::Settings,
    MenuCmd::Quit,
    MenuCmd::NewTab,
    MenuCmd::CloseTab,
    MenuCmd::Copy,
    MenuCmd::Paste,
    MenuCmd::PastePlain,
    MenuCmd::SelectAll,
    MenuCmd::Find,
    MenuCmd::FindTab,
    MenuCmd::ZoomIn,
    MenuCmd::ZoomOut,
    MenuCmd::ZoomReset,
    MenuCmd::FullScreen,
    MenuCmd::PrevTab,
    MenuCmd::NextTab,
    MenuCmd::ReopenTab,
    MenuCmd::NewTabIn,
    MenuCmd::RemoteTab,
    MenuCmd::Browser,
    MenuCmd::OpenFolder,
    MenuCmd::Tab(1),
    MenuCmd::Tab(2),
    MenuCmd::Tab(3),
    MenuCmd::Tab(4),
    MenuCmd::Tab(5),
    MenuCmd::Tab(6),
    MenuCmd::Tab(7),
    MenuCmd::Tab(8),
    MenuCmd::Tab(9),
    MenuCmd::CommandHelp,
    // Added last, so every older item keeps its tag.
    MenuCmd::CompactAllSessions,
    MenuCmd::EndAllSessions,
    MenuCmd::StartAllSessions,
    MenuCmd::SearchSessions,
    MenuCmd::SecondShell,
];

/// The item's tag (its place in `ALL`, from 1: AppKit's default tag is 0).
pub fn tag(cmd: MenuCmd) -> isize {
    ALL.iter()
        .position(|c| *c == cmd)
        .map_or(0, |i| i as isize + 1)
}

/// The command a tag stands for.
pub fn from_tag(tag: isize) -> Option<MenuCmd> {
    usize::try_from(tag - 1)
        .ok()
        .and_then(|i| ALL.get(i).copied())
}

/// The key press a key command is, as the Mac keyboard makes it (Cmd is `meta`); None for the
/// app's own commands.
pub fn key_event(cmd: MenuCmd) -> Option<KeyEvent> {
    let cmd_key = |key: &str, code: &str| KeyEvent::new(key, code).meta();
    Some(match cmd {
        MenuCmd::Settings => cmd_key(",", "Comma"),
        MenuCmd::NewTab => cmd_key("t", "KeyT"),
        MenuCmd::CloseTab => cmd_key("w", "KeyW"),
        MenuCmd::Copy => cmd_key("c", "KeyC"),
        MenuCmd::Paste => cmd_key("v", "KeyV"),
        MenuCmd::PastePlain => cmd_key("V", "KeyV").shift(),
        MenuCmd::SelectAll => cmd_key("a", "KeyA"),
        MenuCmd::Find => cmd_key("f", "KeyF"),
        MenuCmd::FindTab => cmd_key("K", "KeyK").shift(),
        MenuCmd::ZoomIn => cmd_key("+", "Equal"),
        MenuCmd::ZoomOut => cmd_key("-", "Minus"),
        MenuCmd::ZoomReset => cmd_key("0", "Digit0"),
        MenuCmd::FullScreen => cmd_key("f", "KeyF").ctrl(),
        MenuCmd::PrevTab => cmd_key("{", "BracketLeft").shift(),
        MenuCmd::NextTab => cmd_key("}", "BracketRight").shift(),
        MenuCmd::ReopenTab => cmd_key("T", "KeyT").shift(),
        MenuCmd::NewTabIn => cmd_key("N", "KeyN").shift(),
        MenuCmd::RemoteTab => cmd_key("R", "KeyR").shift(),
        MenuCmd::Browser => cmd_key("L", "KeyL").shift(),
        MenuCmd::OpenFolder => cmd_key("E", "KeyE").shift(),
        MenuCmd::SearchSessions => cmd_key("H", "KeyH").shift(),
        MenuCmd::SecondShell => cmd_key("J", "KeyJ").shift(),
        MenuCmd::Tab(n) => cmd_key(&n.to_string(), &format!("Digit{n}")),
        MenuCmd::Quit
        | MenuCmd::CommandHelp
        | MenuCmd::CompactAllSessions
        | MenuCmd::EndAllSessions
        | MenuCmd::StartAllSessions => return None,
    })
}

/// The session pick a Sessions item runs (rule 1723), through the same path as the Flare mark's row.
pub fn session_pick(cmd: MenuCmd) -> Option<crate::claude_sessions::Pick> {
    use crate::claude_sessions::Pick;
    Some(match cmd {
        MenuCmd::CompactAllSessions => Pick::CompactAll,
        MenuCmd::EndAllSessions => Pick::EndAll,
        MenuCmd::StartAllSessions => Pick::StartAll,
        _ => return None,
    })
}

/// The Mac's title for a mark row: its words in the menu bar's title case. A session's own title stays as it is.
fn mac_title(label: &str) -> String {
    use crate::claude_sessions as cs;
    match label {
        cs::COMPACT_ALL => "Compact All Sessions",
        cs::END_ALL => "End All Sessions",
        cs::START_ALL => "Start Sessions in All Tabs",
        cs::RC_ALL => "All Sessions",
        cs::SEARCH => "Search Sessions\u{2026}",
        other => other,
    }
    .to_string()
}

/// Pure: the Sessions menu as it opens (rule 1972), from the Flare mark's rows (`claude_sessions::mark_rows`, rule
/// 1721): each row with its count, greyed with its reason, and the "Remote Control" row a submenu with "All Sessions"
/// (mixed when some are on) and one ticked item per session. Settings stays in the Flare menu. Each item's id is its
/// place in the paths returned, which the pick hands back to `AppCtl::mac_session_picked`.
pub fn sessions_items(
    rows: &[(crate::menus_ui::MenuRowData, String)],
) -> (Vec<flare_win::menu_spec::LiveItem>, Vec<String>) {
    use crate::claude_sessions::{Pick, RC_HEAD, SEARCH};
    use crate::remote_control::Check;
    use flare_win::menu_spec::{LiveItem, Tick};
    let mut paths = Vec::new();
    let one = |r: &crate::menus_ui::MenuRowData, path: &str, paths: &mut Vec<String>| {
        let id = (!r.flyout).then(|| {
            paths.push(path.to_string());
            paths.len() - 1
        });
        LiveItem {
            title: mac_title(&r.label),
            // The search row's hint is its key, not a count or a reason.
            hint: if r.label == SEARCH {
                String::new()
            } else {
                r.hint.clone()
            },
            enabled: !r.disabled,
            tick: match r.check {
                Check::Ticked => Tick::On,
                Check::Half => Tick::Mixed,
                _ => Tick::Off,
            },
            id,
            separator_before: r.label == RC_HEAD || r.label == SEARCH,
            children: Vec::new(),
        }
    };
    let mut items = Vec::new();
    for (n, (r, path)) in rows.iter().enumerate() {
        if r.parent >= 0 || Pick::of_path(path) == Some(Pick::Settings) {
            continue;
        }
        let mut item = one(r, path, &mut paths);
        if r.flyout {
            for (c, cpath) in rows
                .iter()
                .filter(|(c, _)| usize::try_from(c.parent) == Ok(n))
            {
                item.children.push(one(c, cpath, &mut paths));
            }
        }
        items.push(item);
    }
    (items, paths)
}

/// The key equivalent AppKit shows and matches for a key press: the character (a letter in lower
/// case, Shift in the mask) and the modifiers. A shifted symbol ("{", "+") is its own character, as
/// AppKit takes it, with Shift left out of the mask.
pub fn key_equivalent(e: &KeyEvent) -> (String, Mods) {
    let letter = e.key.len() == 1 && e.key.as_bytes()[0].is_ascii_alphabetic();
    let key = if letter {
        e.key.to_ascii_lowercase()
    } else {
        e.key.clone()
    };
    let mods = Mods {
        cmd: e.meta,
        shift: e.shift && letter,
        option: e.alt,
        ctrl: e.ctrl,
    };
    (key, mods)
}

/// An app item: its key equivalent comes from its key press.
fn app(title: &str, cmd: MenuCmd) -> Entry {
    let (key, mods) = key_event(cmd).map_or((String::new(), Mods::NONE), |e| key_equivalent(&e));
    item(title, &key, mods, tag(cmd))
}

fn menu(title: &str, role: MenuRole, entries: Vec<Entry>) -> MenuSpec {
    MenuSpec {
        title: title.to_string(),
        role,
        entries,
    }
}

/// The whole bar.
pub fn main_menu() -> Vec<MenuSpec> {
    let mut window = vec![
        native("Minimize", "m", Mods::CMD, "performMiniaturize:"),
        native("Zoom", "", Mods::NONE, "performZoom:"),
        Entry::Separator,
        app("Show Previous Tab", MenuCmd::PrevTab),
        app("Show Next Tab", MenuCmd::NextTab),
        Entry::Separator,
    ];
    for n in 1..=9u8 {
        window.push(app(&format!("Tab {n}"), MenuCmd::Tab(n)));
    }
    window.push(Entry::Separator);
    window.push(native(
        "Bring All to Front",
        "",
        Mods::NONE,
        "arrangeInFront:",
    ));
    vec![
        menu(
            "Flare",
            MenuRole::App,
            vec![
                native(
                    "About Flare",
                    "",
                    Mods::NONE,
                    "orderFrontStandardAboutPanel:",
                ),
                Entry::Separator,
                app("Settings\u{2026}", MenuCmd::Settings),
                Entry::Separator,
                Entry::Item(ItemSpec {
                    title: "Services".to_string(),
                    key: String::new(),
                    mods: Mods::NONE,
                    action: ItemAction::Services,
                }),
                Entry::Separator,
                native("Hide Flare", "h", Mods::CMD, "hide:"),
                native(
                    "Hide Others",
                    "h",
                    Mods::CMD_OPTION,
                    "hideOtherApplications:",
                ),
                native("Show All", "", Mods::NONE, "unhideAllApplications:"),
                Entry::Separator,
                item("Quit Flare", "q", Mods::CMD, tag(MenuCmd::Quit)),
            ],
        ),
        menu(
            "File",
            MenuRole::Plain,
            vec![
                app("New Tab", MenuCmd::NewTab),
                app("New Tab in Folder\u{2026}", MenuCmd::NewTabIn),
                app("New Tab on Machine\u{2026}", MenuCmd::RemoteTab),
                app("Reopen Closed Tab", MenuCmd::ReopenTab),
                Entry::Separator,
                app("Show Folder in Finder", MenuCmd::OpenFolder),
                Entry::Separator,
                app("Close Tab", MenuCmd::CloseTab),
            ],
        ),
        menu(
            "Edit",
            MenuRole::Plain,
            vec![
                app("Copy", MenuCmd::Copy),
                app("Paste", MenuCmd::Paste),
                app("Paste as Plain Text", MenuCmd::PastePlain),
                app("Select All", MenuCmd::SelectAll),
                Entry::Separator,
                app("Find\u{2026}", MenuCmd::Find),
                app("Find a Tab\u{2026}", MenuCmd::FindTab),
            ],
        ),
        menu(
            "View",
            MenuRole::Plain,
            vec![
                app("Zoom In", MenuCmd::ZoomIn),
                app("Zoom Out", MenuCmd::ZoomOut),
                app("Actual Size", MenuCmd::ZoomReset),
                Entry::Separator,
                app("Browser Panel", MenuCmd::Browser),
                app("Second Shell", MenuCmd::SecondShell),
                Entry::Separator,
                app("Enter Full Screen", MenuCmd::FullScreen),
            ],
        ),
        menu(
            "Sessions",
            MenuRole::Plain,
            vec![
                app("Search Sessions\u{2026}", MenuCmd::SearchSessions),
                Entry::Separator,
                app("Compact All Sessions", MenuCmd::CompactAllSessions),
                app("End All Sessions", MenuCmd::EndAllSessions),
                app("Start Sessions in All Tabs", MenuCmd::StartAllSessions),
            ],
        ),
        menu("Window", MenuRole::Window, window),
        menu(
            "Help",
            MenuRole::Help,
            vec![app("Command Help", MenuCmd::CommandHelp)],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_tabs::keymap::{ChordId, KeyContext, KeyOs, chord_of};
    use flare_term::keys::{KeyState, TermKeyAction, term_key_action_on};

    fn mac() -> KeyContext {
        KeyContext {
            os: KeyOs::Mac,
            help: true,
            ..KeyContext::default()
        }
    }

    fn find<'a>(bar: &'a [MenuSpec], title: &str) -> &'a ItemSpec {
        bar.iter()
            .flat_map(|m| m.items())
            .find(|i| i.title == title)
            .unwrap_or_else(|| panic!("no item {title}"))
    }

    fn term_action(e: &KeyEvent, sel: bool) -> TermKeyAction {
        let mut d = || false;
        let h = |_: &KeyEvent| false;
        let mut s = KeyState {
            has_selection: sel,
            delete_selection: &mut d,
            host_owns: &h,
            agent_here: false,
            program_selecting: false,
        };
        term_key_action_on(KeyOs::Mac, e, &mut s)
    }

    #[test]
    fn the_bar_has_the_mac_menus_in_order() {
        let bar = main_menu();
        let titles: Vec<&str> = bar.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Flare", "File", "Edit", "View", "Sessions", "Window", "Help"
            ]
        );
        assert_eq!(bar[0].role, MenuRole::App);
        assert_eq!(bar[5].role, MenuRole::Window);
        assert_eq!(bar[6].role, MenuRole::Help);
    }

    /// Rule 1723: the Sessions menu holds the search, by its key, and the Flare mark's session rows, each the mark's own
    /// pick, with no key.
    #[test]
    fn the_sessions_menu_runs_the_marks_picks() {
        use crate::claude_sessions::Pick;
        let bar = main_menu();
        let sessions = bar
            .iter()
            .find(|m| m.title == "Sessions")
            .expect("a Sessions menu");
        let titles: Vec<&str> = sessions.items().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Search Sessions\u{2026}",
                "Compact All Sessions",
                "End All Sessions",
                "Start Sessions in All Tabs"
            ]
        );
        assert!(sessions.items().skip(1).all(|i| i.key.is_empty()), "no key");
        let picks: Vec<Option<Pick>> = sessions
            .items()
            .skip(1)
            .map(|i| match i.action {
                ItemAction::Tag(t) => from_tag(t).and_then(session_pick),
                _ => None,
            })
            .collect();
        assert_eq!(
            picks,
            [
                Some(Pick::CompactAll),
                Some(Pick::EndAll),
                Some(Pick::StartAll)
            ]
        );
        assert!(titles.iter().all(|t| !t.contains("Claude")));
        // The older items keep their tags.
        assert_eq!(tag(MenuCmd::CommandHelp), 31);
        assert_eq!(tag(MenuCmd::StartAllSessions), 34);
        assert_eq!(session_pick(MenuCmd::Quit), None);
    }

    fn facts(id: &str) -> crate::claude_sessions::TabFacts {
        crate::claude_sessions::TabFacts {
            id: id.into(),
            shell_tab: true,
            local: true,
            ..Default::default()
        }
    }

    /// Rule 1972: the Sessions menu shows the mark's counts, greys a row that does nothing with its reason, and leaves
    /// Settings to the Flare menu; each item picks the mark's own row.
    #[test]
    fn the_sessions_menu_has_the_marks_counts_and_reasons() {
        use crate::claude_sessions::{self as cs, Pick};
        let mut a = facts("a");
        a.claude = true;
        a.polled = true;
        a.at_prompt = true;
        let mut b = a.clone();
        b.id = "b".into();
        b.busy = true;
        let rows = cs::mark_rows(&[a, b], &[], &[], "\u{21e7}\u{2318}H", "\u{2318},");
        let (items, paths) = sessions_items(&rows);
        let shown: Vec<(&str, &str, bool)> = items
            .iter()
            .map(|i| (i.title.as_str(), i.hint.as_str(), i.enabled))
            .collect();
        assert_eq!(
            shown,
            [
                ("Compact All Sessions", "1 now, 1 later", true),
                ("End All Sessions", "2", true),
                ("Start Sessions in All Tabs", cs::NO_IDLE_SHELL, false),
                ("Remote Control", cs::NONE_RUNNING, false),
                ("Search Sessions\u{2026}", "", true),
            ]
        );
        assert!(items[3].children.is_empty(), "no session, no submenu");
        let picks: Vec<Option<Pick>> = items
            .iter()
            .map(|i| i.id.and_then(|n| Pick::of_path(&paths[n])))
            .collect();
        assert_eq!(
            picks,
            [
                Some(Pick::CompactAll),
                Some(Pick::EndAll),
                Some(Pick::StartAll),
                None,
                Some(Pick::Search)
            ]
        );
        let empty = cs::mark_rows(&[], &[], &[], "", "");
        let (items, _) = sessions_items(&empty);
        assert!(
            items[..4].iter().all(|i| !i.enabled),
            "nothing to do: all greyed but the search"
        );
        assert_eq!(items[0].hint, cs::NONE_RUNNING);
    }

    /// Rule 1972: the Remote Control row is a submenu: "All Sessions" mixed while some are on, and a ticked item per
    /// session, each picking the mark's flyout row.
    #[test]
    fn the_sessions_menu_has_the_remote_control_submenu() {
        use crate::claude_sessions::{self as cs, RcPick, RcSession};
        use crate::remote_control::{Check, RowView, Tone};
        use flare_win::menu_spec::Tick;
        let view = |on: bool| RowView {
            check: if on { Check::Ticked } else { Check::Empty },
            on,
            acts: true,
            enabled: true,
            word: if on { "On" } else { "" },
            tone: Tone::Plain,
        };
        let rc = [
            RcSession {
                id: "a".into(),
                title: "proj".into(),
                view: view(true),
            },
            RcSession {
                id: "b".into(),
                title: "docs".into(),
                view: view(false),
            },
        ];
        let rows = cs::mark_rows(&[], &[], &rc, "", "");
        let (items, paths) = sessions_items(&rows);
        let head = items
            .iter()
            .find(|i| i.title == cs::RC_HEAD)
            .expect("the Remote Control item");
        assert!(head.separator_before);
        assert_eq!(head.id, None, "it only opens its submenu");
        assert!(head.enabled);
        assert_eq!(head.hint, "1 of 2");
        let kids: Vec<(&str, Tick)> = head
            .children
            .iter()
            .map(|c| (c.title.as_str(), c.tick))
            .collect();
        assert_eq!(
            kids,
            [
                ("All Sessions", Tick::Mixed),
                ("proj", Tick::On),
                ("docs", Tick::Off)
            ]
        );
        let picks: Vec<Option<RcPick>> = head
            .children
            .iter()
            .map(|c| c.id.and_then(|n| RcPick::of_path(&paths[n])))
            .collect();
        assert_eq!(
            picks,
            [
                Some(RcPick::All),
                Some(RcPick::Tab("a".into())),
                Some(RcPick::Tab("b".into()))
            ]
        );
    }

    #[test]
    fn the_standard_shortcuts_are_there() {
        let bar = main_menu();
        let cases = [
            ("Settings\u{2026}", ",", Mods::CMD),
            ("Hide Flare", "h", Mods::CMD),
            ("Hide Others", "h", Mods::CMD_OPTION),
            ("Quit Flare", "q", Mods::CMD),
            ("New Tab", "t", Mods::CMD),
            ("Close Tab", "w", Mods::CMD),
            ("Copy", "c", Mods::CMD),
            ("Paste", "v", Mods::CMD),
            ("Paste as Plain Text", "v", Mods::CMD_SHIFT),
            ("Select All", "a", Mods::CMD),
            ("Find\u{2026}", "f", Mods::CMD),
            ("Find a Tab\u{2026}", "k", Mods::CMD_SHIFT),
            ("Zoom In", "+", Mods::CMD),
            ("Zoom Out", "-", Mods::CMD),
            ("Actual Size", "0", Mods::CMD),
            ("Enter Full Screen", "f", Mods::CTRL_CMD),
            ("Minimize", "m", Mods::CMD),
            ("Show Previous Tab", "{", Mods::CMD),
            ("Show Next Tab", "}", Mods::CMD),
            ("Tab 1", "1", Mods::CMD),
            ("Tab 9", "9", Mods::CMD),
            ("Reopen Closed Tab", "t", Mods::CMD_SHIFT),
            ("New Tab in Folder\u{2026}", "n", Mods::CMD_SHIFT),
            ("New Tab on Machine\u{2026}", "r", Mods::CMD_SHIFT),
            ("Browser Panel", "l", Mods::CMD_SHIFT),
            ("Show Folder in Finder", "e", Mods::CMD_SHIFT),
            ("Search Sessions\u{2026}", "h", Mods::CMD_SHIFT),
            ("Second Shell", "j", Mods::CMD_SHIFT),
        ];
        for (title, key, mods) in cases {
            let i = find(&bar, title);
            assert_eq!((i.key.as_str(), i.mods), (key, mods), "{title}");
        }
    }

    #[test]
    fn every_key_item_is_the_chord_or_terminal_key_it_names() {
        let c = mac();
        let chords = [
            (MenuCmd::Settings, ChordId::Settings),
            (MenuCmd::NewTab, ChordId::NewTab),
            (MenuCmd::CloseTab, ChordId::CloseTab),
            (MenuCmd::Find, ChordId::Find),
            (MenuCmd::FindTab, ChordId::FindTab),
            (MenuCmd::ZoomIn, ChordId::ZoomIn),
            (MenuCmd::ZoomOut, ChordId::ZoomOut),
            (MenuCmd::ZoomReset, ChordId::ZoomReset),
            (MenuCmd::FullScreen, ChordId::Fullscreen),
            (MenuCmd::PrevTab, ChordId::NextTab),
            (MenuCmd::NextTab, ChordId::NextTab),
            (MenuCmd::ReopenTab, ChordId::ReopenTab),
            (MenuCmd::NewTabIn, ChordId::NewTabIn),
            (MenuCmd::RemoteTab, ChordId::RemoteTab),
            (MenuCmd::Browser, ChordId::Browser),
            (MenuCmd::OpenFolder, ChordId::OpenFolder),
            (MenuCmd::SearchSessions, ChordId::SearchSessions),
            (MenuCmd::SecondShell, ChordId::Drawer),
        ];
        for (cmd, id) in chords {
            let e = key_event(cmd).expect("a key item");
            assert_eq!(chord_of(&e, &c), Some(id), "{cmd:?}");
        }
        for n in 1..=9 {
            let e = key_event(MenuCmd::Tab(n)).expect("a key item");
            assert_eq!(chord_of(&e, &c), Some(ChordId::JumpTab), "tab {n}");
            assert_eq!(e.key.parse::<u8>().ok(), Some(n));
        }
        // Copy, paste and select all are the terminal's keys, never chords.
        let term = [
            (MenuCmd::Copy, true, TermKeyAction::Copy),
            (MenuCmd::Paste, false, TermKeyAction::Paste),
            (MenuCmd::PastePlain, false, TermKeyAction::PastePlain),
            (MenuCmd::SelectAll, false, TermKeyAction::SelectAll),
        ];
        for (cmd, sel, action) in term {
            let e = key_event(cmd).expect("a key item");
            assert_eq!(chord_of(&e, &c), None, "{cmd:?}");
            assert_eq!(term_action(&e, sel), action, "{cmd:?}");
        }
    }

    #[test]
    fn no_key_item_is_a_chord_on_windows() {
        // The menu is Mac only; its Cmd keys mean nothing to the Windows table.
        let w = KeyContext {
            help: true,
            ..KeyContext::default()
        };
        for cmd in ALL {
            if let Some(e) = key_event(cmd) {
                assert_eq!(chord_of(&e, &w), None, "{cmd:?}");
            }
        }
    }

    #[test]
    fn the_shown_shortcut_is_the_keymaps_label() {
        use flare_tabs::keymap::key_label_on;
        let bar = main_menu();
        let shown = |title: &str| {
            let i = find(&bar, title);
            format!("{}{}", i.mods.glyphs(), i.key.to_uppercase())
        };
        let label = |id| key_label_on(KeyOs::Mac, id, false);
        assert_eq!(shown("New Tab"), label(ChordId::NewTab));
        assert_eq!(shown("Close Tab"), label(ChordId::CloseTab));
        assert_eq!(shown("Settings\u{2026}"), label(ChordId::Settings));
        assert_eq!(shown("Find\u{2026}"), label(ChordId::Find));
        assert_eq!(shown("Find a Tab\u{2026}"), label(ChordId::FindTab));
        assert_eq!(shown("Zoom In"), label(ChordId::ZoomIn));
        assert_eq!(shown("Zoom Out"), label(ChordId::ZoomOut));
        assert_eq!(shown("Actual Size"), label(ChordId::ZoomReset));
        assert_eq!(shown("Enter Full Screen"), label(ChordId::Fullscreen));
        assert_eq!(shown("Reopen Closed Tab"), label(ChordId::ReopenTab));
        assert_eq!(shown("New Tab in Folder\u{2026}"), label(ChordId::NewTabIn));
        assert_eq!(
            shown("New Tab on Machine\u{2026}"),
            label(ChordId::RemoteTab)
        );
        assert_eq!(shown("Browser Panel"), label(ChordId::Browser));
        assert_eq!(shown("Show Folder in Finder"), label(ChordId::OpenFolder));
        assert_eq!(
            shown("Search Sessions\u{2026}"),
            label(ChordId::SearchSessions)
        );
        assert_eq!(shown("Second Shell"), label(ChordId::Drawer));
    }

    #[test]
    fn every_tag_names_its_command_and_every_command_has_one_item() {
        let bar = main_menu();
        let tags: Vec<isize> = bar
            .iter()
            .flat_map(|m| m.items())
            .filter_map(|i| match i.action {
                ItemAction::Tag(t) => Some(t),
                _ => None,
            })
            .collect();
        for cmd in ALL {
            let t = tag(cmd);
            assert!(t > 0, "{cmd:?}");
            assert_eq!(from_tag(t), Some(cmd));
            assert_eq!(tags.iter().filter(|x| **x == t).count(), 1, "{cmd:?}");
        }
        assert_eq!(tags.len(), ALL.len());
        assert_eq!(from_tag(0), None);
        assert_eq!(from_tag(ALL.len() as isize + 1), None);
    }

    #[test]
    fn the_standard_items_send_appkits_own_actions() {
        let bar = main_menu();
        let sel = |title: &str| match &find(&bar, title).action {
            ItemAction::Selector(s) => *s,
            other => panic!("{title}: {other:?}"),
        };
        assert_eq!(sel("About Flare"), "orderFrontStandardAboutPanel:");
        assert_eq!(sel("Hide Flare"), "hide:");
        assert_eq!(sel("Hide Others"), "hideOtherApplications:");
        assert_eq!(sel("Show All"), "unhideAllApplications:");
        assert_eq!(sel("Minimize"), "performMiniaturize:");
        assert_eq!(sel("Zoom"), "performZoom:");
        assert_eq!(sel("Bring All to Front"), "arrangeInFront:");
        assert_eq!(find(&bar, "Services").action, ItemAction::Services);
    }

    #[test]
    fn no_key_is_used_twice_and_no_title_has_an_em_dash() {
        let bar = main_menu();
        let mut seen = std::collections::HashSet::new();
        for i in bar.iter().flat_map(|m| m.items()) {
            assert!(!i.title.contains('\u{2014}'), "{}", i.title);
            if !i.key.is_empty() {
                let k = (i.key.clone(), i.mods.glyphs());
                // Hide and Hide Others share the letter with different modifiers.
                assert!(seen.insert(k.clone()), "{} repeats {k:?}", i.title);
            }
        }
    }
}
