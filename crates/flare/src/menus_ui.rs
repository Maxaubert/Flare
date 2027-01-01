//! places and tab menus, TipHost (Task 26).
//!
//! Sources: `tabMenus.tsx`, `Tooltips.tsx`. Pure data; the controller
//! (Task 30) turns the rows into Slint structs and shows the panels.
#![allow(dead_code)] // the controller (Task 30) is the caller

use crate::computer_look::ComputerIcon;
use crate::git_marks::PrLink;
use crate::remote_control::Check;
use flare_settings::kv::PrefStore;
use flare_settings::new_tab::{RECENT_SHOWN_DEFAULT, hide_open_folders, recent_shown};
use flare_settings::recent_roots::{
    pinned_roots, recent_labels, recent_roots, starter_fill, toggle_pin,
};
use flare_surfaces::page_look::{PageLook, PageSize, Scheme};
use flare_tabs::places::place_rows;
use flare_tabs::tip_place::{BoxF, TIP_SHOW_MS, TIP_WARM_MS, TipKind, TipSide, TipSpot, place_tip};
use flare_win::openers::REVEAL_LABEL;

/// The glyph names a menu row may name, and the path each is drawn with (`ui/glyphs.slint`).
pub const GLYPH_FOLDER_FILL: &str = "folder-fill";
pub const GLYPH_PIN: &str = "pin";
pub const GLYPH_COPY: &str = "menu-copy";
pub const GLYPH_CLOSE: &str = "menu-close";
/// The terminal menu's glyphs (Milestone 5, PT `MenuIcon.tsx`).
pub const GLYPH_OPEN: &str = "menu-open";
pub const GLYPH_PASTE: &str = "menu-paste";
pub const GLYPH_LINK: &str = "menu-link";
pub const GLYPH_FOLDER: &str = "menu-folder";
pub const GLYPH_FILE: &str = "menu-file";
pub const GLYPH_FIND: &str = "menu-find";
pub const GLYPH_HELP: &str = "menu-help";
/// The sidebar's menus (2026-12-26).
pub const GLYPH_CLOUD: &str = "menu-cloud";
/// A computer's icons beside the logos and the cloud (`computer_look`).
pub const GLYPH_DESKTOP: &str = "menu-desktop";
pub const GLYPH_LAPTOP: &str = "menu-laptop";
pub const GLYPH_MINI_PC: &str = "menu-mini-pc";
pub const GLYPH_SERVER: &str = "menu-server";
pub const GLYPH_HOME: &str = "menu-home";
pub const GLYPH_HISTORY: &str = "menu-history";
pub const GLYPH_RENAME: &str = "menu-rename";
pub const GLYPH_REOPEN: &str = "menu-reopen";
pub const GLYPH_SECOND_LINE: &str = "menu-second-line";
pub const GLYPH_HIDE_SIDE: &str = "menu-hide-side";
pub const GLYPH_SHOW_SIDE: &str = "menu-show-side";
pub const GLYPH_SESSION: &str = "menu-session";
pub const GLYPH_COMPACT: &str = "menu-compact";
pub const GLYPH_FORK: &str = "menu-fork";
pub const GLYPH_END: &str = "menu-end";
pub const GLYPH_START: &str = "menu-start";
pub const GLYPH_TERMINAL: &str = "menu-terminal";
pub const GLYPH_WORKTREE: &str = "menu-worktree";
pub const GLYPH_COG: &str = "menu-cog";
/// The Surfaces rows: a side pane and a diff page.
pub const GLYPH_PANEL: &str = "menu-panel";
pub const GLYPH_CHANGES: &str = "menu-changes";
/// The tab badges (plugins phase 1), one per `flare_ctl::decor::BADGE_ICONS` name.
pub const GLYPH_BADGE_PHONE: &str = "badge-phone";
pub const GLYPH_BADGE_GLOBE: &str = "badge-globe";
pub const GLYPH_BADGE_BELL: &str = "badge-bell";
pub const GLYPH_BADGE_MIC: &str = "badge-mic";
pub const GLYPH_BADGE_EYE: &str = "badge-eye";
pub const GLYPH_BADGE_MOON: &str = "badge-moon";
pub const GLYPH_BADGE_LOCK: &str = "badge-lock";
pub const GLYPH_BADGE_BOLT: &str = "badge-bolt";
pub const GLYPH_BADGE_STAR: &str = "badge-star";
pub const GLYPH_BADGE_PLUS: &str = "badge-plus";
pub const GLYPH_BADGE_PIN: &str = "badge-pin";
/// Settings > Machines' ⋯ menu (rule 1281): Test (a pulse line) and Remove (the Plugins page's trash).
pub const GLYPH_TEST: &str = "menu-test";
pub const GLYPH_TRASH: &str = "menu-trash";
/// The web bar's More menu (rule 1389): "Draw arrow" wears the arrow its old button drew.
pub const GLYPH_POINT_ARROW: &str = "point-arrow";
/// A remote machine's system (remote sessions PR 7): filled logos on the 24-unit box.
pub const GLYPH_LOGO_MAC: &str = "logo-mac";
pub const GLYPH_LOGO_PC: &str = "logo-pc";
/// Tux, for an SSH host found to run Linux (rule 1278); its eyes are holes under the even-odd rule.
pub const GLYPH_LOGO_LINUX: &str = "logo-linux";

/// The glyph a badge icon is drawn with, for a built-in badge name (`flare_ctl::decor::BADGE_ICONS`).
pub fn badge_glyph(icon: &str) -> Option<&'static str> {
    Some(match icon {
        "phone" => GLYPH_BADGE_PHONE,
        "globe" => GLYPH_BADGE_GLOBE,
        "bell" => GLYPH_BADGE_BELL,
        "mic" => GLYPH_BADGE_MIC,
        "eye" => GLYPH_BADGE_EYE,
        "moon" => GLYPH_BADGE_MOON,
        "lock" => GLYPH_BADGE_LOCK,
        "bolt" => GLYPH_BADGE_BOLT,
        "star" => GLYPH_BADGE_STAR,
        "plus" => GLYPH_BADGE_PLUS,
        "pin" => GLYPH_BADGE_PIN,
        _ => return None,
    })
}

/// The SVG path of a glyph name (24-unit viewbox), as `ui/glyphs.slint` holds it.
pub fn glyph_path(name: &str) -> &'static str {
    match name {
        GLYPH_FOLDER_FILL => "M2.5 5.5h6.2l2 2.6h10.8v10.4H2.5z",
        GLYPH_PIN => "M15 3l6 6-3 1-4 4 .5 4.5L10 14l-6 6-1-1 6-6-4.5-4.5L9 8l4-4z",
        GLYPH_COPY => "M8 8h12v12H8zM16 8V4H4v12h4",
        GLYPH_CLOSE => "M7 7l10 10M17 7L7 17",
        GLYPH_OPEN => "M14 4h6v6M20 4l-9 9M18 13v6a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h6",
        GLYPH_PASTE => "M9 3.5h6v3H9zM7 5H4.5v15.5h15V5H17",
        GLYPH_LINK => {
            "M9 15l6-6M7.5 10.5l-2 2a3.5 3.5 0 0 0 5 5l2-2M16.5 13.5l2-2a3.5 3.5 0 0 0-5-5l-2 2"
        }
        GLYPH_FOLDER => "M2.5 5.5h6.2l2 2.6h10.8v10.4H2.5z",
        GLYPH_FILE => "M7 3.5h7l4 4V20.5H7zM14 3.5V8h4",
        GLYPH_FIND => "M10.5 4.5a6 6 0 1 0 0 12 6 6 0 0 0 0-12zM15 15l5 5",
        GLYPH_HELP => {
            "M12 3.8a8.2 8.2 0 1 0 0 16.4 8.2 8.2 0 0 0 0-16.4zM9.6 9.4a2.5 2.5 0 1 1 3.7 2.2c-.8.5-1.3 1-1.3 1.9M12 16.6v.01"
        }
        GLYPH_DESKTOP => "M3.5 4.5h17v11.5h-17zM12 16v4M8 20h8",
        GLYPH_LAPTOP => "M5 5.5h14v10H5zM2.5 19h19",
        GLYPH_MINI_PC => "M4 8h16v8H4zM7.5 12h4M16.5 12v.01M6.5 16v2.5M17.5 16v2.5",
        GLYPH_SERVER => "M4 4h16v7H4zM4 13h16v7H4zM7.5 7.5v.01M7.5 16.5v.01",
        GLYPH_HOME => "M3.5 11.5L12 4l8.5 7.5M6 9.5V20h12V9.5M10 20v-5.5h4V20",
        GLYPH_CLOUD => "M7 18.5h10a4 4 0 0 0 .7-7.94A6 6 0 0 0 6.2 9.6 4.5 4.5 0 0 0 7 18.5z",
        GLYPH_HISTORY => "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 7.5V12l3.2 2",
        GLYPH_RENAME => {
            "M4.5 19.5l.9-3.8L15.8 5.3a1.6 1.6 0 0 1 2.3 0l.6.6a1.6 1.6 0 0 1 0 2.3L8.3 18.6zM13.8 7.3l2.9 2.9"
        }
        GLYPH_REOPEN => "M4 9.5h10.5a5 5 0 0 1 0 10H9M8 5.5l-4 4 4 4",
        GLYPH_SECOND_LINE => "M4 8h16M4 15.5h9",
        GLYPH_HIDE_SIDE => "M4.5 5h15v14h-15zM10.5 5v14M17 9.5L14.5 12l2.5 2.5",
        GLYPH_SHOW_SIDE => "M4.5 5h15v14h-15zM10.5 5v14M14.5 9.5L17 12l-2.5 2.5",
        GLYPH_SESSION => "M4 5h16v11h-8.5L7.5 20v-4H4z",
        GLYPH_COMPACT => "M4.5 4.5l5.5 5.5M10 5.5V10H5.5M19.5 19.5L14 14M14 18.5V14h4.5",
        GLYPH_FORK => "M7 4v16M7 13.5c6.5 0 10-1.5 10-8M13.5 8.5L17 5l3.5 3.5",
        GLYPH_END => "M7 7h10v10H7z",
        GLYPH_TERMINAL => "M5 7l5 5-5 5M12 17h7",
        GLYPH_START => "M8 5.5l10.5 6.5L8 18.5z",
        GLYPH_WORKTREE => {
            "M7 7.5v9M17 9.5c0 4.5-10 2-10 7M9 5.5a2 2 0 1 1-4 0a2 2 0 1 1 4 0zM9 18.5a2 2 0 1 1-4 0a2 2 0 1 1 4 0zM19 7.5a2 2 0 1 1-4 0a2 2 0 1 1 4 0z"
        }
        GLYPH_COG => {
            "M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0z M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"
        }
        GLYPH_PANEL => {
            "M4.5 5h15a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1h-15a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM14.5 5v14"
        }
        GLYPH_CHANGES => {
            "M6 3.5h12a1.5 1.5 0 0 1 1.5 1.5v14a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 19V5A1.5 1.5 0 0 1 6 3.5zM12 7.5v5M9.5 10h5M9.5 16h5"
        }
        GLYPH_BADGE_PHONE => {
            "M6 3.5h7a1.5 1.5 0 0 1 1.5 1.5v14a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 19V5A1.5 1.5 0 0 1 6 3.5zM8.5 17.5h2M17.5 9a3.5 3.5 0 0 1 0 6M20 6.5a7 7 0 0 1 0 11"
        }
        GLYPH_BADGE_GLOBE => {
            "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM3.5 12h17M12 3.5a3.8 8.5 0 0 1 0 17a3.8 8.5 0 0 1 0-17z"
        }
        GLYPH_BADGE_BELL => "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4",
        GLYPH_BADGE_MIC => {
            "M9 6a3 3 0 0 1 6 0v5a3 3 0 0 1-6 0zM5.5 11a6.5 6.5 0 0 0 13 0M12 17.5v3"
        }
        GLYPH_BADGE_EYE => {
            "M2.5 12C5 7.7 8.2 5.5 12 5.5C15.8 5.5 19 7.7 21.5 12C19 16.3 15.8 18.5 12 18.5C8.2 18.5 5 16.3 2.5 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z"
        }
        GLYPH_BADGE_MOON => "M20 14.5A8.5 8.5 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z",
        GLYPH_BADGE_LOCK => "M5.5 11h13v9.5h-13zM8 11V8a4 4 0 0 1 8 0v3",
        GLYPH_BADGE_BOLT => "M13 2.5L5 13.5h6l-1 8 8-11h-6z",
        GLYPH_BADGE_STAR => {
            "M12 3l2.7 5.6 6.1.8-4.5 4.2 1.1 6.1L12 16.8l-5.4 2.9 1.1-6.1-4.5-4.2 6.1-.8z"
        }
        GLYPH_BADGE_PLUS => "M12 5v14M5 12h14",
        GLYPH_BADGE_PIN => "M15 3l6 6-3 1-4 4 .5 4.5L10 14l-6 6-1-1 6-6-4.5-4.5L9 8l4-4z",
        GLYPH_TEST => "M3 12h4l2.5-6 5 12 2.5-6h4",
        GLYPH_POINT_ARROW => "M18 18L6 6M6 14V6h8",
        GLYPH_TRASH => {
            "M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"
        }
        GLYPH_LOGO_MAC => {
            "M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"
        }
        GLYPH_LOGO_PC => "M3 3h7.5v7.5H3zm10.5 0H21v7.5h-7.5zM3 13.5h7.5V21H3zm10.5 0H21V21h-7.5z",
        GLYPH_LOGO_LINUX => {
            "M12 2c-2.2 0-3.5 1.9-3.5 4.4 0 1.2.2 2-.4 3-.9 1.4-2.6 3.5-2.6 6 0 .9.3 1.6.6 2-.8.4-1.6 1-1.6 1.8 0 1.3 2 1.3 3.4 1.8 1 .4 1.6 1 2.6 1s1.4-.6 1.5-.6h1c.1 0 .5.6 1.5.6s1.6-.6 2.6-1c1.4-.5 3.4-.5 3.4-1.8 0-.8-.8-1.4-1.6-1.8.3-.4.6-1.1.6-2 0-2.5-1.7-4.6-2.6-6-.6-1-.4-1.8-.4-3C15.5 3.9 14.2 2 12 2zm-1.5 4.2c.4 0 .7.5.7 1.1 0 .6-.3 1.1-.7 1.1s-.7-.5-.7-1.1c0-.6.3-1.1.7-1.1zm3 0c.4 0 .7.5.7 1.1 0 .6-.3 1.1-.7 1.1s-.7-.5-.7-1.1c0-.6.3-1.1.7-1.1z"
        }
        _ => "",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuRowData {
    pub label: String,
    pub hint: String,
    /// A glyph name (see [`glyph_path`]); "" for none.
    pub icon: &'static str,
    pub filled_icon: bool,
    /// A machine's system logo (rule 1280): filled in the label's ink (text-soft, text while lit), in the 13 px box
    /// itself, never in the folder colour of `filled_icon`.
    pub logo_icon: bool,
    pub disabled: bool,
    pub trailing_icon: Option<&'static str>,
    pub trailing_filled: bool,
    pub trailing_tip: String,
    /// Starts a new group: a wider gap and a rule above the row (the Surfaces rows of the terminal menu).
    pub group: bool,
    /// A row with a flyout of children (one level): the rows whose `parent` is its index (a plugin's group in the
    /// tab menu, plugins phase 4). It only opens the flyout.
    pub flyout: bool,
    /// The index of the flyout row this row hangs from; -1 for a row of the menu itself.
    pub parent: i32,
    /// A glyph path drawn instead of `icon` when not empty (a plugin's own icon, which is no named glyph).
    pub icon_cmd: String,
    /// A plugin's brand logo drawn in place of the icon (its item in the tab menu, 2026-11-08): the path, filled in the
    /// colour (`#rrggbb`) on a white rounded tile.
    pub logo: Option<(String, String)>,
    /// A pick acts and leaves the menu and its flyouts up (the Remote Control rows, rule 1527).
    pub keep_open: bool,
    /// A tick box in the icon slot (the Remote Control rows, rule 1520).
    pub check: crate::remote_control::Check,
    /// The ink of the hint: plain, progress (accent) or error.
    pub hint_tone: crate::remote_control::Tone,
}

impl MenuRowData {
    pub(crate) fn plain(label: &str) -> Self {
        Self {
            label: label.to_string(),
            hint: String::new(),
            icon: "",
            filled_icon: false,
            logo_icon: false,
            disabled: false,
            trailing_icon: None,
            trailing_filled: false,
            trailing_tip: String::new(),
            group: false,
            flyout: false,
            parent: -1,
            icon_cmd: String::new(),
            logo: None,
            keep_open: false,
            check: crate::remote_control::Check::None,
            hint_tone: crate::remote_control::Tone::Plain,
        }
    }

    /// A row with these words and nothing else (the plugins' rows build on it).
    pub fn labelled(label: &str) -> Self {
        Self::plain(label)
    }
}

pub enum MenuKind {
    Plus,
    /// A tab's own menu, with the values its rows showed when it opened.
    Tab {
        id: String,
        own: TabOwn,
    },
    /// The sidebar's empty space (2026-12-26). Each row carries its `SPACE_*` action.
    Space,
    /// A computer's header in the sidebar: its machine's id, "" for this computer.
    Computer {
        key: String,
    },
    /// The terminal's menu; its rows and picks belong to `TermUi`.
    Term {
        tab: String,
    },
    /// The menu of this tab's second shell; its rows and picks belong to the drawer's own `TermUi`.
    Drawer {
        tab: String,
    },
    /// The menu of a plugin's sidebar section (plugins phase 4): move it up or down, fold it.
    Section {
        sid: String,
    },
    /// Ctrl+Shift+R (rule 1236): the linked machines alone, the + menu's machine rows; a pick opens a tab there.
    Machines,
    /// The web bar's More menu (rule 1389) of this tab's page; each row carries its `WEB_MORE_*` action.
    WebMore {
        tab: String,
    },
    /// The Flare mark's menu (rule 1721): the rows that act on every session, then Settings.
    Sessions,
    /// A row of the side panel's Files view: the tab, the row's place and the folder it was listed in, as they were
    /// when the menu opened. Each row carries its `FILES_*` action.
    Files {
        tab: String,
        rel: String,
        root: std::path::PathBuf,
    },
}

/// The Files view's row menu: what each row does, carried with the row.
pub const FILES_COPY: &str = "files-copy";
pub const FILES_REVEAL: &str = "files-reveal";
pub const FILES_PROMPT: &str = "files-prompt";

/// The menu of a row of the Files view, in order. The last row types into the tab, so it stands in a group of its own.
pub fn files_menu_rows() -> Vec<(MenuRowData, String)> {
    let row = |label: &str, icon: &'static str, action: &str| {
        let mut r = MenuRowData::plain(label);
        r.icon = icon;
        (r, action.to_string())
    };
    let mut prompt = row("Put path in the prompt", GLYPH_PASTE, FILES_PROMPT);
    prompt.0.group = true;
    vec![
        row("Copy path", GLYPH_COPY, FILES_COPY),
        row(REVEAL_LABEL, GLYPH_FOLDER, FILES_REVEAL),
        prompt,
    ]
}

/// The web bar's More menu (rule 1389): what each row does, carried with the row (its words change with the state, so
/// a pick never goes by them).
pub const WEB_MORE_OPEN: &str = "open-in-browser";
pub const WEB_MORE_DRAW: &str = "draw-arrow";
pub const WEB_MORE_STOP_DRAW: &str = "stop-drawing";
/// Before the size's name (`PageSize::name`) and the colours' (`Scheme::name`).
pub const WEB_MORE_SIZE_PREFIX: &str = "page-size:";
pub const WEB_MORE_SCHEME_PREFIX: &str = "page-colours:";
pub const WEB_MORE_ROTATE: &str = "rotate-page";
/// The rows' words. "Open in browser" is `launcher::open_in_label`'s for a page.
pub const WEB_MORE_OPEN_LABEL: &str = "Open in browser";
pub const WEB_MORE_DRAW_LABEL: &str = "Draw arrow";
pub const WEB_MORE_STOP_LABEL: &str = "Stop drawing the arrow";
pub const WEB_MORE_SIZE_LABEL: &str = "Page size";
pub const WEB_MORE_ROTATE_LABEL: &str = "Rotate";
pub const WEB_MORE_SCHEME_LABEL: &str = "Colours";

/// The web bar's More menu (rule 1389), in order: "Open in browser" when the page is a web address to hand on
/// (`open_in`, rule 1388), then "Draw arrow" when the draw mode is offered (`draw`: Some, rule 256), which says "Stop
/// drawing the arrow" while it is on, then the page's size, "Rotate" (left out on the panel's own size) and its colours
/// (`look`). `locked`: a pop-up is open, so the page behind it must not move (rule 251) and those three are greyed. A row
/// with nothing to do is left out; a new row is one more push here.
pub fn web_more_rows(
    open_in: bool,
    draw: Option<bool>,
    look: PageLook,
    locked: bool,
) -> Vec<(MenuRowData, String)> {
    let mut rows = Vec::new();
    if open_in {
        let mut row = MenuRowData::plain(WEB_MORE_OPEN_LABEL);
        row.icon = GLYPH_OPEN;
        rows.push((row, WEB_MORE_OPEN.to_string()));
    }
    if let Some(active) = draw {
        let (label, action) = if active {
            (WEB_MORE_STOP_LABEL, WEB_MORE_STOP_DRAW)
        } else {
            (WEB_MORE_DRAW_LABEL, WEB_MORE_DRAW)
        };
        let mut row = MenuRowData::plain(label);
        row.icon = GLYPH_POINT_ARROW;
        rows.push((row, action.to_string()));
    }
    let mut size = MenuRowData::plain(WEB_MORE_SIZE_LABEL);
    size.icon = GLYPH_PANEL;
    size.group = !rows.is_empty();
    let sizes = PageSize::ALL.map(|s| {
        let action = format!("{WEB_MORE_SIZE_PREFIX}{}", s.name());
        (s.label(), s == look.size, action)
    });
    push_choice(&mut rows, size, &sizes, locked);
    if look.size != PageSize::Fit {
        let mut row = MenuRowData::plain(WEB_MORE_ROTATE_LABEL);
        row.check = if look.rotated {
            Check::Ticked
        } else {
            Check::Empty
        };
        row.disabled = locked;
        rows.push((row, WEB_MORE_ROTATE.to_string()));
    }
    let mut colours = MenuRowData::plain(WEB_MORE_SCHEME_LABEL);
    colours.icon = GLYPH_BADGE_MOON;
    let schemes = Scheme::ALL.map(|s| {
        let action = format!("{WEB_MORE_SCHEME_PREFIX}{}", s.name());
        (s.label(), s == look.scheme, action)
    });
    push_choice(&mut rows, colours, &schemes, locked);
    rows
}

/// `head` and its flyout of `choices` (the words, whether it is the one in use, the action), the one in use ticked.
/// `locked`: `head` alone, greyed.
fn push_choice(
    rows: &mut Vec<(MenuRowData, String)>,
    mut head: MenuRowData,
    choices: &[(&str, bool, String)],
    locked: bool,
) {
    let parent = i32::try_from(rows.len()).unwrap_or(i32::MAX);
    head.flyout = !locked;
    head.disabled = locked;
    rows.push((head, String::new()));
    if locked {
        return;
    }
    for (label, on, action) in choices {
        let mut row = MenuRowData::plain(label);
        row.parent = parent;
        row.check = if *on { Check::Ticked } else { Check::Unpicked };
        rows.push((row, action.clone()));
    }
}

/// The page's size and colours after a pick of `action` in the web bar's More menu. None: the action is another one, or
/// the page has that already.
pub fn web_more_look(old: PageLook, action: &str) -> Option<PageLook> {
    let new = if action == WEB_MORE_ROTATE {
        old.turned()
    } else if let Some(name) = action.strip_prefix(WEB_MORE_SIZE_PREFIX) {
        old.picked(PageSize::parse(name)?)
    } else {
        PageLook {
            scheme: Scheme::parse(action.strip_prefix(WEB_MORE_SCHEME_PREFIX)?)?,
            ..old
        }
    };
    (new != old).then_some(new)
}

/// The machine menu's note when no machine is linked yet (rule 1236).
pub const NO_MACHINES: &str = "No linked machines yet";

/// Ctrl+Shift+R's menu (rule 1236): the + menu's machine rows, each carrying its machine like there; with no machine
/// linked, one disabled note.
pub fn machine_menu_rows(machines: &[crate::machines::Machine]) -> Vec<(MenuRowData, String)> {
    let mut rows = machine_rows(machines);
    if rows.is_empty() {
        let mut note = MenuRowData::plain(NO_MACHINES);
        note.icon = GLYPH_LINK;
        note.disabled = true;
        rows.push((note, String::new()));
    }
    rows
}

/// Settings > Machines' ⋯ menu of one machine (rule 1281), each row with the choice it makes: Test (a pulse line),
/// then Remove (the trash) in a group of its own, in the same ink. A computer that reaches this one (`incoming`) has no
/// link to test from here: Remove alone.
pub fn machine_action_rows(incoming: bool) -> Vec<(MenuRowData, &'static str)> {
    use flare_settings::page::machines::{REMOVE_CHOICE, TEST_CHOICE};
    let mut rows = Vec::new();
    if !incoming {
        let mut test = MenuRowData::plain("Test");
        test.icon = GLYPH_TEST;
        rows.push((test, TEST_CHOICE));
    }
    let mut remove = MenuRowData::plain("Remove");
    remove.icon = GLYPH_TRASH;
    remove.group = !rows.is_empty();
    rows.push((remove, REMOVE_CHOICE));
    rows
}

/// The folder menu's first row: the folder picker, then a tab there (2026-10-27).
pub const CHOOSE_FOLDER: &str = "Choose a folder\u{2026}";

/// The words of the row with the linked computers in its flyout, and of the other fixed rows of the sidebar's menus.
pub const CLOUD_COMPUTER: &str = "Cloud computer";
pub const REOPEN_TAB: &str = "Reopen closed tab";
/// Opens the session search. Not "History": that reads like the recent folders beside it (Max, 2026-12-26).
pub const FIND_SESSION: &str = "Find a session\u{2026}";
/// The row with the unpinned recent folders in its flyout.
pub const RECENT_FOLDERS: &str = "Recent folders";
pub const NEW_TAB: &str = "New tab";
pub const SECOND_LINE: &str = "Second line";
pub const HIDE_SIDEBAR: &str = "Hide sidebar";
pub const SHOW_SIDEBAR: &str = "Show sidebar";
pub const SETTINGS: &str = "Settings";
/// A linked computer that does not answer.
pub const OFFLINE: &str = "Offline";

/// What the fixed rows of the folder menu and of the empty space's menu carry: a NUL first, as in [`MACHINE_ROW`], so no
/// folder's path is ever read as one and a pick never goes by a row's place or words.
pub const ROW_CHOOSE: &str = "\u{0}choose";
pub const ROW_REOPEN: &str = "\u{0}reopen";
pub const ROW_FIND_SESSION: &str = "\u{0}find-session";
pub const ROW_NEW_TAB: &str = "\u{0}new-tab";
pub const ROW_SIDEBAR: &str = "\u{0}sidebar";
pub const ROW_SETTINGS: &str = "\u{0}settings";
/// Before the word of the second line's choice (`TabLine::word`).
pub const ROW_LINE: &str = "\u{0}line:";

/// What a machine's row in the + menu carries instead of a folder (remote sessions PR 7): this mark, then the machine's
/// id. A NUL starts it, so no folder's path is ever read as one.
pub const MACHINE_ROW: &str = "\u{0}machine:";

/// The words of the row that makes a new git worktree and opens a tab in it: a row of a tab's menu, a flyout of folders
/// in the folder menu.
pub const NEW_WORKTREE: &str = "New worktree tab";

/// What a folder in the "New worktree tab" flyout carries: this mark, then the folder. A NUL starts it, as in
/// [`MACHINE_ROW`], so its pick is never read as "open a tab there".
pub const WORKTREE_ROW: &str = "\u{0}worktree:";

/// The folder whose repository gets the new worktree, for a row of the "New worktree tab" flyout.
pub fn worktree_of_row(path: &str) -> Option<&str> {
    path.strip_prefix(WORKTREE_ROW)
}

/// The machine a + menu row opens a shell on, for a machine's row.
pub fn machine_of_row(path: &str) -> Option<&str> {
    path.strip_prefix(MACHINE_ROW)
}

/// Whether a row of the folder menu stands for a folder of this computer: a NUL starts every path that is none.
pub fn is_folder_row(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('\u{0}')
}

/// What a tab that the person opens is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenAs {
    /// As "New tabs open in" says.
    Set,
    Chat,
    Terminal,
}

pub const OPEN_IN_CHAT: &str = "Open in Chat";
pub const OPEN_IN_TERMINAL: &str = "Open in Terminal";

/// The small menu of a folder: always both, in this order, whatever the setting says.
pub fn open_in_rows() -> Vec<(MenuRowData, OpenAs)> {
    let row = |label: &str, icon: &'static str, how: OpenAs| {
        let mut row = MenuRowData::plain(label);
        row.icon = icon;
        (row, how)
    };
    vec![
        row(OPEN_IN_CHAT, GLYPH_SESSION, OpenAs::Chat),
        row(OPEN_IN_TERMINAL, GLYPH_TERMINAL, OpenAs::Terminal),
    ]
}

/// Puts a computer's icon on its row: a logo filled, a device in lines.
fn wear_computer(row: &mut MenuRowData, icon: ComputerIcon) {
    row.icon_cmd = glyph_path(icon.glyph()).to_string();
    row.logo_icon = icon.is_logo();
}

/// What each row of a computer's menu does (2026-12-26); an icon's row carries the prefix and the icon's word, none for
/// Automatic.
pub const COMPUTER_RENAME: &str = "computer-rename";
pub const COMPUTER_ICON_PREFIX: &str = "computer-icon:";

/// The menu of a computer's header in the sidebar. `picked` is the icon chosen for it, `system` the logo of its system.
pub fn computer_menu_rows(
    picked: Option<ComputerIcon>,
    system: Option<ComputerIcon>,
) -> Vec<(MenuRowData, String)> {
    let mut rename = MenuRowData::plain("Rename");
    rename.icon = GLYPH_RENAME;
    let mut head = MenuRowData::plain("Change icon");
    match picked.or(system) {
        Some(i) => wear_computer(&mut head, i),
        None => head.icon = GLYPH_DESKTOP,
    }
    let mut rows = vec![(rename, COMPUTER_RENAME.to_string())];
    let choices: Vec<(&str, bool, String)> = std::iter::once((
        "Automatic",
        picked.is_none(),
        COMPUTER_ICON_PREFIX.to_string(),
    ))
    .chain(ComputerIcon::ALL.map(|i| {
        let action = format!("{COMPUTER_ICON_PREFIX}{}", i.word());
        (i.label(), picked == Some(i), action)
    }))
    .collect();
    push_choice(&mut rows, head, &choices, false);
    let icons = std::iter::once(system).chain(ComputerIcon::ALL.map(Some));
    for ((row, _), icon) in rows.iter_mut().skip(2).zip(icons) {
        match icon {
            Some(i) => wear_computer(row, i),
            // Its system is not known: nothing is drawn for it.
            None => row.icon = GLYPH_HELP,
        }
    }
    rows
}

/// One row for each linked computer: its icon and its name. A pick opens the folder window on it (rule 1282).
fn machine_rows(machines: &[crate::machines::Machine]) -> Vec<(MenuRowData, String)> {
    machines
        .iter()
        .map(|m| {
            let mut row = MenuRowData::plain(&m.name);
            if let Some(i) = m.look() {
                wear_computer(&mut row, i);
            } else {
                row.icon = GLYPH_LINK;
            }
            (row, format!("{MACHINE_ROW}{}", m.id))
        })
        .collect()
}

/// The row "Cloud computer" with the linked computers in its flyout, to stand at `at` in its menu. None linked: no row.
fn cloud_rows(machines: &[crate::machines::Machine], at: usize) -> Vec<(MenuRowData, String)> {
    let mut rows = machine_rows(machines);
    if rows.is_empty() {
        return rows;
    }
    for (row, _) in &mut rows {
        row.parent = i32::try_from(at).unwrap_or(i32::MAX);
    }
    let mut head = MenuRowData::plain(CLOUD_COMPUTER);
    head.icon = GLYPH_CLOUD;
    head.flyout = true;
    rows.insert(0, (head, String::new()));
    rows
}

/// Says "Offline" on the rows of the computers in `offline` (their ids).
pub fn mark_offline(rows: &mut [(MenuRowData, String)], offline: &[String]) {
    for (row, path) in rows {
        if machine_of_row(path).is_some_and(|m| offline.iter().any(|o| o == m)) {
            row.hint = OFFLINE.to_string();
        }
    }
}

/// A row with a glyph, a key's label and what its pick does.
fn act_row(label: &str, icon: &'static str, hint: &str, path: &str) -> (MenuRowData, String) {
    let mut row = MenuRowData::plain(label);
    row.icon = icon;
    row.hint = hint.to_string();
    (row, path.to_string())
}

/// "Reopen closed tab", greyed while no tab was closed.
fn reopen_row(any: bool, key: &str) -> (MenuRowData, String) {
    let mut row = act_row(REOPEN_TAB, GLYPH_REOPEN, key, ROW_REOPEN);
    row.0.disabled = !any;
    row
}

/// The folder menu's foot after its "New worktree tab" row (`rows` so far): "Reopen closed tab" in that row's group, then
/// "Find a session…", which opens the session search.
pub fn add_plus_foot(
    rows: &mut Vec<(MenuRowData, String)>,
    worktrees: bool,
    any_closed: bool,
    reopen_key: &str,
    find_key: &str,
) {
    let mut reopen = reopen_row(any_closed, reopen_key);
    reopen.0.group = !worktrees;
    rows.push(reopen);
    let mut find = act_row(FIND_SESSION, GLYPH_FIND, find_key, ROW_FIND_SESSION);
    find.0.group = true;
    rows.push(find);
}

/// The keys the empty space's menu shows.
pub struct SpaceKeys<'a> {
    pub new_tab: &'a str,
    pub choose: &'a str,
    pub reopen: &'a str,
    pub sidebar: &'a str,
    pub settings: &'a str,
}

/// The menu of the sidebar's empty space: new tabs, then how the sidebar looks (the second line's choices are those of
/// Settings > Tabs, the one in use ticked), then Settings. `pinned`: the sidebar stays open, so its row hides it.
pub fn space_menu_rows(
    prefs: &PrefStore,
    any_closed: bool,
    pinned: bool,
    keys: &SpaceKeys<'_>,
) -> Vec<(MenuRowData, String)> {
    let mut rows = vec![
        act_row(NEW_TAB, GLYPH_BADGE_PLUS, keys.new_tab, ROW_NEW_TAB),
        act_row(CHOOSE_FOLDER, GLYPH_FOLDER, keys.choose, ROW_CHOOSE),
        reopen_row(any_closed, keys.reopen),
    ];
    let mut line = MenuRowData::plain(SECOND_LINE);
    line.icon = GLYPH_SECOND_LINE;
    line.group = true;
    let now = flare_settings::tab_line::tab_line(prefs).word();
    let choices = flare_settings::tab_line::TAB_LINE_CHOICES
        .map(|(word, label)| (label, word == now, format!("{ROW_LINE}{word}")));
    push_choice(&mut rows, line, &choices, false);
    let (label, icon) = if pinned {
        (HIDE_SIDEBAR, GLYPH_HIDE_SIDE)
    } else {
        (SHOW_SIDEBAR, GLYPH_SHOW_SIDE)
    };
    rows.push(act_row(label, icon, keys.sidebar, ROW_SIDEBAR));
    let mut settings = act_row(SETTINGS, GLYPH_COG, keys.settings, ROW_SETTINGS);
    settings.0.group = true;
    rows.push(settings);
    rows
}

/// What a starter folder's row says on its right: "user folder" for the user's own, `~\Documents` for one inside
/// it, nothing for one elsewhere (a Documents moved to another drive).
fn starter_hint(path: &str, home: &str) -> String {
    let (p, h) = (
        path.trim_end_matches(['\\', '/']),
        home.trim_end_matches(['\\', '/']),
    );
    if h.is_empty() {
        return String::new();
    }
    if p.eq_ignore_ascii_case(h) {
        return "user folder".to_string();
    }
    match p.get(..h.len()) {
        Some(head) if head.eq_ignore_ascii_case(h) && p[h.len()..].starts_with(['\\', '/']) => {
            format!("~{}", &p[h.len()..])
        }
        _ => String::new(),
    }
}

/// The folder menu (the sidebar's arrow), up to its folders: "Cloud computer" with the linked computers in its flyout
/// (2026-12-26, only when there is one), "Choose a folder…" (this PC), then a line and this PC's folders
/// ([`folder_rows`]): the pins, then "Recent folders" with the newest unpinned recents in its flyout (rule 2032).
/// While fewer recents than the menu shows are known, `starters` (Documents, Downloads, Desktop, the user folder: those
/// that exist) fill the empty spots; a real recent pushes one out. Nothing to list at all: a disabled note after the
/// line. Each row comes with what it opens: a folder, a `ROW_*` action, [`MACHINE_ROW`] and the id for a computer, ""
/// for a row with a flyout and the note. Remote tabs' folders are not listed here.
/// `open` holds the folders of the open local tabs (rule 1269). While "Hide folders open in a tab" is on (rule 1470; off
/// by default) a folder among them is left out, a pin too (rule 1357), so the menu offers only folders that have no tab
/// yet. A hidden folder's spot goes to the next older recent without a tab, then to a starter (rule 1298); no note
/// appears for folders that are only hidden. How many recents are listed is the Recent folders shown setting (rule 1470).
pub fn plus_menu_rows(
    prefs: &PrefStore,
    starters: &[String],
    home: &str,
    machines: &[crate::machines::Machine],
    open: &[String],
) -> Vec<(MenuRowData, String)> {
    let mut rows = cloud_rows(machines, 0);
    rows.push(act_row(CHOOSE_FOLDER, GLYPH_FOLDER, "", ROW_CHOOSE));
    rows.extend(folder_rows(prefs, starters, home, open, rows.len()));
    rows
}

/// One folder however it was spelled, for rule 1269: no `\\?\` prefix, either slash, no trailing separator, and
/// (on Windows) any case.
pub(crate) fn open_folder_key(path: &str) -> String {
    let p = path.trim();
    let p = match p.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => p.strip_prefix(r"\\?\").unwrap_or(p).to_string(),
    };
    let lead = if p.starts_with(['\\', '/']) { "/" } else { "" };
    let key = format!(
        "{lead}{}",
        p.split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    );
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

/// Whether `path` is the folder of an open local tab (rule 1269).
fn is_open_folder(path: &str, open: &[String]) -> bool {
    let key = open_folder_key(path);
    !key.is_empty() && open.iter().any(|o| open_folder_key(o) == key)
}

/// This PC's folder rows of the + menu, after its rule (the first row starts a group), to stand at `at` in the menu:
/// see [`plus_menu_rows`].
fn folder_rows(
    prefs: &PrefStore,
    starters: &[String],
    home: &str,
    open: &[String],
    at: usize,
) -> Vec<(MenuRowData, String)> {
    let (pins, history) = (pinned_roots(prefs), recent_roots(prefs));
    // Rule 1470 (Max, 2026-12-05): how many recents is the user's (1 to 30, 5 by default), and a folder with an open
    // tab is left out only while "Hide folders open in a tab" is on (off by default, so they stay listed).
    let shown = recent_shown(prefs) as usize;
    let open: &[String] = if hide_open_folders(prefs) { open } else { &[] };
    // The starters only fill the first five spots, as before the count could grow: a user who shows 30 and has
    // eight recents sees no starters.
    let starter_spots = shown.min(RECENT_SHOWN_DEFAULT as usize);
    let mut rows = Vec::new();
    // Rule 1269: a folder with an open tab is left out, and nothing known at all is the only time the note shows.
    let known = !pins.is_empty()
        || !history.is_empty()
        || !starter_fill(&pins, &history, starters, starter_spots).is_empty();
    // Rule 1357 (Max, 2026-11-21: his five pins all had a tab): a pin with an open tab is left out too.
    let pinned: Vec<String> = pins
        .iter()
        .filter(|p| !is_open_folder(p, open))
        .cloned()
        .collect();
    // Rule 1298 (Max, 2026-11-18: the menu showed no recent folder while his five newest all had a tab): the open
    // folders leave the history before the newest five are taken, so older recents without a tab fill their spots.
    let recent: Vec<String> = history
        .into_iter()
        .filter(|r| !is_open_folder(r, open))
        .collect();
    let places = place_rows(&pinned, &recent, shown);
    // The starters are weighed against every pin, so a pinned starter is never offered as a starter.
    let mut fill = starter_fill(&pins, &recent, starters, starter_spots);
    fill.retain(|s| !is_open_folder(s, open));
    if !known {
        let mut note = MenuRowData::plain("No recent folders");
        note.disabled = true;
        note.group = true;
        rows.push((note, String::new()));
        return rows;
    }
    // The labels are worked out over every listed folder, so a starter and a recent of one name both take
    // their parent along.
    let all: Vec<String> = places
        .iter()
        .map(|p| p.path.clone())
        .chain(fill.iter().cloned())
        .collect();
    let labels = recent_labels(&all);
    // The pins come first; the rest stands in the flyout.
    let pins = places.iter().filter(|p| p.pinned).count();
    let head = i32::try_from(at + pins).unwrap_or(i32::MAX);
    for (i, path) in all.into_iter().enumerate() {
        let pinned = i < pins;
        if i == pins {
            let mut recent = MenuRowData::plain(RECENT_FOLDERS);
            recent.icon = GLYPH_HISTORY;
            recent.flyout = true;
            recent.group = pins == 0;
            rows.push((recent, String::new()));
        }
        let label = labels.get(i).map_or(path.as_str(), |l| l.label.as_str());
        let mut row = MenuRowData::plain(label);
        row.icon = GLYPH_FOLDER_FILL;
        row.filled_icon = true;
        row.trailing_icon = Some(GLYPH_PIN);
        row.trailing_filled = pinned;
        row.trailing_tip = if pinned { "Unpin" } else { "Pin to this menu" }.to_string();
        row.group = pinned && i == 0;
        if !pinned {
            row.parent = head;
        }
        if i >= places.len() {
            row.hint = starter_hint(&path, home);
        }
        rows.push((row, path));
    }
    rows
}

/// The folder menu's row "New worktree tab" with its flyout: the front tab's folder (`front`), then the pins and
/// recents among `listed`, the rows before it, each folder once. The starters are left out, as they are no projects. A
/// menu reads nothing (rule 34), so a folder outside git is listed too and the sheet says it. Nothing to offer: no row.
pub fn worktree_rows(
    prefs: &PrefStore,
    front: Option<&str>,
    listed: &[(MenuRowData, String)],
) -> Vec<(MenuRowData, String)> {
    let mut known = pinned_roots(prefs);
    known.extend(recent_roots(prefs));
    let menu = listed.iter().map(|(_, path)| path);
    let menu = menu.filter(|p| known.contains(p)).map(String::as_str);
    let mut seen = std::collections::HashSet::new();
    let folders: Vec<String> = front
        .into_iter()
        .chain(menu)
        .filter(|f| seen.insert(open_folder_key(f)))
        .map(str::to_string)
        .collect();
    if folders.is_empty() {
        return Vec::new();
    }
    let mut head = MenuRowData::plain(NEW_WORKTREE);
    head.icon = GLYPH_WORKTREE;
    head.group = true;
    head.flyout = true;
    let mut rows = vec![(head, String::new())];
    let parent = i32::try_from(listed.len()).unwrap_or(-1);
    for l in recent_labels(&folders) {
        let mut row = MenuRowData::plain(&l.label);
        row.icon = GLYPH_FOLDER_FILL;
        row.filled_icon = true;
        row.parent = parent;
        rows.push((row, format!("{WORKTREE_ROW}{}", l.path)));
    }
    rows
}

/// Toggles the pin of the row at `index`, then re-reads the list: the row climbs to the top while
/// the menu stands.
pub fn toggle_pin_in_menu(
    prefs: &PrefStore,
    rows: &mut Vec<(MenuRowData, String)>,
    index: usize,
    starters: &[String],
    home: &str,
    machines: &[crate::machines::Machine],
    open: &[String],
) {
    let Some((_, path)) = rows.get(index) else {
        return;
    };
    if !is_folder_row(path) {
        return;
    }
    toggle_pin(prefs, &path.clone());
    *rows = plus_menu_rows(prefs, starters, home, machines, open);
}

/// What a tab's own menu rows act on, as it was when the menu opened: a pick acts on what the menu showed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabOwn {
    /// The tab's folder; "" for Settings.
    pub cwd: String,
    /// A shell tab, here or on another computer; false for Settings.
    pub shell: bool,
    /// The folder is pinned in the folder menu.
    pub pinned: bool,
    /// A shell tab on this machine: a remote tab's folder and session are on the other one.
    pub local: bool,
    /// The key of "Show in Explorer"; "" for a tab that is not in front, as the key acts on the front one.
    pub show_hint: String,
    /// The pull request of the folder's branch.
    pub pr: Option<PrLink>,
    /// The exact name of the folder's branch.
    pub branch: Option<String>,
    /// The tab's Claude session.
    pub session: Option<String>,
}

/// The paths of [`tab_own_rows`] and [`close_tab_row`], so a pick never goes by a row's words.
pub const TAB_SHOW: &str = "tab-own\u{1f}show";
pub const TAB_NEW: &str = "tab-own\u{1f}new";
pub const TAB_WORKTREE: &str = "tab-own\u{1f}worktree";
pub const TAB_RENAME: &str = "tab-own\u{1f}rename";
pub const TAB_PATH: &str = "tab-own\u{1f}path";
pub const TAB_PIN: &str = "tab-own\u{1f}pin";
pub const TAB_PR: &str = "tab-own\u{1f}pr";
pub const TAB_BRANCH: &str = "tab-own\u{1f}branch";
pub const TAB_SESSION: &str = "tab-own\u{1f}session";
pub const TAB_CLOSE: &str = "tab-own\u{1f}close";

/// The rows of a tab's menu before its session rows (2026-12-26): new tabs here; its name; its folder (what can be
/// copied stands in one flyout), with its pull request. A row whose value is not known is left out: a tab on another
/// computer has only its name and its folder's path, Settings has nothing.
pub fn tab_own_rows(own: &TabOwn) -> Vec<(MenuRowData, String)> {
    let mut rows = Vec::new();
    if !own.shell {
        return rows;
    }
    let row = |label: &str, icon: &'static str, path: &str| act_row(label, icon, "", path);
    let folder = own.local && !own.cwd.is_empty();
    if folder {
        rows.push(row("New tab here", GLYPH_BADGE_PLUS, TAB_NEW));
        rows.push(row(NEW_WORKTREE, GLYPH_WORKTREE, TAB_WORKTREE));
    }
    let mut rename = row("Rename tab", GLYPH_RENAME, TAB_RENAME);
    rename.0.group = !rows.is_empty();
    rows.push(rename);
    let place = rows.len();
    let mut copies = Vec::new();
    if !own.cwd.is_empty() {
        copies.push(row("Folder path", GLYPH_FOLDER, TAB_PATH));
    }
    if own.local && own.branch.is_some() {
        copies.push(row("Branch name", GLYPH_WORKTREE, TAB_BRANCH));
    }
    if own.local && own.session.is_some() {
        copies.push(row("Session ID", GLYPH_SESSION, TAB_SESSION));
    }
    if !copies.is_empty() {
        let mut head = row("Copy", GLYPH_COPY, "");
        head.0.flyout = true;
        rows.push(head);
        for (r, _) in &mut copies {
            r.parent = i32::try_from(place).unwrap_or(i32::MAX);
        }
        rows.extend(copies);
    }
    if folder {
        rows.push(act_row(REVEAL_LABEL, GLYPH_OPEN, &own.show_hint, TAB_SHOW));
        let label = if own.pinned {
            "Unpin folder"
        } else {
            "Pin folder"
        };
        rows.push(row(label, GLYPH_PIN, TAB_PIN));
    }
    if own.local
        && let Some(pr) = own.pr.as_ref().filter(|p| p.url().is_some())
    {
        let label = format!("Open pull request #{}", pr.number);
        rows.push(row(&label, GLYPH_LINK, TAB_PR));
    }
    if let Some((first, _)) = rows.get_mut(place) {
        first.group = true;
    }
    rows
}

/// The last row of a tab's menu, in a group of its own when a row stands `above` it.
pub fn close_tab_row(key: &str, above: bool) -> (MenuRowData, String) {
    let mut close = act_row("Close tab", GLYPH_CLOSE, key, TAB_CLOSE);
    close.0.group = above;
    close
}

struct Pending {
    text: String,
    item: BoxF,
    prefer: TipSide,
    due: u64,
}

/// The tooltip timer (rule 1770). An icon tip shows at once; a name tip after the pointer rests `TIP_SHOW_MS`, or at
/// once while a tip is open or `TIP_WARM_MS` after one went with the pointer, so a tip follows the pointer from item to
/// item. A leave (an empty request) waits for the end of its round of hover changes ([`TipHost::settle`]): Slint tells
/// the item the pointer entered before the one it left, so a leave in the same round as a request is the last item's
/// and hides nothing.
/// How far past its item's box the pointer may go before a tip whose leave never came goes anyway (rule 1774).
const TIP_STRAY_PX: f64 = 8.0;

pub struct TipHost {
    pending: Option<Pending>,
    shown: bool,
    /// A name tip shows at once until then: a shown tip went because the pointer left its item.
    warm_until: Option<u64>,
    /// A leave was heard in this round.
    leaving: bool,
    /// A tip was asked for in this round.
    asked: bool,
    /// The wheel turned and the pointer has not moved since: items scrolled under it show no tip (rule 1773).
    hushed: bool,
}

impl Default for TipHost {
    fn default() -> Self {
        Self::new()
    }
}

impl TipHost {
    pub fn new() -> Self {
        Self {
            pending: None,
            shown: false,
            warm_until: None,
            leaving: false,
            asked: false,
            hushed: false,
        }
    }

    /// "" is a leave, settled at the round's end. The SAME text and box again does not restart the wait (nor hide a
    /// shown tip); a different one does, and is due at once for an icon, or for a name while a tip is open or warm.
    pub fn request(&mut self, text: &str, item: BoxF, prefer: TipSide, kind: TipKind, now: u64) {
        if text.is_empty() {
            self.leaving = true;
            return;
        }
        self.asked = true;
        if let Some(p) = &self.pending
            && p.text == text
            && p.item == item
        {
            return;
        }
        let open = self.shown || self.warm_until.is_some_and(|w| now < w);
        let due = match kind {
            TipKind::Name if !open => now + TIP_SHOW_MS,
            _ => now,
        };
        self.shown = false;
        self.pending = Some(Pending {
            text: text.to_string(),
            item,
            prefer,
            due,
        });
    }

    /// The end of a round of hover changes: a leave with no request beside it takes the tip away (and a shown one leaves
    /// the next name tip warm). True when it did.
    pub fn settle(&mut self, now: u64) -> bool {
        let leave = self.leaving && !self.asked;
        self.leaving = false;
        self.asked = false;
        if !leave {
            return false;
        }
        if self.shown {
            self.warm_until = Some(now + TIP_WARM_MS);
        }
        self.pending = None;
        self.shown = false;
        true
    }

    /// A round has news to settle.
    pub fn unsettled(&self) -> bool {
        self.leaving || self.asked
    }

    /// A press, a key, a wheel, focus lost: the tip goes, and the next name tip waits again.
    pub fn clear(&mut self) {
        self.pending = None;
        self.shown = false;
        self.warm_until = None;
        self.leaving = false;
        self.asked = false;
    }

    /// The wheel turned: no tip shows until the pointer moves ([`TipHost::moved`]).
    pub fn quiet(&mut self) {
        self.hushed = true;
    }

    /// The pointer moved: the quiet after a wheel ends. True when it did, so a tip asked for meanwhile can show.
    pub fn moved(&mut self) -> bool {
        std::mem::take(&mut self.hushed)
    }

    /// When it is due: the placed spot, once.
    pub fn poll(&mut self, now: u64, tip_size: (f64, f64), view: (f64, f64)) -> Option<TipSpot> {
        if self.shown || self.hushed {
            return None;
        }
        let p = self.pending.as_ref()?;
        if now < p.due {
            return None;
        }
        self.shown = true;
        Some(place_tip(p.item, tip_size, view, p.prefer))
    }

    /// When the next `poll` can answer, for the timer.
    pub fn next_due(&self) -> Option<u64> {
        if self.shown || self.hushed {
            return None;
        }
        self.pending.as_ref().map(|p| p.due)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The pointer at (x, y) is well away from the item the tip is for (rule 1774): its item went or moved under a
    /// still pointer, so Slint will never tell its leave. The tip goes as at a leave (a shown one leaves the next name
    /// tip warm). True when it did.
    pub fn strayed(&mut self, x: f64, y: f64, now: u64) -> bool {
        let Some(p) = &self.pending else {
            return false;
        };
        let b = p.item;
        let m = TIP_STRAY_PX;
        let inside = x >= b.left - m
            && x <= b.left + b.width + m
            && y >= b.top - m
            && y <= b.top + b.height + m;
        if inside {
            return false;
        }
        if self.shown {
            self.warm_until = Some(now + TIP_WARM_MS);
        }
        self.pending = None;
        self.shown = false;
        true
    }

    /// The text being waited on or shown.
    pub fn text(&self) -> Option<&str> {
        self.pending.as_ref().map(|p| p.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_settings::new_tab::{set_hide_open_folders, set_recent_shown};
    use flare_settings::recent_roots::remember_root;

    fn labels(rows: &[(MenuRowData, String)]) -> Vec<&str> {
        rows.iter().map(|(r, _)| r.label.as_str()).collect()
    }

    #[test]
    fn close_tab_is_the_last_row_with_its_key() {
        let (close, path) = close_tab_row("Ctrl+W", true);
        assert_eq!(
            (close.label.as_str(), close.hint.as_str()),
            ("Close tab", "Ctrl+W")
        );
        assert_eq!((close.icon, path.as_str()), (GLYPH_CLOSE, TAB_CLOSE));
        assert!(close.group);
        // Alone (Settings) it has no line above it.
        assert!(!close_tab_row("Ctrl+W", false).0.group);
        assert!(tab_own_rows(&TabOwn::default()).is_empty());
    }

    fn all_known() -> TabOwn {
        TabOwn {
            cwd: "C:\\a".into(),
            shell: true,
            pinned: false,
            local: true,
            show_hint: "Ctrl+Shift+E".into(),
            pr: Some(PrLink {
                owner: "o".into(),
                repo: "r".into(),
                number: 77,
            }),
            branch: Some("feat/x".into()),
            session: Some("5a1d0c2e-1111-4222-8333-94445555a666".into()),
        }
    }

    /// The rows as a menu shows them: a line before a group, a flyout's rows indented.
    fn drawn(rows: &[(MenuRowData, String)]) -> Vec<String> {
        let mut out = Vec::new();
        for (r, _) in rows {
            if r.group {
                out.push("-".to_string());
            }
            out.push(if r.parent >= 0 {
                assert!(rows[r.parent as usize].0.flyout, "{}", r.label);
                format!("> {}", r.label)
            } else {
                r.label.clone()
            });
        }
        out
    }

    #[test]
    fn a_tabs_own_rows_show_only_what_is_known() {
        let all = tab_own_rows(&all_known());
        assert_eq!(
            drawn(&all),
            [
                "New tab here",
                NEW_WORKTREE,
                "-",
                "Rename tab",
                "-",
                "Copy",
                "> Folder path",
                "> Branch name",
                "> Session ID",
                REVEAL_LABEL,
                "Pin folder",
                "Open pull request #77",
            ]
        );
        for (r, _) in &all {
            let key = if r.label == REVEAL_LABEL {
                "Ctrl+Shift+E"
            } else {
                ""
            };
            assert_eq!(r.hint, key, "{}", r.label);
            assert!(!r.disabled && !glyph_path(r.icon).is_empty(), "{}", r.label);
        }
        let folder = TabOwn {
            cwd: "C:\\a".into(),
            shell: true,
            pinned: true,
            local: true,
            ..TabOwn::default()
        };
        assert_eq!(
            drawn(&tab_own_rows(&folder)),
            [
                "New tab here",
                NEW_WORKTREE,
                "-",
                "Rename tab",
                "-",
                "Copy",
                "> Folder path",
                REVEAL_LABEL,
                "Unpin folder",
            ]
        );
        let no_folder = TabOwn {
            cwd: String::new(),
            ..all_known()
        };
        assert_eq!(
            drawn(&tab_own_rows(&no_folder)),
            [
                "Rename tab",
                "-",
                "Copy",
                "> Branch name",
                "> Session ID",
                "Open pull request #77",
            ]
        );
        // A pull request no link can be made for has no row.
        let mut odd = all_known();
        odd.pr.as_mut().unwrap().owner = "..".into();
        assert!(!labels(&tab_own_rows(&odd)).contains(&"Open pull request #77"));
        // A tab on another computer: its folder and session are there.
        let remote = TabOwn {
            local: false,
            ..all_known()
        };
        assert_eq!(
            drawn(&tab_own_rows(&remote)),
            ["Rename tab", "-", "Copy", "> Folder path"]
        );
    }

    #[test]
    fn the_empty_space_has_its_own_menu() {
        let prefs = PrefStore::memory();
        flare_settings::tab_line::set_tab_line_word(&prefs, "model");
        let keys = SpaceKeys {
            new_tab: "Ctrl+T",
            choose: "Ctrl+Shift+N",
            reopen: "Ctrl+Shift+T",
            sidebar: "Ctrl+Shift+B",
            settings: "Ctrl+,",
        };
        let rows = space_menu_rows(&prefs, false, true, &keys);
        assert_eq!(
            drawn(&rows),
            [
                NEW_TAB,
                CHOOSE_FOLDER,
                REOPEN_TAB,
                "-",
                SECOND_LINE,
                "> Path",
                "> Context bar",
                "> Model",
                "> Effort",
                "> Branch",
                "> Hidden",
                HIDE_SIDEBAR,
                "-",
                SETTINGS,
            ]
        );
        assert!(rows[2].0.disabled, "nothing was closed");
        let ticked: Vec<&str> = rows
            .iter()
            .filter(|(r, _)| r.check == Check::Ticked)
            .map(|(_, p)| p.as_str())
            .collect();
        assert_eq!(ticked, ["\u{0}line:model"]);
        let own: Vec<(&str, &str)> = rows
            .iter()
            .filter(|(r, _)| r.parent < 0 && !r.flyout)
            .map(|(r, p)| (r.hint.as_str(), p.as_str()))
            .collect();
        assert_eq!(
            own,
            [
                ("Ctrl+T", ROW_NEW_TAB),
                ("Ctrl+Shift+N", ROW_CHOOSE),
                ("Ctrl+Shift+T", ROW_REOPEN),
                ("Ctrl+Shift+B", ROW_SIDEBAR),
                ("Ctrl+,", ROW_SETTINGS),
            ]
        );
        let slid = space_menu_rows(&prefs, true, false, &keys);
        assert!(!slid[2].0.disabled);
        assert!(labels(&slid).contains(&SHOW_SIDEBAR));
    }

    #[test]
    fn the_folder_menus_foot_reopens_a_tab_and_ends_in_the_session_search() {
        let mac = office_mac();
        let prefs = PrefStore::memory();
        remember_root(&prefs, r"C:\w\a");
        let mut rows = plus_menu_rows(&prefs, &[], "", std::slice::from_ref(&mac), &[]);
        let more = worktree_rows(&prefs, None, &rows);
        rows.extend(more);
        add_plus_foot(&mut rows, true, true, "Ctrl+Shift+T", "Ctrl+Shift+H");
        assert_eq!(
            drawn(&rows),
            [
                CLOUD_COMPUTER,
                "> Office-Mac-Mini",
                CHOOSE_FOLDER,
                "-",
                RECENT_FOLDERS,
                "> a",
                "-",
                NEW_WORKTREE,
                "> a",
                REOPEN_TAB,
                "-",
                FIND_SESSION,
            ]
        );
        assert_eq!(rows.last().unwrap().1, ROW_FIND_SESSION);
        assert_eq!(rows.last().unwrap().0.icon, GLYPH_FIND);
        // A computer that does not answer says so; one that is not known to be silent says nothing.
        assert_eq!(rows[1].0.hint, "");
        mark_offline(&mut rows, &["mac".to_string()]);
        assert_eq!(rows[1].0.hint, OFFLINE);
        // No worktree row: the line is above "Reopen closed tab".
        let bare = PrefStore::memory();
        let mut rows = plus_menu_rows(&bare, &[], "", &[], &[]);
        add_plus_foot(&mut rows, false, false, "", "");
        assert_eq!(
            drawn(&rows),
            [
                CHOOSE_FOLDER,
                "-",
                "No recent folders",
                "-",
                REOPEN_TAB,
                "-",
                FIND_SESSION
            ]
        );
        assert!(rows[2].0.disabled);
    }

    #[test]
    fn no_own_row_shares_a_path_with_a_session_row_or_another_own_row() {
        let paths: Vec<String> = tab_own_rows(&all_known())
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        assert_eq!(
            paths,
            [
                TAB_NEW,
                TAB_WORKTREE,
                TAB_RENAME,
                "",
                TAB_PATH,
                TAB_BRANCH,
                TAB_SESSION,
                TAB_SHOW,
                TAB_PIN,
                TAB_PR,
            ],
            "each row has its own path"
        );
        let distinct: std::collections::HashSet<&String> = paths.iter().collect();
        assert_eq!(distinct.len(), paths.len());
        for p in &paths {
            assert!(crate::claude_sessions::Pick::of_path(p).is_none());
            assert!(crate::claude_sessions::RcPick::of_path(p).is_none());
        }
    }

    /// The menu's rows with the "Recent folders" row taken out and its flyout laid where it stood, so a test can say which
    /// folders are offered and in which order. Not for a test of the flyout itself.
    fn unfolded(rows: Vec<(MenuRowData, String)>) -> Vec<(MenuRowData, String)> {
        let Some(at) = rows.iter().position(|(r, _)| r.label == RECENT_FOLDERS) else {
            return rows;
        };
        let mut rows = rows;
        let (head, _) = rows.remove(at);
        assert!(head.flyout);
        for (r, _) in rows[at..].iter_mut() {
            assert_eq!(r.parent, i32::try_from(at).unwrap(), "{}", r.label);
            assert!(!r.group);
            r.parent = -1;
        }
        rows[at].0.group = head.group;
        rows
    }

    /// [`plus_menu_rows`], [`unfolded`].
    fn flat_rows(
        prefs: &PrefStore,
        starters: &[String],
        home: &str,
        machines: &[crate::machines::Machine],
        open: &[String],
    ) -> Vec<(MenuRowData, String)> {
        unfolded(plus_menu_rows(prefs, starters, home, machines, open))
    }

    /// Rule 2032 (Max, 2026-12-26: "I want to collapse all those into one"): however many recents Settings asks for, the
    /// menu itself has one row for them; the pins stay in the menu.
    #[test]
    fn the_recent_folders_stand_in_one_flyout_and_the_pins_in_the_menu() {
        let prefs = PrefStore::memory();
        for i in (0..36).rev() {
            remember_root(&prefs, &format!("C:/r/f{i:02}"));
        }
        set_recent_shown(&prefs, 30);
        let level = |rows: &[(MenuRowData, String)]| -> Vec<String> {
            let top = rows.iter().filter(|(r, _)| r.parent < 0);
            top.map(|(r, _)| r.label.clone()).collect()
        };
        let rows = plus_menu_rows(&prefs, &[], "", &[office_mac()], &[]);
        assert_eq!(
            level(&rows),
            [CLOUD_COMPUTER, CHOOSE_FOLDER, RECENT_FOLDERS]
        );
        let (head, path) = &rows[3];
        assert!(head.flyout && head.group && head.trailing_icon.is_none() && path.is_empty());
        assert_eq!(head.icon, GLYPH_HISTORY);
        assert_eq!(rows[4..].len(), 30);
        assert!(rows[4..].iter().all(|(r, _)| r.parent == 3 && !r.group));
        assert!(
            rows[4..]
                .iter()
                .all(|(r, _)| r.trailing_icon == Some(GLYPH_PIN))
        );
        // A pin leaves the flyout and stands above it, and an older folder takes its spot.
        let mut rows = rows;
        toggle_pin_in_menu(&prefs, &mut rows, 6, &[], "", &[office_mac()], &[]);
        assert_eq!(
            level(&rows),
            [CLOUD_COMPUTER, CHOOSE_FOLDER, "f02", RECENT_FOLDERS]
        );
        assert!(rows[3].0.group && !rows[4].0.group);
        assert_eq!(rows[5..].len(), 30);
        assert!(
            rows[5..]
                .iter()
                .all(|(r, p)| r.parent == 4 && p != "C:/r/f02")
        );
        // Only pins: no empty flyout.
        let pins = PrefStore::memory();
        toggle_pin(&pins, "C:/p");
        let rows = plus_menu_rows(&pins, &[], "", &[], &[]);
        assert_eq!(labels(&rows), [CHOOSE_FOLDER, "p"]);
    }

    #[test]
    fn the_plus_menu_is_choose_then_pins_then_five_recents_or_a_disabled_note() {
        let prefs = PrefStore::memory();
        let empty = flat_rows(&prefs, &[], "", &[], &[]);
        assert_eq!(labels(&empty), [CHOOSE_FOLDER, "No recent folders"]);
        assert!(!empty[0].0.disabled);
        assert_eq!(empty[0].0.icon, GLYPH_FOLDER);
        assert_eq!(empty[0].0.trailing_icon, None);
        assert!(empty[1].0.disabled);
        for i in (0..8).rev() {
            remember_root(&prefs, &format!(r"C:\r\recent{i}"));
        }
        toggle_pin(&prefs, r"C:\p\pinA");
        toggle_pin(&prefs, r"C:\p\pinB");
        let rows = flat_rows(&prefs, &[], "", &[], &[]);
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0].0.label, CHOOSE_FOLDER);
        assert_eq!(rows[0].1, ROW_CHOOSE);
        assert!(rows[1].0.trailing_filled && rows[2].0.trailing_filled);
        assert!(rows[3..].iter().all(|(r, _)| !r.trailing_filled));
        assert_eq!(rows[1].1, r"C:\p\pinA");
        // A rule between the first row and the folders.
        assert!(rows[1].0.group && rows[2..].iter().all(|(r, _)| !r.group));
        assert!(rows.iter().all(|(r, _)| !r.disabled));
    }

    /// A linked Mac for the + menu tests.
    fn office_mac() -> crate::machines::Machine {
        crate::machines::Machine {
            id: "mac".into(),
            name: "Office-Mac-Mini".into(),
            kind: Some(flare_tabs::tabs::Os::Mac),
            ssh: "mini".into(),
            user: None,
            flare: "flare".into(),
            ..Default::default()
        }
    }

    /// Owner pick (remote sessions PR 7): one row per linked machine, its logo and its name, no pin and no submenu; its
    /// pick names the machine, never a folder. They stand in the flyout of "Cloud computer", over "Choose a folder…"
    /// (2026-12-26, before that in the menu itself).
    #[test]
    fn each_linked_machine_is_one_row_under_cloud_computer_with_its_logo_and_name() {
        use crate::machines::Machine;
        use flare_tabs::tabs::Os;
        let m = |id: &str, name: &str, kind: Option<Os>| Machine {
            id: id.into(),
            name: name.into(),
            kind,
            ssh: id.into(),
            user: None,
            flare: "flare".into(),
            ..Default::default()
        };
        let machines = [
            m("mac", "Office-Mac-Mini", Some(Os::Mac)),
            m("pc", "Desk", Some(Os::Pc)),
            m("nas", "nas", None),
        ];
        let prefs = PrefStore::memory();
        remember_root(&prefs, r"C:\w\a");
        let mut rows = flat_rows(&prefs, &[], "", &machines, &[]);
        assert_eq!(
            labels(&rows),
            [
                CLOUD_COMPUTER,
                "Office-Mac-Mini",
                "Desk",
                "nas",
                CHOOSE_FOLDER,
                "a"
            ]
        );
        let (mac, path) = &rows[1];
        assert_eq!(machine_of_row(path), Some("mac"));
        assert_eq!(mac.icon_cmd, glyph_path(GLYPH_LOGO_MAC));
        assert!(
            mac.logo_icon
                && !mac.filled_icon
                && !mac.group
                && mac.trailing_icon.is_none()
                && !mac.flyout
        );
        assert!(
            rows[1..4]
                .iter()
                .all(|(r, _)| r.hint.is_empty() && r.parent == 0 && !r.disabled)
        );
        assert!(rows[0].0.flyout && rows[0].1.is_empty());
        assert_eq!(rows[0].0.icon, GLYPH_CLOUD);
        assert_eq!(rows[2].0.icon_cmd, glyph_path(GLYPH_LOGO_PC));
        // A system not known draws no logo of either.
        assert!(rows[3].0.icon_cmd.is_empty());
        assert_eq!(rows[3].0.icon, GLYPH_LINK);
        // A folder's path is never a machine; a machine's row has no pin to toggle.
        assert_eq!(machine_of_row(r"C:\w\a"), None);
        toggle_pin_in_menu(&prefs, &mut rows, 1, &[], "", &machines, &[]);
        assert!(pinned_roots(&prefs).is_empty());
        assert_eq!(labels(&rows)[1], "Office-Mac-Mini");
        // No folder known: the machine, then the note after the rule.
        let none = flat_rows(&PrefStore::memory(), &[], "", &machines[..1], &[]);
        assert_eq!(
            labels(&none),
            [
                CLOUD_COMPUTER,
                "Office-Mac-Mini",
                CHOOSE_FOLDER,
                "No recent folders"
            ]
        );
        assert!(!none[2].0.group && none[3].0.group && none[3].0.disabled);
        // Ctrl+Shift+R's menu shows the same rows, none with a rule.
        let alone = machine_menu_rows(&machines);
        assert_eq!(labels(&alone), ["Office-Mac-Mini", "Desk", "nas"]);
        assert!(alone.iter().all(|(r, _)| !r.group && r.parent < 0));
    }

    /// "Cloud computer" with the machines, "Choose a folder…", one rule, then this PC's pins and recents; each row keeps
    /// what its pick opens.
    #[test]
    fn the_plus_menu_is_the_machines_then_this_pc_then_a_rule_then_the_recents() {
        let mac = office_mac();
        let prefs = PrefStore::memory();
        for p in [r"C:\x\c", r"C:\x\b", r"C:\x\a"] {
            remember_root(&prefs, p);
        }
        toggle_pin(&prefs, r"C:\x\c");
        let rows = flat_rows(&prefs, &[], "", std::slice::from_ref(&mac), &[]);
        assert_eq!(
            labels(&rows),
            [
                CLOUD_COMPUTER,
                "Office-Mac-Mini",
                CHOOSE_FOLDER,
                "c",
                "a",
                "b"
            ]
        );
        let groups: Vec<bool> = rows.iter().map(|(r, _)| r.group).collect();
        assert_eq!(
            groups,
            [false, false, false, true, false, false],
            "one rule, above the folders"
        );
        assert_eq!(rows[2].1, ROW_CHOOSE);
        assert_eq!(machine_of_row(&rows[1].1), Some("mac"));
        assert_eq!(
            paths(&rows)[3..],
            [r"C:\x\c", r"C:\x\a", r"C:\x\b"],
            "the pin first, then the recents"
        );
        assert!(rows[3].0.trailing_filled && !rows[4].0.trailing_filled);
        // No machine linked: "Choose a folder…" then the recents, as before.
        let rows = flat_rows(&prefs, &[], "", &[], &[]);
        assert_eq!(labels(&rows), [CHOOSE_FOLDER, "c", "a", "b"]);
        assert!(rows[1].0.group);
    }

    #[test]
    fn starters_fill_the_menu_until_real_recents_push_them_out() {
        let prefs = PrefStore::memory();
        let home = r"C:\Users\me";
        let starters: Vec<String> = [
            r"C:\Users\me\Documents",
            r"C:\Users\me\Downloads",
            r"D:\Desktop",
            home,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows = flat_rows(&prefs, &starters, home, &[], &[]);
        assert_eq!(
            labels(&rows),
            [CHOOSE_FOLDER, "Documents", "Downloads", "Desktop", "me"]
        );
        let hints: Vec<&str> = rows.iter().map(|(r, _)| r.hint.as_str()).collect();
        assert_eq!(
            hints,
            ["", r"~\Documents", r"~\Downloads", "", "user folder"]
        );
        assert_eq!(rows[1].1, r"C:\Users\me\Documents");
        assert!(rows[1].0.group);
        // Two recents: they come first and the last two starters give way.
        remember_root(&prefs, r"C:\work\b");
        remember_root(&prefs, r"C:\work\a");
        let rows = flat_rows(&prefs, &starters, home, &[], &[]);
        assert_eq!(
            labels(&rows),
            [CHOOSE_FOLDER, "a", "b", "Documents", "Downloads", "Desktop"]
        );
        assert_eq!(rows[1].0.hint, "");
        // A starter opened once is a recent: listed once, as a recent.
        remember_root(&prefs, r"C:\Users\me\Downloads");
        let rows = flat_rows(&prefs, &starters, home, &[], &[]);
        assert_eq!(
            labels(&rows),
            [CHOOSE_FOLDER, "Downloads", "a", "b", "Documents", "Desktop"]
        );
        assert_eq!(rows[1].0.hint, "");
        // Pinning a starter makes it a pin.
        let mut rows = rows;
        toggle_pin_in_menu(&prefs, &mut rows, 4, &starters, home, &[], &[]);
        let rows = unfolded(rows);
        assert_eq!(
            labels(&rows),
            [
                CHOOSE_FOLDER,
                "Documents",
                "Downloads",
                "a",
                "b",
                "Desktop",
                "me"
            ]
        );
        assert!(rows[1].0.trailing_filled);
    }

    #[test]
    fn pinning_in_the_menu_moves_the_row_up_and_keeps_the_menu() {
        let prefs = PrefStore::memory();
        for p in [r"C:\x\c", r"C:\x\b", r"C:\x\a"] {
            remember_root(&prefs, p);
        }
        let mut rows = flat_rows(&prefs, &[], "", &[], &[]);
        assert_eq!(
            rows.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>(),
            [ROW_CHOOSE, r"C:\x\a", r"C:\x\b", r"C:\x\c"]
        );
        // The first row has no pin: toggling it does nothing.
        toggle_pin_in_menu(&prefs, &mut rows, 0, &[], "", &[], &[]);
        assert!(pinned_roots(&prefs).is_empty());
        toggle_pin_in_menu(&prefs, &mut rows, 3, &[], "", &[], &[]);
        let mut rows = unfolded(rows);
        assert_eq!(
            rows.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>(),
            [ROW_CHOOSE, r"C:\x\c", r"C:\x\a", r"C:\x\b"]
        );
        assert_eq!(pinned_roots(&prefs), [r"C:\x\c"]);
        assert_eq!(rows[1].0.trailing_tip, "Unpin");
        assert_eq!(rows[2].0.trailing_tip, "Pin to this menu");
        assert_eq!(rows[3].0.trailing_tip, "Pin to this menu");
        // And back: unpinning drops it to the recents' place.
        toggle_pin_in_menu(&prefs, &mut rows, 1, &[], "", &[], &[]);
        assert!(pinned_roots(&prefs).is_empty());
    }

    /// The "New worktree tab" flyout: the front folder first however it is written, then the menu's own pins and
    /// recents, no starter (also one with no hint) and no machine; nothing to offer, no row.
    #[test]
    fn the_worktree_flyout_lists_the_front_folder_then_the_menus_pins_and_recents() {
        let prefs = PrefStore::memory();
        for p in ["C:/x/c", "C:/x/b", "C:/y/a"] {
            remember_root(&prefs, p);
        }
        toggle_pin(&prefs, "C:/x/c");
        let starters = ["D:/Desktop".to_string()];
        let rows = plus_menu_rows(&prefs, &starters, "", &[office_mac()], &[]);
        assert_eq!(rows.last().unwrap().1, "D:/Desktop");
        let more = worktree_rows(&prefs, Some(r"C:\x\b\"), &rows);
        assert_eq!(labels(&more), [NEW_WORKTREE, "b", "c", "a"]);
        let folders: Vec<Option<&str>> = more.iter().map(|(_, p)| worktree_of_row(p)).collect();
        assert_eq!(
            folders,
            [None, Some(r"C:\x\b\"), Some("C:/x/c"), Some("C:/y/a")]
        );
        let (head, path) = &more[0];
        assert!(head.flyout && head.group && head.parent == -1 && path.is_empty());
        for (r, p) in &more[1..] {
            assert_eq!(r.parent, i32::try_from(rows.len()).unwrap());
            assert!(!r.flyout && r.trailing_icon.is_none() && machine_of_row(p).is_none());
        }
        // Two folders of one name take their parent along, as in the menu.
        let twins = worktree_rows(&prefs, Some("C:/z/a"), &rows);
        assert_eq!(twins[1].0.label, "a  \u{b7}  z");
        // No tab: the menu's folders alone. No folder known: no row.
        assert_eq!(worktree_rows(&prefs, None, &rows).len(), 4);
        let bare = PrefStore::memory();
        let rows = plus_menu_rows(&bare, &starters, "", &[office_mac()], &[]);
        assert!(worktree_rows(&bare, None, &rows).is_empty());
    }

    /// A row of the flyout has no pin.
    #[test]
    fn a_worktree_row_toggles_no_pin() {
        let prefs = PrefStore::memory();
        remember_root(&prefs, "C:/x/a");
        let mut rows = plus_menu_rows(&prefs, &[], "", &[], &[]);
        let more = worktree_rows(&prefs, None, &rows);
        rows.extend(more);
        let before = rows.clone();
        // "Choose a folder…", "Recent folders" and its folder come first.
        for i in 3..rows.len() {
            toggle_pin_in_menu(&prefs, &mut rows, i, &[], "", &[], &[]);
        }
        assert!(pinned_roots(&prefs).is_empty());
        assert_eq!(rows, before);
    }

    fn paths(rows: &[(MenuRowData, String)]) -> Vec<&str> {
        rows.iter().map(|(_, p)| p.as_str()).collect()
    }

    /// Rule 1470 (Max, 2026-12-05: "add a toggle of whether or not to show already open folders in that view that
    /// should by default be off, so that u still see folders in that list even if they are open as tabs"): with
    /// "Hide folders open in a tab" off, the default, a folder with a tab is listed like any other, a pin too; on, it is
    /// left out as rules 1269, 1298 and 1357 say.
    #[test]
    fn open_folders_stay_listed_until_hiding_them_is_switched_on() {
        let prefs = PrefStore::memory();
        for p in [r"C:\x\c", r"C:\x\b", r"C:\x\a", r"C:\x\p"] {
            remember_root(&prefs, p);
        }
        toggle_pin(&prefs, r"C:\x\p");
        let open = vec![r"C:\x\p".to_string(), r"C:\x\a".to_string()];
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(
            paths(&rows),
            [ROW_CHOOSE, r"C:\x\p", r"C:\x\a", r"C:\x\b", r"C:\x\c"],
            "off by default: every folder is listed, open or not"
        );
        assert!(rows[1].0.trailing_filled, "the open pin stays pinned");
        set_hide_open_folders(&prefs, true);
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\x\b", r"C:\x\c"]);
        set_hide_open_folders(&prefs, false);
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(rows.len(), 5, "back off: listed again");
    }

    /// Rule 1470 (Max, 2026-12-05: "maybe 30 folders with 5 as default"): the menu lists as many recents as the setting
    /// says, 5 until it is changed and never more than 30; the pins come on top of them, as before.
    #[test]
    fn the_menu_lists_as_many_recents_as_the_setting_says() {
        let prefs = PrefStore::memory();
        for i in (0..40).rev() {
            remember_root(&prefs, &format!(r"C:\r\f{i:02}"));
        }
        let count = |p: &PrefStore| flat_rows(p, &[], "", &[], &[]).len() - 1;
        assert_eq!(count(&prefs), 5, "five by default");
        set_recent_shown(&prefs, 12);
        assert_eq!(count(&prefs), 12);
        set_recent_shown(&prefs, 30);
        let rows = flat_rows(&prefs, &[], "", &[], &[]);
        assert_eq!(rows.len(), 31);
        assert_eq!(rows[1].1, r"C:\r\f00", "the newest first");
        assert_eq!(rows[30].1, r"C:\r\f29");
        set_recent_shown(&prefs, 99);
        assert_eq!(count(&prefs), 30, "never more than 30");
        set_recent_shown(&prefs, 1);
        assert_eq!(count(&prefs), 1);
        toggle_pin(&prefs, r"C:\r\f39");
        assert_eq!(count(&prefs), 2, "a pin comes on top of the count");
        // Hiding open folders at 30: the older recents fill the open ones' spots, so the list stays full.
        set_recent_shown(&prefs, 30);
        toggle_pin(&prefs, r"C:\r\f39");
        set_hide_open_folders(&prefs, true);
        let open: Vec<String> = (0..5).map(|i| format!(r"C:\r\f{i:02}")).collect();
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(rows.len(), 31);
        assert_eq!(rows[1].1, r"C:\r\f05");
        assert_eq!(rows[30].1, r"C:\r\f34");
    }

    /// Rule 1470: the starters (Documents, Downloads, ...) still fill only the first five spots, so a count of 30 with a
    /// few recents lists no starter the user never opened.
    #[test]
    fn starters_fill_only_the_first_five_spots_whatever_the_count() {
        let prefs = PrefStore::memory();
        set_recent_shown(&prefs, 30);
        let starters: Vec<String> = [
            r"C:\u\Documents",
            r"C:\u\Downloads",
            r"C:\u\Desktop",
            r"C:\u",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows = flat_rows(&prefs, &starters, r"C:\u", &[], &[]);
        assert_eq!(
            rows.len(),
            5,
            "an empty history still gets the four starters"
        );
        for i in 0..8 {
            remember_root(&prefs, &format!(r"C:\w\r{i}"));
        }
        let rows = flat_rows(&prefs, &starters, r"C:\u", &[], &[]);
        assert_eq!(rows.len(), 9, "eight recents, no starter");
        assert!(rows.iter().all(|(_, p)| !p.starts_with(r"C:\u")));
    }

    /// Rule 1269: a recent folder whose tab is open is left out of the folder menu (rule 1298: an older recent takes its
    /// spot, when there is one).
    #[test]
    fn an_open_tabs_recent_folder_is_left_out_of_the_menu() {
        let prefs = PrefStore::memory();
        set_hide_open_folders(&prefs, true);
        for p in [r"C:\x\c", r"C:\x\b", r"C:\x\a"] {
            remember_root(&prefs, p);
        }
        let open = vec![r"C:\x\b".to_string()];
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\x\a", r"C:\x\c"]);
        assert!(rows[1].0.group);
        // Every recent open: just the first row, no note.
        let all: Vec<String> = [r"C:\x\a", r"C:\x\b", r"C:\x\c"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            labels(&flat_rows(&prefs, &[], "", &[], &all)),
            [CHOOSE_FOLDER]
        );
    }

    /// Rule 1298 (Max, 2026-11-18): his twelve recents, the seven newest each with an open tab. The menu showed "Choose
    /// a folder…" and the machine alone; the five newest recents without a tab are listed now, and a starter fills a
    /// spot only when no older recent is left.
    #[test]
    fn older_recents_fill_the_spots_of_folders_that_have_a_tab() {
        use crate::machines::Machine;
        let prefs = PrefStore::memory();
        set_hide_open_folders(&prefs, true);
        let all: Vec<String> = (0..12).map(|i| format!(r"C:\g\r{i:02}")).collect();
        // remember_root puts the newest first: r00 ends up newest.
        for p in all.iter().rev() {
            remember_root(&prefs, p);
        }
        let open: Vec<String> = all[..7].to_vec();
        let mac = Machine {
            id: "mac".into(),
            name: "Mac Mini".into(),
            kind: Some(flare_tabs::tabs::Os::Mac),
            ssh: "mini".into(),
            user: None,
            flare: "flare".into(),
            host: None,
            port: None,
            key: None,
            known_hosts: None,
            host_key: None,
            hostname: None,
            own_name: None,
            icon: None,
        };
        let rows = flat_rows(&prefs, &[], "", std::slice::from_ref(&mac), &open);
        assert_eq!(
            labels(&rows),
            [
                CLOUD_COMPUTER,
                "Mac Mini",
                CHOOSE_FOLDER,
                "r07",
                "r08",
                "r09",
                "r10",
                "r11"
            ]
        );
        assert!(rows[3].0.group && rows[3].0.trailing_icon == Some(GLYPH_PIN));
        // Only three recents without a tab: a starter makes up the rest, never one with a tab.
        let starters = vec![r"C:\g\r00".to_string(), r"C:\s\docs".to_string()];
        let few: Vec<String> = all[..9].to_vec();
        let rows = flat_rows(&prefs, &starters, "", &[], &few);
        assert_eq!(
            paths(&rows),
            [
                ROW_CHOOSE,
                r"C:\g\r09",
                r"C:\g\r10",
                r"C:\g\r11",
                r"C:\s\docs"
            ]
        );
    }

    /// Rule 1357 (amends rule 1269's "a pin always stays"; Max, 2026-11-21: his five pins all had a tab): a pinned
    /// folder with an open tab is left out too, and an older recent takes its spot. Its pin is kept: once its tab
    /// closes it is back at the top, pinned. An open starter is left out without another one taking its spot.
    #[test]
    fn an_open_pinned_folder_is_left_out_and_comes_back_when_its_tab_closes() {
        let prefs = PrefStore::memory();
        set_hide_open_folders(&prefs, true);
        for p in [r"C:\x\c", r"C:\x\b", r"C:\x\a", r"C:\x\p"] {
            remember_root(&prefs, p);
        }
        toggle_pin(&prefs, r"C:\x\p");
        let open = vec![r"C:\x\p".to_string(), r"C:\x\a".to_string()];
        let rows = flat_rows(&prefs, &[], "", &[], &open);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\x\b", r"C:\x\c"]);
        assert!(rows[1].0.group && !rows[1].0.trailing_filled);
        assert_eq!(pinned_roots(&prefs), [r"C:\x\p"], "the pin is kept");
        let rows = flat_rows(&prefs, &[], "", &[], &open[1..]);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\x\p", r"C:\x\b", r"C:\x\c"]);
        assert!(rows[1].0.trailing_filled);
        // Max's menu: five pins, each with a tab. None is listed; the recents without a tab are.
        let max = PrefStore::memory();
        set_hide_open_folders(&max, true);
        let pins: Vec<String> = (0..5).map(|i| format!(r"C:\g\pin{i}")).collect();
        for p in [r"C:\g\old2", r"C:\g\old1"] {
            remember_root(&max, p);
        }
        for p in &pins {
            remember_root(&max, p);
            toggle_pin(&max, p);
        }
        let rows = flat_rows(&max, &[], "", &[], &pins);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\g\old1", r"C:\g\old2"]);
        // A pinned starter with a tab is never offered as a starter either.
        let starters = vec![r"C:\s\one".to_string(), r"C:\s\two".to_string()];
        let s = PrefStore::memory();
        set_hide_open_folders(&s, true);
        toggle_pin(&s, r"C:\s\one");
        let rows = flat_rows(&s, &starters, "", &[], &[r"C:\s\one".to_string()]);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\s\two"]);
        let hiding = PrefStore::memory();
        set_hide_open_folders(&hiding, true);
        let rows = flat_rows(&hiding, &starters, "", &[], &[r"C:\s\one".to_string()]);
        assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\s\two"]);
    }

    /// Rule 1269: one folder however the tab spells it: a trailing slash, the other slash, the `\\?\` prefix and (on
    /// Windows) another case.
    #[test]
    fn an_open_folder_matches_whatever_its_spelling() {
        let prefs = PrefStore::memory();
        set_hide_open_folders(&prefs, true);
        remember_root(&prefs, r"C:\Work\App");
        for spelling in [r"C:\Work\App\", "C:/Work/App", r"\\?\C:\Work\App"] {
            let rows = flat_rows(&prefs, &[], "", &[], &[spelling.to_string()]);
            assert_eq!(paths(&rows), [ROW_CHOOSE], "{spelling}");
        }
        let rows = flat_rows(&prefs, &[], "", &[], &[r"c:\work\app".to_string()]);
        let hidden = rows.len() == 1;
        assert_eq!(hidden, cfg!(windows));
        // A folder below or beside it is another folder.
        for other in [r"C:\Work\App\src", r"C:\Work\Ap", r"C:\Work"] {
            let rows = flat_rows(&prefs, &[], "", &[], &[other.to_string()]);
            assert_eq!(paths(&rows), [ROW_CHOOSE, r"C:\Work\App"], "{other}");
        }
    }

    /// Rule 1357 (Max, 2026-11-21: "only recents from this pc"): a remote tab's folder is kept with its machine (rule
    /// 1213) but never listed in the + menu; the machine's own row stays. Only local tabs hide a folder, so a local path
    /// that a remote recent shares changes nothing either.
    #[test]
    fn no_remote_folder_row_is_listed_in_the_plus_menu() {
        use flare_settings::recent_roots::{remember_remote_root, remote_roots};
        let mac = office_mac();
        let prefs = PrefStore::memory();
        remember_root(&prefs, r"C:\w\a");
        remember_remote_root(&prefs, "mac", "/Users/me/proj", false);
        let open = vec!["/Users/me/proj".to_string()];
        let rows = flat_rows(&prefs, &[], "", std::slice::from_ref(&mac), &open);
        assert_eq!(
            labels(&rows),
            [CLOUD_COMPUTER, "Office-Mac-Mini", CHOOSE_FOLDER, "a"]
        );
        assert!(
            rows.iter()
                .all(|(r, p)| !r.hint.starts_with("on ") && !p.contains("/Users/me/proj")),
            "no remote folder's row"
        );
        assert_eq!(remote_roots(&prefs).len(), 1, "the remote recents are kept");
        // Only remote folders known: the note, as for nothing known.
        let only = PrefStore::memory();
        remember_remote_root(&only, "mac", "/Users/me/proj", false);
        assert_eq!(
            labels(&flat_rows(&only, &[], "", std::slice::from_ref(&mac), &[])),
            [
                CLOUD_COMPUTER,
                "Office-Mac-Mini",
                CHOOSE_FOLDER,
                "No recent folders"
            ]
        );
    }

    #[test]
    fn a_computers_menu_renames_it_and_ticks_the_icon_in_use() {
        let of = |picked, system| computer_menu_rows(picked, system);
        let rows = of(None, Some(ComputerIcon::Windows));
        let labels: Vec<&str> = rows.iter().map(|(r, _)| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Rename",
                "Change icon",
                "Automatic",
                "Windows",
                "Apple",
                "Linux",
                "Desktop",
                "Laptop",
                "Mini PC",
                "Server",
                "Cloud",
                "Home"
            ]
        );
        let ticked = |rows: &[(MenuRowData, String)]| -> Vec<String> {
            let on = rows.iter().filter(|(r, _)| r.check == Check::Ticked);
            on.map(|(_, a)| a.clone()).collect()
        };
        assert_eq!(ticked(&rows), [COMPUTER_ICON_PREFIX]);
        assert!(rows[1].0.flyout && rows[2..].iter().all(|(r, _)| r.parent == 1));
        // Automatic wears what it would be; the logos are filled and the devices are not.
        assert_eq!(rows[2].0.icon_cmd, glyph_path(GLYPH_LOGO_PC));
        assert!(rows[2..6].iter().all(|(r, _)| r.logo_icon));
        assert!(
            rows[6..]
                .iter()
                .all(|(r, _)| !r.logo_icon && !r.icon_cmd.is_empty())
        );
        let rows = of(Some(ComputerIcon::Home), None);
        assert_eq!(ticked(&rows), ["computer-icon:home"]);
        assert_eq!(rows[1].0.icon_cmd, glyph_path(GLYPH_HOME));
        assert_eq!(rows[2].0.icon, GLYPH_HELP);
    }

    #[test]
    fn glyph_paths_match_the_slint_file() {
        let slint = include_str!("../ui/glyphs.slint");
        for name in [
            GLYPH_FOLDER_FILL,
            GLYPH_PIN,
            GLYPH_COPY,
            GLYPH_CLOSE,
            GLYPH_OPEN,
            GLYPH_PASTE,
            GLYPH_LINK,
            GLYPH_FOLDER,
            GLYPH_FILE,
            GLYPH_FIND,
            GLYPH_HELP,
            GLYPH_PANEL,
            GLYPH_CHANGES,
            GLYPH_BADGE_PHONE,
            GLYPH_BADGE_GLOBE,
            GLYPH_BADGE_BELL,
            GLYPH_BADGE_MIC,
            GLYPH_BADGE_EYE,
            GLYPH_BADGE_MOON,
            GLYPH_BADGE_LOCK,
            GLYPH_BADGE_BOLT,
            GLYPH_BADGE_STAR,
            GLYPH_BADGE_PLUS,
            GLYPH_BADGE_PIN,
            GLYPH_TEST,
            GLYPH_TRASH,
            GLYPH_POINT_ARROW,
            GLYPH_LOGO_MAC,
            GLYPH_LOGO_PC,
            GLYPH_LOGO_LINUX,
            GLYPH_CLOUD,
            GLYPH_DESKTOP,
            GLYPH_LAPTOP,
            GLYPH_MINI_PC,
            GLYPH_SERVER,
            GLYPH_HOME,
            GLYPH_HISTORY,
            GLYPH_RENAME,
            GLYPH_REOPEN,
            GLYPH_SECOND_LINE,
            GLYPH_HIDE_SIDE,
            GLYPH_SHOW_SIDE,
            GLYPH_SESSION,
            GLYPH_COMPACT,
            GLYPH_FORK,
            GLYPH_END,
            GLYPH_START,
            GLYPH_TERMINAL,
            GLYPH_WORKTREE,
            GLYPH_COG,
        ] {
            let needle = format!("<string> {name}: \"{}\";", glyph_path(name));
            assert!(
                slint.contains(&needle),
                "glyph {name} differs from glyphs.slint"
            );
        }
    }

    /// Rule 1389: the web bar's More menu lists only rows with something to do, "Open in browser" first, and "Draw
    /// arrow" turns into "Stop drawing the arrow" while the mode is on, then the page's size and colours; each row
    /// carries its action, not its words.
    #[test]
    fn the_web_more_menu_lists_only_what_it_can_do() {
        let fit = PageLook::default();
        // The menu's own rows, without the flyouts'.
        let own = |rows: &[(MenuRowData, String)]| -> Vec<(String, String)> {
            rows.iter()
                .filter(|(r, _)| r.parent < 0)
                .map(|(r, a)| (r.label.clone(), a.clone()))
                .collect()
        };
        let page = [("Page size", ""), ("Colours", "")];
        let want = |first: &[(&str, &str)]| -> Vec<(String, String)> {
            first
                .iter()
                .chain(&page)
                .map(|(l, a)| ((*l).to_string(), (*a).to_string()))
                .collect()
        };
        assert_eq!(own(&web_more_rows(false, None, fit, false)), want(&[]));
        assert_eq!(
            own(&web_more_rows(true, None, fit, false)),
            want(&[("Open in browser", WEB_MORE_OPEN)])
        );
        assert_eq!(
            own(&web_more_rows(true, Some(false), fit, false)),
            want(&[
                ("Open in browser", WEB_MORE_OPEN),
                ("Draw arrow", WEB_MORE_DRAW)
            ])
        );
        assert_eq!(
            own(&web_more_rows(false, Some(true), fit, false)),
            want(&[("Stop drawing the arrow", WEB_MORE_STOP_DRAW)])
        );
        let rows = web_more_rows(true, Some(false), fit, false);
        assert_eq!(rows[0].0.icon, GLYPH_OPEN);
        assert_eq!(rows[1].0.icon, GLYPH_POINT_ARROW);
        assert!(rows.iter().all(|(r, _)| !r.disabled));
        assert!(rows[..2].iter().all(|(r, _)| !r.flyout));
        // The row's words are the page's "Open in" words (rule 1388).
        let url = crate::launcher::OpenIn::Url("https://a.example/".into());
        assert_eq!(
            crate::launcher::open_in_label(&url, None, false, false),
            WEB_MORE_OPEN_LABEL
        );
    }

    /// The labels and actions of the flyout under `head`, and the one that is ticked.
    fn choices(rows: &[(MenuRowData, String)], head: &str) -> (Vec<(String, String)>, String) {
        let at = rows.iter().position(|(r, _)| r.label == head).unwrap();
        assert!(rows[at].0.flyout, "{head}");
        let at = i32::try_from(at).unwrap();
        let kids: Vec<_> = rows.iter().filter(|(r, _)| r.parent == at).collect();
        let ticked: Vec<_> = kids
            .iter()
            .filter(|(r, _)| r.check == Check::Ticked)
            .collect();
        assert_eq!(ticked.len(), 1, "{head}");
        assert!(
            kids.iter()
                .all(|(r, _)| matches!(r.check, Check::Ticked | Check::Unpicked)),
            "{head}: every label starts at the same place"
        );
        (
            kids.iter()
                .map(|(r, a)| (r.label.clone(), a.clone()))
                .collect(),
            ticked[0].0.label.clone(),
        )
    }

    /// The page's sizes and colours are two flyouts under their own rows wherever those stand, the one in use is
    /// ticked, and "Rotate" is there only for a size that can lie on its side.
    #[test]
    fn the_web_more_menu_ticks_the_pages_size_and_colours() {
        for (open_in, draw) in [(false, None), (true, Some(false))] {
            let rows = web_more_rows(open_in, draw, PageLook::default(), false);
            let (sizes, on) = choices(&rows, "Page size");
            assert_eq!(on, "Fits the panel");
            assert_eq!(
                sizes.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
                PageSize::ALL.map(PageSize::label)
            );
            assert_eq!(sizes[1].1, "page-size:phone");
            let (colours, on) = choices(&rows, "Colours");
            assert_eq!(on, "As the app");
            assert_eq!(
                colours.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
                ["As the app", "Light", "Dark"]
            );
            assert!(!labels(&rows).contains(&"Rotate"));
        }
        let look = PageLook {
            size: PageSize::Tablet,
            rotated: true,
            scheme: Scheme::Dark,
            person: false,
        };
        let rows = web_more_rows(true, None, look, false);
        assert_eq!(choices(&rows, "Page size").1, PageSize::Tablet.label());
        assert_eq!(choices(&rows, "Colours").1, "Dark");
        let rotate = |look| {
            let rows = web_more_rows(true, None, look, false);
            let (r, a) = rows.into_iter().find(|(r, _)| r.label == "Rotate").unwrap();
            (r.check, r.parent, a)
        };
        assert_eq!(rotate(look), (Check::Ticked, -1, WEB_MORE_ROTATE.into()));
        let upright = PageLook {
            rotated: false,
            ..look
        };
        assert_eq!(rotate(upright).0, Check::Empty);
        assert!(rows.iter().all(|(r, _)| !r.label.contains('\u{2014}')));
    }

    /// Rule 251: under a pop-up the page's rows are greyed and open nothing; "Open in browser" still works.
    #[test]
    fn a_popup_greys_the_pages_size_and_colours() {
        let look = PageLook {
            size: PageSize::Phone,
            ..PageLook::default()
        };
        let rows = web_more_rows(true, None, look, true);
        assert_eq!(
            labels(&rows),
            ["Open in browser", "Page size", "Rotate", "Colours"]
        );
        assert!(!rows[0].0.disabled);
        assert!(rows[1..].iter().all(|(r, _)| r.disabled && !r.flyout));
    }

    /// Every action a row carries is read back as that choice, and what the page has already is no pick.
    #[test]
    fn a_pick_in_the_web_more_menu_gives_the_pages_new_look() {
        let old = PageLook {
            size: PageSize::Phone,
            ..PageLook::default()
        };
        for (_, action) in web_more_rows(true, Some(false), old, false) {
            let new = web_more_look(old, &action);
            if let Some(name) = action.strip_prefix(WEB_MORE_SIZE_PREFIX) {
                let size = PageSize::parse(name).unwrap();
                let want = (size != old.size).then_some((size, true));
                assert_eq!(new.map(|l| (l.size, l.person)), want);
            } else if let Some(name) = action.strip_prefix(WEB_MORE_SCHEME_PREFIX) {
                let scheme = Scheme::parse(name).unwrap();
                // New colours leave the size to the agent.
                let want = (scheme != old.scheme).then_some((scheme, false));
                assert_eq!(new.map(|l| (l.scheme, l.person)), want);
            } else if action == WEB_MORE_ROTATE {
                assert_eq!(new, Some(old.turned()));
            } else {
                assert_eq!(new, None, "{action}");
            }
        }
        for bad in ["", "page-size:", "page-size:watch", "page-colours:Dark"] {
            assert_eq!(web_more_look(old, bad), None, "{bad}");
        }
    }

    /// Rule 1281: Remove draws the Plugins page's trash, the very path its button uses.
    #[test]
    fn the_remove_rows_trash_is_the_plugins_pages_trash() {
        let trash = flare_settings::icons::BUTTON_ICONS
            .iter()
            .find(|(n, _)| *n == "trash")
            .map(|(_, p)| *p);
        assert_eq!(trash, Some(glyph_path(GLYPH_TRASH)));
    }

    /// Rule 1280: the Windows logo sits inset like the other glyphs (3 to 21) with a 3-unit cross between its panes.
    #[test]
    fn the_windows_logo_is_inset_with_a_three_unit_cross() {
        assert_eq!(
            glyph_path(GLYPH_LOGO_PC),
            "M3 3h7.5v7.5H3zm10.5 0H21v7.5h-7.5zM3 13.5h7.5V21H3zm10.5 0H21V21h-7.5z"
        );
    }

    /// Rule 1281: a machine's ⋯ menu is Test (the pulse) then Remove (the trash) in a group of its own, each carrying
    /// its choice; a computer that reaches this one gets Remove alone, with no rule above it. Neither is a logo or a
    /// filled icon, so both draw in the label's ink.
    #[test]
    fn a_machines_menu_is_test_then_remove_in_its_own_group() {
        use flare_settings::page::machines::{REMOVE_CHOICE, TEST_CHOICE};
        let rows = machine_action_rows(false);
        let got: Vec<(&str, &str, bool, &str)> = rows
            .iter()
            .map(|(r, c)| (r.label.as_str(), r.icon, r.group, *c))
            .collect();
        assert_eq!(
            got,
            [
                ("Test", GLYPH_TEST, false, TEST_CHOICE),
                ("Remove", GLYPH_TRASH, true, REMOVE_CHOICE)
            ]
        );
        assert!(
            rows.iter()
                .all(|(r, _)| !r.filled_icon && !r.logo_icon && !r.disabled)
        );
        let incoming = machine_action_rows(true);
        let got: Vec<(&str, bool, &str)> = incoming
            .iter()
            .map(|(r, c)| (r.label.as_str(), r.group, *c))
            .collect();
        assert_eq!(got, [("Remove", false, REMOVE_CHOICE)]);
    }

    #[test]
    fn every_built_in_badge_has_a_glyph_and_nothing_else_does() {
        for icon in flare_ctl::decor::BADGE_ICONS {
            let glyph = badge_glyph(icon).unwrap_or_else(|| panic!("{icon} has no glyph"));
            assert!(!glyph_path(glyph).is_empty(), "{icon}");
        }
        for icon in ["check", "dot", "", "close", "menu-copy"] {
            assert_eq!(badge_glyph(icon), None, "{icon:?}");
        }
    }

    fn bx(l: f64, t: f64, w: f64, h: f64) -> BoxF {
        BoxF {
            left: l,
            top: t,
            width: w,
            height: h,
        }
    }

    const VIEW: (f64, f64) = (1200.0, 800.0);
    const SIZE: (f64, f64) = (80.0, 26.0);

    #[test]
    fn a_name_tip_shows_after_its_rest_and_only_once() {
        let mut h = TipHost::new();
        h.request(
            "C:\\w\\a",
            bx(500.0, 4.0, 120.0, 32.0),
            TipSide::Below,
            TipKind::Name,
            0,
        );
        assert_eq!(h.next_due(), Some(TIP_SHOW_MS));
        assert!(h.poll(TIP_SHOW_MS - 1, SIZE, VIEW).is_none());
        assert!(h.poll(TIP_SHOW_MS, SIZE, VIEW).is_some());
        assert!(h.poll(TIP_SHOW_MS + 100, SIZE, VIEW).is_none());
        assert!(h.shown());
        assert_eq!(h.next_due(), None);
    }

    /// Rule 1770: an icon's tip is due the moment it is asked for.
    #[test]
    fn an_icon_tip_is_due_at_once() {
        let mut h = TipHost::new();
        h.request(
            "New tab",
            bx(500.0, 4.0, 32.0, 32.0),
            TipSide::Below,
            TipKind::Icon,
            40,
        );
        assert_eq!(h.next_due(), Some(40));
        assert!(h.poll(40, SIZE, VIEW).is_some());
    }

    #[test]
    fn the_same_request_does_not_restart_the_wait_a_new_one_does() {
        let item = bx(500.0, 4.0, 32.0, 32.0);
        let mut h = TipHost::new();
        h.request("a", item, TipSide::Below, TipKind::Name, 0);
        h.request("a", item, TipSide::Below, TipKind::Name, 300);
        assert!(h.poll(TIP_SHOW_MS, SIZE, VIEW).is_some());

        let mut g = TipHost::new();
        g.request("a", item, TipSide::Below, TipKind::Name, 0);
        g.request("b", item, TipSide::Below, TipKind::Name, 300);
        assert!(g.poll(TIP_SHOW_MS, SIZE, VIEW).is_none());
        assert!(g.poll(300 + TIP_SHOW_MS, SIZE, VIEW).is_some());
        // A different box with the same text restarts too.
        let mut k = TipHost::new();
        k.request("a", item, TipSide::Below, TipKind::Name, 0);
        k.request(
            "a",
            bx(600.0, 4.0, 32.0, 32.0),
            TipSide::Below,
            TipKind::Name,
            300,
        );
        assert!(k.poll(TIP_SHOW_MS, SIZE, VIEW).is_none());
    }

    #[test]
    fn a_clear_stops_a_pending_tip_and_hides_a_shown_one() {
        let item = bx(500.0, 4.0, 32.0, 32.0);
        let mut h = TipHost::new();
        h.request("a", item, TipSide::Below, TipKind::Name, 0);
        h.clear();
        assert!(h.poll(2000, SIZE, VIEW).is_none());
        h.request("a", item, TipSide::Below, TipKind::Name, 0);
        assert!(h.poll(TIP_SHOW_MS, SIZE, VIEW).is_some());
        assert!(h.shown());
        h.clear();
        assert!(!h.shown());
        // A press leaves nothing warm: the next name tip waits again.
        h.request("b", item, TipSide::Below, TipKind::Name, 2000);
        assert_eq!(h.next_due(), Some(2000 + TIP_SHOW_MS));
    }

    /// Rule 1770: a leave alone takes the tip away at the round's end.
    #[test]
    fn a_leave_alone_hides_the_tip_when_its_round_ends() {
        let item = bx(500.0, 4.0, 32.0, 32.0);
        let mut h = TipHost::new();
        h.request("New tab", item, TipSide::Below, TipKind::Icon, 0);
        assert!(!h.settle(0), "a request alone hides nothing");
        assert!(h.poll(0, SIZE, VIEW).is_some());
        h.request("", item, TipSide::Below, TipKind::Icon, 100);
        assert!(h.shown(), "not before the round ends");
        assert!(h.settle(100));
        assert!(!h.shown());
        assert_eq!(h.next_due(), None);
    }

    /// Rule 1770: straight from one item to the next, the next tip shows at once, in either order of enter and leave.
    #[test]
    fn a_tip_follows_the_pointer_to_the_next_item_at_once() {
        let a = bx(100.0, 4.0, 120.0, 32.0);
        let b = bx(220.0, 4.0, 120.0, 32.0);
        for enter_first in [true, false] {
            let mut h = TipHost::new();
            h.request("A", a, TipSide::Below, TipKind::Name, 0);
            assert!(h.poll(TIP_SHOW_MS, SIZE, VIEW).is_some());
            h.settle(TIP_SHOW_MS);
            let t = 2000;
            if enter_first {
                h.request("B", b, TipSide::Below, TipKind::Name, t);
                h.request("", a, TipSide::Below, TipKind::Name, t);
            } else {
                h.request("", a, TipSide::Below, TipKind::Name, t);
                h.request("B", b, TipSide::Below, TipKind::Name, t);
            }
            assert_eq!(h.next_due(), Some(t), "enter first: {enter_first}");
            assert!(h.poll(t, SIZE, VIEW).is_some());
            assert!(!h.settle(t), "the leave was A's: B stays");
            assert!(h.shown());
        }
    }

    /// Rule 1770: across a gap (the leave settles first), a name tip is still warm for a moment, then waits again.
    #[test]
    fn a_name_tip_is_warm_just_after_a_tip_went() {
        let a = bx(100.0, 4.0, 32.0, 32.0);
        let b = bx(140.0, 4.0, 120.0, 32.0);
        let mut h = TipHost::new();
        h.request("A", a, TipSide::Below, TipKind::Icon, 0);
        assert!(h.poll(0, SIZE, VIEW).is_some());
        h.settle(0);
        h.request("", a, TipSide::Below, TipKind::Icon, 1000);
        assert!(h.settle(1000));
        h.request(
            "B",
            b,
            TipSide::Below,
            TipKind::Name,
            1000 + TIP_WARM_MS - 1,
        );
        assert_eq!(h.next_due(), Some(1000 + TIP_WARM_MS - 1));
        // Later than that, a name waits its rest.
        let mut g = TipHost::new();
        g.request("A", a, TipSide::Below, TipKind::Icon, 0);
        assert!(g.poll(0, SIZE, VIEW).is_some());
        g.settle(0);
        g.request("", a, TipSide::Below, TipKind::Icon, 1000);
        g.settle(1000);
        g.request("B", b, TipSide::Below, TipKind::Name, 1000 + TIP_WARM_MS);
        assert_eq!(g.next_due(), Some(1000 + TIP_WARM_MS + TIP_SHOW_MS));
    }

    /// Rule 1773: after the wheel, an item scrolled under the still pointer shows no tip until the pointer moves.
    #[test]
    fn after_the_wheel_no_tip_shows_until_the_pointer_moves() {
        let mut h = TipHost::new();
        h.quiet();
        h.request(
            "New tab",
            bx(500.0, 4.0, 32.0, 32.0),
            TipSide::Below,
            TipKind::Icon,
            10,
        );
        assert_eq!(h.next_due(), None);
        assert!(h.poll(10, SIZE, VIEW).is_none());
        assert!(h.moved());
        assert!(!h.moved(), "once");
        assert!(h.poll(20, SIZE, VIEW).is_some());
    }

    /// Rule 1774: a tip whose item went under a still pointer (no leave ever comes) goes once the pointer is well away
    /// from the item, and a move over or just beside the item keeps it.
    #[test]
    fn a_tip_goes_when_the_pointer_strays_from_its_item() {
        let item = bx(100.0, 10.0, 32.0, 32.0);
        let mut h = TipHost::new();
        h.request("New tab", item, TipSide::Below, TipKind::Icon, 0);
        assert!(h.poll(0, SIZE, VIEW).is_some());
        assert!(!h.strayed(116.0, 26.0, 10), "over the item");
        assert!(!h.strayed(136.0, 26.0, 20), "just beside it");
        assert!(h.shown());
        assert!(h.strayed(200.0, 26.0, 30), "well away");
        assert!(!h.shown());
        assert_eq!(h.next_due(), None);
        assert!(!h.strayed(300.0, 26.0, 40), "nothing left to hide");
        // A waited-on name tip is dropped the same way, so it never shows at a place the pointer left.
        let mut g = TipHost::new();
        g.request("C:\\w", item, TipSide::Below, TipKind::Name, 0);
        assert!(g.strayed(400.0, 300.0, 100));
        assert!(g.poll(TIP_SHOW_MS, SIZE, VIEW).is_none());
    }

    #[test]
    fn a_tip_is_centred_ten_below_and_inside_the_edge() {
        let mut h = TipHost::new();
        h.request(
            "New tab",
            bx(500.0, 4.0, 32.0, 32.0),
            TipSide::Below,
            TipKind::Icon,
            0,
        );
        let s = h.poll(0, SIZE, VIEW).unwrap();
        assert_eq!(s.x + 40.0, 516.0);
        assert_eq!(s.y, 46.0);
        let mut c = TipHost::new();
        c.request(
            "Settings",
            bx(1130.0, 4.0, 32.0, 28.0),
            TipSide::Below,
            TipKind::Icon,
            0,
        );
        let s = c.poll(0, SIZE, VIEW).unwrap();
        assert!(s.x + 80.0 <= 1194.0);
    }

    #[test]
    fn a_sidebar_row_tip_sits_beside_the_row() {
        let mut h = TipHost::new();
        h.request(
            "C:\\a",
            bx(0.0, 100.0, 220.0, 46.0),
            TipSide::Right,
            TipKind::Name,
            0,
        );
        let s = h.poll(TIP_SHOW_MS, (120.0, 26.0), VIEW).unwrap();
        assert_eq!(s.side, TipSide::Right);
        assert_eq!(s.x, 230.0);
    }

    #[test]
    fn labels_helper_reads_rows() {
        let prefs = PrefStore::memory();
        assert_eq!(
            labels(&flat_rows(&prefs, &[], "", &[], &[])),
            [CHOOSE_FOLDER, "No recent folders"]
        );
    }
}
