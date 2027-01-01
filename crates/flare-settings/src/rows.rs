//! The closed row tables of the Settings pages (M7 Task 10).
//!
//! Source: Prism Terminal v0.55.6's `core/renderer/settings/{options,markOptions,helpOptions,
//! diagnosticsOptions,dictationOptions}.ts` and `components/settings/appOptions.ts`. The label,
//! subtext and keywords of every row are copied from there (Appendix C of the M7 plan); the keys
//! are Flare's own (`flare.*`, decision O10). The Explorer row reads "Add to the Explorer menu"
//! (D5). Only the Flare hotkeys row's subtext breaks the eight-word rule, on purpose (rule 1262). The
//! See-through row went with the see-through window on 2026-11-28. On 2026-12-18 the titles were shortened and every
//! subtext lost its commas (rule 1741).
//!
//! Every row carries the storage keys its module reads and writes. `ROW_ORDER` is the draw order
//! of every row; within each section the order follows the tables.

/// What control a row draws. `Registry` is the Explorer verb (read back from Windows, M9);
/// `Info` is a row that stores nothing (the version).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Choice,
    Switch,
    Range,
    Colour,
    Theme,
    Key,
    Manager,
    Action,
    Registry,
    Info,
}

/// The Prism Terminal list a row came from (its record, not a behaviour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Terminal,
    Dictation,
    Help,
    Diagnostics,
    App,
}

/// One row of a Settings page: its words, where it is drawn, and what it stores.
#[derive(Clone, Copy, Debug)]
pub struct RowDef {
    pub id: &'static str,
    pub label: &'static str,
    pub sub: &'static str,
    pub section: &'static str,
    pub page: &'static str,
    pub icon: &'static str,
    pub keywords: &'static str,
    pub keys: &'static [&'static str],
    pub kind: RowKind,
    pub source: Source,
    pub only_nvidia: bool,
}

/// The rows of the terminal list, in PT's order.
pub const TERMINAL_OPTIONS: [RowDef; 9] = [
    RowDef {
        id: "term-shell",
        label: "Default shell",
        sub: "New terminals start with this shell.",
        section: "shell",
        page: "terminal",
        icon: "shell",
        keywords: "powershell pwsh cmd command prompt bash wsl",
        keys: &["flare.term.shell"],
        kind: RowKind::Choice,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "term-font-family",
        label: "Terminal font",
        sub: "The typeface inside every terminal.",
        section: "text",
        page: "terminal",
        icon: "font",
        keywords: "typeface face monospace cascadia consolas",
        keys: &["flare.term.font"],
        kind: RowKind::Choice,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "term-font",
        label: "Terminal text size",
        sub: "Scales the text in every terminal.",
        section: "text",
        page: "terminal",
        icon: "size",
        keywords: "font zoom bigger smaller scale",
        keys: &["flare.term.fontPct"],
        kind: RowKind::Choice,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "term-caret",
        label: "Caret shape",
        sub: "How the typing point looks.",
        section: "text",
        page: "terminal",
        icon: "caret",
        keywords: "cursor caret block bar beam underline pill hollow outline shape",
        keys: &["flare.term.caretShape"],
        kind: RowKind::Choice,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "term-caret-blink",
        label: "Caret blink",
        sub: "Blinks while you are not typing.",
        section: "text",
        page: "terminal",
        icon: "caret",
        keywords: "cursor caret blink blinking flash steady tick",
        keys: &["flare.term.caretBlink"],
        kind: RowKind::Switch,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-indicator",
        label: "Working indicator",
        sub: "A line under the tab while it works.",
        section: "marks",
        page: "tabs",
        icon: "working",
        keywords: "claude codex busy working bar line mark ring spinner",
        keys: &["flare.term.agentIndicator"],
        kind: RowKind::Choice,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-color",
        label: "Agent working colour",
        sub: "Follows the accent.",
        section: "colours",
        page: "tabs",
        icon: "working",
        keywords: "color indicator busy",
        keys: &["flare.term.agentColor"],
        kind: RowKind::Colour,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-done-color",
        label: "Agent finished colour",
        sub: "Follows the terminal green.",
        section: "colours",
        page: "tabs",
        icon: "done",
        keywords: "color indicator complete",
        keys: &["flare.term.agentDoneColor"],
        kind: RowKind::Colour,
        source: Source::Terminal,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-question-color",
        label: "Agent question colour",
        sub: "Follows the terminal colours.",
        section: "colours",
        page: "tabs",
        icon: "ask",
        keywords: "color indicator waiting",
        keys: &["flare.term.agentQuestionColor"],
        kind: RowKind::Colour,
        source: Source::Terminal,
        only_nvidia: false,
    },
];

/// The dictation rows. The GPU row is offered only with an NVIDIA adapter.
pub const DICTATION_OPTIONS: [RowDef; 11] = [
    RowDef {
        id: "dictation-enabled",
        label: "Use dictation",
        sub: if cfg!(target_os = "macos") {
            "Speech to text that stays on this Mac."
        } else {
            "Speech to text that stays on this PC."
        },
        section: "dictation",
        page: "dictation",
        icon: "mic",
        keywords: "voice speech whisper talk dictate",
        keys: &["flare.dictation.enabled"],
        kind: RowKind::Switch,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-mode",
        label: "Key behaviour",
        sub: "Runs while the key is held.",
        section: "listening",
        page: "dictation",
        icon: "hand",
        keywords: "push talk hold toggle trigger",
        keys: &["flare.dictation.mode"],
        kind: RowKind::Choice,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-hotkey",
        label: "Dictation key",
        sub: "Text is pasted at the cursor.",
        section: "listening",
        page: "dictation",
        icon: "key",
        keywords: "hotkey shortcut right alt",
        keys: &["flare.dictation.hotkey"],
        kind: RowKind::Key,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-mic",
        label: "Microphone",
        sub: "Test it to see the level.",
        section: "listening",
        page: "dictation",
        icon: "mic",
        keywords: "input device level headset",
        keys: &["flare.dictation.mic"],
        kind: RowKind::Choice,
        source: Source::Dictation,
        only_nvidia: false,
    },
    // The last row of the Your words card; the words above it are the person's, so they are in no table.
    RowDef {
        id: "dictation-words",
        label: "Add a word",
        sub: "Names and words that dictation gets wrong.",
        section: "words",
        page: "dictation",
        icon: "plus",
        keywords: "vocabulary names spelling dictionary custom",
        keys: &["flare.dictation.words"],
        kind: RowKind::Choice,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-pause-media",
        label: "Pause media while dictating",
        sub: "Resumes when you stop.",
        section: "while",
        page: "dictation",
        icon: "pause",
        keywords: "music video audio",
        keys: &["flare.dictation.pauseMedia"],
        kind: RowKind::Switch,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-sounds",
        label: "Play start and stop sounds",
        sub: "A short sound when dictation starts and stops.",
        section: "while",
        page: "dictation",
        icon: "sound",
        keywords: "beep chime audio",
        keys: &["flare.dictation.sounds"],
        kind: RowKind::Switch,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-look",
        label: "Dictation look",
        sub: "How the dictation chip looks while you talk.",
        section: "while",
        page: "dictation",
        icon: "brush",
        keywords: "chip widget blob lava pill style animation colour color appearance",
        keys: &["flare.dictation.look"],
        kind: RowKind::Choice,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-model",
        label: "Voice models",
        sub: "The language you speak and its model.",
        section: "models",
        page: "dictation",
        icon: "globe",
        keywords: "spoken language locale auto detect english norwegian swedish danish german french spanish speech voice whisper parakeet nb kb download model",
        keys: &[
            "flare.dictation.model",
            "flare.dictation.language",
            "flare.dictation.voices",
        ],
        kind: RowKind::Choice,
        source: Source::Dictation,
        only_nvidia: false,
    },
    RowDef {
        id: "dictation-gpu",
        label: "GPU acceleration",
        sub: "Large models answer in under a second.",
        section: "gpu",
        page: "dictation",
        icon: "chip",
        keywords: "cuda nvidia graphics card fast",
        keys: &[],
        kind: RowKind::Manager,
        source: Source::Dictation,
        only_nvidia: true,
    },
    RowDef {
        id: "dictation-anywhere",
        label: "Dictate from any app",
        sub: "The key works with another app in front.",
        section: "anywhere",
        page: "dictation",
        icon: "mic",
        keywords: "global anywhere outside background other app widget overlay send session hotkey ctrl win",
        keys: &["flare.dictation.anywhere"],
        kind: RowKind::Switch,
        source: Source::Dictation,
        only_nvidia: false,
    },
];

/// Command help's one row.
pub const HELP_OPTIONS: [RowDef; 1] = [RowDef {
    id: "help-enabled",
    label: "Command help",
    sub: "Find a command by describing it.",
    section: "help",
    page: "terminal",
    icon: "search",
    keywords: "cheat sheet commands lookup shell",
    keys: &["flare.help.enabled"],
    kind: RowKind::Switch,
    source: Source::Help,
    only_nvidia: false,
}];

/// The diagnostics rows. None stores a key: the log flag lives in `diag.json` (M7 Task 29).
pub const DIAGNOSTICS_OPTIONS: [RowDef; 3] = [
    RowDef {
        id: "diag-verbose",
        label: "Detailed logging",
        sub: "Records every call to help find a problem.",
        section: "diagnostics",
        page: "diagnostics",
        icon: "log",
        keywords: "verbose debug log trace",
        keys: &[],
        kind: RowKind::Switch,
        source: Source::Diagnostics,
        only_nvidia: false,
    },
    RowDef {
        id: "diag-folder",
        label: "Log files",
        sub: if cfg!(target_os = "macos") {
            "Kept on this Mac and never sent."
        } else {
            "Kept on this PC and never sent."
        },
        section: "diagnostics",
        page: "diagnostics",
        icon: "folder",
        keywords: "folder open logs diagnostics jsonl",
        keys: &[],
        kind: RowKind::Action,
        source: Source::Diagnostics,
        only_nvidia: false,
    },
    RowDef {
        id: "diag-mark",
        label: "Mark a problem",
        sub: "Stamps this moment in the log.",
        section: "diagnostics",
        page: "diagnostics",
        icon: "flag",
        keywords: "stall freeze hang slow report",
        keys: &[],
        kind: RowKind::Action,
        source: Source::Diagnostics,
        only_nvidia: false,
    },
];

/// This app's own rows, in draw order (section by section, as the pages draw them).
pub const APP_OPTIONS: [RowDef; 57] = [
    RowDef {
        id: "tab-switch",
        label: "Tab switch order",
        sub: "Which tab comes next when you switch.",
        section: "window",
        page: "appearance",
        icon: "key",
        keywords: "ctrl tab mru recent order cycle switch next previous last used",
        // The sidebar's mode and width have no row: the window and the page listen to the keys the rows name
        // (`AppCtl::listen_to_rows`), so they are named here.
        keys: &[
            "flare.window.tabSwitch",
            "flare.window.sidebar",
            "flare.window.sidebarWidth",
        ],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-edges",
        label: "Panel edges",
        sub: "Lines between panels and around the window.",
        section: "window",
        page: "appearance",
        icon: "edges",
        keywords: "border lines hairline thin outline faint solid",
        keys: &["flare.window.edges"],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "app-icon",
        label: "App icon",
        sub: "The icon Flare wears while it runs.",
        section: "window",
        page: "appearance",
        icon: "app-icon",
        keywords: "dock taskbar logo look icon glass daybreak original alternate",
        keys: &["flare.window.appIcon"],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    // The Git info switch (rule 1532), its own Sidebar section; the tick list under it stores the other five keys.
    RowDef {
        id: "git-info",
        label: "Git info",
        sub: "Show small marks next to each session name.",
        section: "sidebar",
        page: "appearance",
        icon: "branch",
        keywords: "git github branch push pull commits pr pull request ci checks merged sidebar",
        keys: &[
            "flare.sidebar.git",
            "flare.sidebar.git.push",
            "flare.sidebar.git.pull",
            "flare.sidebar.git.pr",
            "flare.sidebar.git.fail",
            "flare.sidebar.git.merged",
        ],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // The Colours section (2026-12-21: no themes): Window colours, then Terminal colours. Each row is a menu of Flare,
    // named colours and Custom; a pick saves at once.
    RowDef {
        id: "window-background",
        label: "Background",
        sub: "Behind everything.",
        section: "window-colours",
        page: "appearance",
        icon: "viewer",
        keywords: "ground backdrop color colour window charcoal graphite black ink slate navy ocean teal pine moss olive brown wine rose plum indigo paper light white theme scheme palette",
        keys: &["flare.window.background"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-secondary",
        label: "Sidebar",
        sub: "The left side and panels.",
        section: "window-colours",
        page: "appearance",
        icon: "sidebar",
        keywords: "sidebar title bar panel panels secondary color colour vertical tabs deeper lighter tint theme scheme palette",
        keys: &["flare.window.secondary"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-surface",
        label: "Cards",
        sub: "Cards and menus.",
        section: "window-colours",
        page: "appearance",
        icon: "cards",
        keywords: "surface card cards menu menus raised tab tabs quick view color colour deeper lighter tint theme scheme palette",
        keys: &["flare.window.surface"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-accent",
        label: "Accent",
        sub: "Buttons and the selected tab.",
        section: "window-colours",
        page: "appearance",
        icon: "accent",
        keywords: "highlight color colour selection buttons marks amber gold lime green mint teal cyan sky blue indigo violet plum magenta pink rose red coral sand grey gray theme scheme palette",
        keys: &["flare.window.accent"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-text",
        label: "Text",
        sub: "Labels and titles.",
        section: "window-colours",
        page: "appearance",
        icon: "font",
        keywords: "text foreground ink labels titles color colour white grey black theme scheme palette",
        keys: &["flare.window.text"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-dim",
        label: "Dim text",
        sub: "Descriptions under labels.",
        section: "window-colours",
        page: "appearance",
        icon: "size",
        keywords: "dim faint muted secondary text descriptions subtext color colour theme scheme palette",
        keys: &["flare.window.dim"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "window-line",
        label: "Lines",
        sub: "Borders and lines between rows.",
        section: "window-colours",
        page: "appearance",
        icon: "edges",
        keywords: "lines borders dividers edges outline color colour theme scheme palette",
        keys: &["flare.window.line"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-bg",
        label: "Terminal background",
        sub: "Behind the text.",
        section: "term-colours",
        page: "appearance",
        icon: "terminal",
        keywords: "terminal ground background backdrop color colour same as background theme scheme palette",
        keys: &["flare.term.colour.bg"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-fg",
        label: "Terminal text",
        sub: "Normal output.",
        section: "term-colours",
        page: "appearance",
        icon: "prompt",
        keywords: "terminal text foreground output ink color colour theme scheme palette",
        keys: &["flare.term.colour.fg"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-cursor",
        label: "Cursor",
        sub: "The blinking block.",
        section: "term-colours",
        page: "appearance",
        icon: "caret",
        keywords: "cursor caret block terminal color colour theme scheme palette",
        keys: &["flare.term.colour.cursor"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-red",
        label: "Red",
        sub: "Errors.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "red errors ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.red"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-green",
        label: "Green",
        sub: "Success and added lines.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "green success added ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.green"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-yellow",
        label: "Yellow",
        sub: "Warnings.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "yellow warnings ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.yellow"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-blue",
        label: "Blue",
        sub: "Paths and keywords.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "blue paths keywords ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.blue"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-magenta",
        label: "Magenta",
        sub: "Strings and branches.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "magenta purple strings branches ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.magenta"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-cyan",
        label: "Cyan",
        sub: "Types and links.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "cyan types links ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.cyan"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "term-grey",
        label: "Grey",
        sub: "Comments and faint text.",
        section: "term-colours",
        page: "appearance",
        icon: "rainbow",
        keywords: "grey gray comments faint bright black ansi palette terminal color colour theme scheme palette",
        keys: &["flare.term.colour.grey"],
        kind: RowKind::Colour,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "newtab-mode",
        label: "Folder for new tabs",
        sub: "New tabs open in your user folder.",
        section: "opening",
        page: "terminal",
        icon: "newtab",
        keywords: "folder home directory start new tab choose",
        keys: &["flare.newtab.mode", "flare.newtab.folder"],
        kind: RowKind::Action,
        source: Source::App,
        only_nvidia: false,
    },
    // Rule 1470 (Max, 2026-12-05): how many recent folders the folder menu and the start screen list, 1 to 30, and
    // whether the menu leaves out folders that already have a tab (off by default).
    RowDef {
        id: "recent-shown",
        label: "Recent folders shown",
        sub: "How many the menu and start screen list.",
        section: "opening",
        page: "terminal",
        icon: "folder",
        keywords: "recent folders count number how many more fewer list menu new tab start screen limit",
        keys: &["flare.newtab.recentShown"],
        kind: RowKind::Range,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "recent-hide-open",
        label: "Hide folders open in a tab",
        sub: "Off lists them like any other folder.",
        section: "opening",
        page: "terminal",
        icon: "folder",
        keywords: "recent folders open already tabs hide show leave out menu new tab list",
        keys: &["flare.newtab.hideOpen"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "explorer-verb",
        label: "Add to the Explorer menu",
        sub: "Adds Open in Flare to every folder.",
        section: "opening",
        page: "terminal",
        icon: "menu",
        keywords: "context menu right click open here",
        keys: &[],
        kind: RowKind::Registry,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-keys",
        label: "Flare hotkeys",
        sub: "Text box keys for agent prompts and spare tab keys.",
        section: "keys",
        page: "terminal",
        icon: "key",
        keywords: "agent hotkeys shortcuts keyboard bindings list all show every key ctrl s page up page down sidebar agent claude codex keys select all ctrl a shift arrows word undo cut paste new line clear prompt message reopen tab folder machine browser",
        keys: &["flare.window.agentKeys"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-guard",
        label: "Keep agent sessions open",
        sub: "Keys never clear or close a running agent.",
        section: "keys",
        page: "terminal",
        icon: "key",
        keywords: "ctrl c ctrl d exit close quit clear input interrupt claude codex agent session keys protect",
        keys: &["flare.window.agentGuard"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Its sub names no key (the copy rules), so the click that opens the other place is not in it.
    RowDef {
        id: "open-links",
        label: "Open web links in",
        sub: "Where a clicked web link opens.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "web link url http https browser panel default system side open click",
        keys: &["flare.window.openLinks"],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "open-previews",
        label: "Open previews in Flare",
        sub: "Pictures and text open beside the terminal.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "link click path picture image text file preview panel side open",
        keys: &["flare.window.openPreviews"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "wrap-previews",
        label: "Wrap long lines in previews",
        sub: "Long lines continue on the next row.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "wrap long lines text file preview panel side horizontal scroll fit width",
        keys: &["flare.window.wrapPreviews"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "hover-thumbs",
        label: "Show image thumbnails on hover",
        sub: "A small picture appears over the path.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "thumbnail hover image picture path preview point mouse popover photo",
        keys: &["flare.window.hoverThumbs"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-eval",
        label: "Let agents run scripts in pages",
        sub: "Agents can run code in their web panel.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "agent claude browser web page script javascript eval run code panel",
        keys: &["flare.web.agentEval"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "app-network",
        label: "Let mini apps use the internet",
        sub: "Pages Claude writes may load from the web.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "agent claude mini app html page chart diagram network internet web online fetch",
        keys: &["flare.web.appNetwork"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "dev-preview",
        label: "Preview local servers",
        sub: "Shows a Preview button for sites you start.",
        section: "links",
        page: "terminal",
        icon: "viewer",
        keywords: "localhost 127.0.0.1 dev server vite npm port web preview chip browser panel site",
        keys: &["flare.window.devPreview"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Issue #442 (rule 1818): the agent-moves sample plugin, built in.
    RowDef {
        id: "agent-moves",
        label: "Agent animations",
        sub: "Agent icons move while they work.",
        section: "marks",
        page: "tabs",
        icon: "agents",
        keywords: "animation animate motion move moving icon hop blink spin rainbow claude codex antigravity plugin",
        keys: &["flare.window.agentMoves"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "taskbar-badge",
        label: "Badge in taskbar",
        sub: "A number on the taskbar button.",
        section: "marks",
        page: "tabs",
        icon: "taskbar",
        keywords: "count number overlay marked tabs",
        keys: &["flare.window.taskbarBadge"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Issue #442 (rule 1819).
    RowDef {
        id: "tab-line",
        label: "Second line",
        sub: "Shown under each tab name.",
        section: "tab-line",
        page: "tabs",
        icon: "sidebar",
        keywords: "path folder context bar percent window model effort git branch hide hidden none subtitle row name",
        keys: &["flare.window.tabLine"],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    // Git worktree tabs: the row over the list of worktrees, last on the Tabs page.
    RowDef {
        id: "worktrees-list",
        label: "Git worktrees",
        sub: "Extra folders of your repositories.",
        section: "worktrees",
        page: "tabs",
        icon: "branch",
        keywords: "worktree git branch folder remove clean disk size",
        keys: &[],
        kind: RowKind::Action,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "quickview-on",
        label: "Usage in the sidebar",
        sub: "Limits plus CPU and RAM under the tabs.",
        section: "quickview",
        page: "agents",
        icon: "quickview",
        keywords: "usage quick view limits rate limit five hour weekly ram cpu gpu performance status line card",
        keys: &[
            "flare.quickview.on",
            "flare.quickview.items",
            "flare.quickview.look",
        ],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "quickview-ai-claude",
        label: "Claude",
        sub: "Its tab in the quick view.",
        section: "quickview",
        page: "agents",
        icon: "quickview",
        keywords: "ais in the quick view usage limits claude anthropic tab",
        keys: &["flare.quickview.hidden_ais"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "quickview-ai-codex",
        label: "Codex",
        sub: "Its tab in the quick view.",
        section: "quickview",
        page: "agents",
        icon: "quickview",
        keywords: "ais in the quick view usage limits codex chatgpt openai tab",
        keys: &["flare.quickview.hidden_ais"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "quickview-ai-agy",
        label: "Antigravity",
        sub: "Its tab in the quick view.",
        section: "quickview",
        page: "agents",
        icon: "quickview",
        keywords: "ais in the quick view usage limits antigravity agy gemini google tab status line",
        keys: &["flare.quickview.hidden_ais"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // The chat of an agent's tab (docs/surfaces/chat-page.md): drawn and found only in a build that has it.
    RowDef {
        id: "chat-on",
        label: "Chat",
        sub: "Agent tabs can show a chat instead.",
        section: "chat",
        page: "agents",
        icon: "ask",
        keywords: "chat messages conversation bubble terminal view claude codex",
        keys: &["flare.chat.on"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "chat-new-tabs",
        label: "New agent tabs open in",
        sub: "With Chat new tabs open there too.",
        section: "chat",
        page: "agents",
        icon: "newtab",
        keywords: "chat terminal default new tab agent claude codex start view",
        keys: &["flare.chat.newTabs"],
        kind: RowKind::Choice,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "notify-ask",
        label: "Notify me when an agent asks",
        sub: "A notification when a question waits.",
        section: "notify",
        page: "agents",
        icon: "ask",
        keywords: "notification toast question alert agent claude codex asks windows banner",
        keys: &["flare.window.notifyAsk"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Owner, 2026-12-25: the ways an agent stops, each with its own switch.
    RowDef {
        id: "notify-done",
        label: "Notify me when an agent finishes",
        sub: "When its tab is out of sight.",
        section: "notify",
        page: "agents",
        icon: "done",
        keywords: "notification toast alert done finished complete ready turn claude codex banner",
        keys: &["flare.window.notifyDone"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "notify-failed",
        label: "Notify me when an agent fails",
        sub: "When it stops with an error.",
        section: "notify",
        page: "agents",
        icon: "fail",
        keywords: "notification toast alert failed failure stopped problem claude codex banner",
        keys: &["flare.window.notifyFailed"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "notify-limit",
        label: "Notify me at a usage limit",
        sub: "When Claude stops at its limit.",
        section: "notify",
        page: "agents",
        icon: "warn",
        keywords: "notification toast alert limits rate weekly 5-hour stopped banner",
        keys: &["flare.window.notifyLimit"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // The automatic messages (owner, 2026-12-25): the only settings that let Flare type by itself, both off by default.
    RowDef {
        id: "agent-continue-limit",
        label: "Continue after a usage limit",
        sub: "Tells Claude to continue after the limit resets or you switch account.",
        section: "agent-messages",
        page: "agents",
        icon: "flag",
        keywords: "automatic auto resume continue usage limit reset five hour weekly rate claude message type",
        keys: &["flare.agents.continueAfterLimit"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "agent-tell-pr",
        label: "Tell the agent about its pull request",
        sub: "Tells Claude about problems and new reviews.",
        section: "agent-messages",
        page: "agents",
        icon: "branch",
        keywords: "automatic auto pr github git ci checks failed merge conflict review comment claude message type",
        keys: &["flare.agents.tellPullRequest"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Rule 296 (owner, 2026-12-25): the hold on the system's sleep while an agent works here.
    RowDef {
        id: "keep-awake",
        label: if cfg!(target_os = "macos") {
            "Keep the Mac awake while agents work"
        } else {
            "Keep the PC awake while agents work"
        },
        sub: "The screen can still turn off.",
        section: "sleep",
        page: "agents",
        icon: "working",
        keywords: "sleep awake keep running standby power battery laptop agent work night",
        keys: &["flare.window.keepAwake"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Device panel PR 4b (rule 1319): the shutdown at quit, in the Agents page's last section, macOS only (the Agents
    // page and Find leave it out elsewhere).
    RowDef {
        id: "device-shutdown",
        label: "Shut down simulators on quit",
        sub: "Only the ones Flare started.",
        section: "device",
        page: "agents",
        icon: "device",
        keywords: "simulator iphone device xcode ios quit shutdown",
        keys: &["flare.device.shutdown_on_quit"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Machine pairing PR 2 (rule 1252): the Machines page's This computer switch. Its subtext is fixed (approved
    // mockup 2026-11-14): it never changes to say what the setup is doing.
    RowDef {
        id: "machines-sharing",
        label: "Computer sharing",
        sub: "Lets other devices control sessions on this computer.",
        section: "this-computer",
        page: "machines",
        icon: "share",
        // No "ssh" or "remote": those find Add a machine first (the Machines page's search test).
        keywords: "share sharing server login pair pairing allow devices openssh",
        keys: &["flare.machines.sharing"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    // Remote sessions PR 7: the Machines page's add row. Its words are for Find; the page draws no subtext (owner
    // pick, 2026-11-12), and a press opens the Add a machine dialog (machine pairing PR 1).
    RowDef {
        id: "machines-add",
        label: "Add a machine",
        sub: "Link a computer you reach over SSH.",
        section: "machines",
        page: "machines",
        icon: "plus",
        keywords: "remote ssh mac pc host computer link session other machine",
        keys: &[],
        kind: RowKind::Action,
        source: Source::App,
        only_nvidia: false,
    },
    // Accounts (rules 1533 to 1541): the Accounts page's add row. Its words are for Find; the page draws no subtext, and
    // a press opens a small menu of the AIs (Claude, Codex).
    RowDef {
        id: "accounts-add",
        label: "Add account",
        sub: "Sign in with another Claude or Codex account.",
        section: "accounts",
        page: "accounts",
        icon: "plus",
        keywords: "account accounts login sign in email switch claude codex avatar",
        keys: &[],
        kind: RowKind::Action,
        source: Source::App,
        only_nvidia: false,
    },
    // Switching by itself at the limit (rule 1666; Max, 2026-12-16: "a toggle to auto switch at the limit"): the one row
    // under the Accounts table, off by default.
    RowDef {
        id: "accounts-auto-switch",
        label: "Switch account at the limit",
        sub: "Switches Claude at its limit. Stopped tabs continue.",
        section: "accounts",
        page: "accounts",
        icon: "flag",
        keywords: "account accounts auto automatic switch limit usage weekly 5-hour rate claude",
        keys: &["flare.accounts.autoSwitch"],
        kind: RowKind::Switch,
        source: Source::App,
        only_nvidia: false,
    },
    RowDef {
        id: "app-version",
        label: "Version",
        sub: "The version you are running.",
        section: "about",
        page: "about",
        icon: "version",
        keywords: "update release number",
        keys: &[],
        kind: RowKind::Info,
        source: Source::App,
        only_nvidia: false,
    },
];

/// The row ids in draw order (Appendix C, the `#` column), with Flare's own rows where their pages draw them.
pub const ROW_ORDER: [&str; 81] = [
    "tab-switch",
    "window-edges",
    "app-icon",
    "git-info",
    "window-background",
    "window-secondary",
    "window-surface",
    "window-accent",
    "window-text",
    "window-dim",
    "window-line",
    "term-bg",
    "term-fg",
    "term-cursor",
    "term-red",
    "term-green",
    "term-yellow",
    "term-blue",
    "term-magenta",
    "term-cyan",
    "term-grey",
    "term-shell",
    "newtab-mode",
    "recent-shown",
    "recent-hide-open",
    "explorer-verb",
    "agent-keys",
    "agent-guard",
    "open-links",
    "open-previews",
    "wrap-previews",
    "hover-thumbs",
    "agent-eval",
    "app-network",
    "dev-preview",
    "term-font-family",
    "term-font",
    "term-caret",
    "term-caret-blink",
    "help-enabled",
    "agent-indicator",
    "agent-moves",
    "taskbar-badge",
    "tab-line",
    "agent-color",
    "agent-done-color",
    "agent-question-color",
    "worktrees-list",
    "quickview-on",
    "quickview-ai-claude",
    "quickview-ai-codex",
    "quickview-ai-agy",
    "chat-on",
    "chat-new-tabs",
    "notify-ask",
    "notify-done",
    "notify-failed",
    "notify-limit",
    "agent-continue-limit",
    "agent-tell-pr",
    "keep-awake",
    "device-shutdown",
    "dictation-enabled",
    "dictation-mode",
    "dictation-hotkey",
    "dictation-mic",
    "dictation-words",
    "dictation-pause-media",
    "dictation-sounds",
    "dictation-look",
    "dictation-model",
    "dictation-gpu",
    "dictation-anywhere",
    "machines-sharing",
    "machines-add",
    "accounts-add",
    "accounts-auto-switch",
    "diag-verbose",
    "diag-folder",
    "diag-mark",
    "app-version",
];

/// The row with this id, from any table.
pub fn row(id: &str) -> Option<&'static RowDef> {
    TERMINAL_OPTIONS
        .iter()
        .chain(DICTATION_OPTIONS.iter())
        .chain(HELP_OPTIONS.iter())
        .chain(DIAGNOSTICS_OPTIONS.iter())
        .chain(APP_OPTIONS.iter())
        .find(|r| r.id == id)
}

/// Every row, in `ROW_ORDER`.
pub fn all_rows() -> impl Iterator<Item = &'static RowDef> {
    ROW_ORDER.iter().filter_map(|id| row(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy_rules::{copy_problem, label_problem, sub_too_long};
    use crate::icons::is_setting_icon;
    use crate::pages::PAGES;
    use crate::sections::section_title;
    use std::collections::BTreeSet;

    /// The rows in the order the pages draw them: the terminal table, then dictation, help,
    /// diagnostics and this app's rows.
    fn table_order() -> Vec<&'static RowDef> {
        let mut out: Vec<&'static RowDef> = TERMINAL_OPTIONS.iter().collect();
        out.extend(DICTATION_OPTIONS.iter());
        out.extend(HELP_OPTIONS.iter());
        out.extend(DIAGNOSTICS_OPTIONS.iter());
        out.extend(APP_OPTIONS.iter());
        out
    }

    fn is_app(id: &str) -> bool {
        APP_OPTIONS.iter().any(|a| a.id == id)
    }

    /// The storage of a row as the snapshot writes it: its keys joined by `+`, or `registry`.
    fn store_text(r: &RowDef) -> String {
        if r.kind == RowKind::Registry {
            return "registry".to_string();
        }
        r.keys.join("+")
    }

    fn store_line(r: &RowDef) -> String {
        format!("{}={}", r.id, store_text(r))
    }

    #[test]
    fn the_tables_name_the_46_rows_in_row_order() {
        let ids: Vec<&str> = table_order().iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 81);
        let mut sorted_tables = ids.clone();
        sorted_tables.sort_unstable();
        let mut sorted_order: Vec<&str> = ROW_ORDER.to_vec();
        sorted_order.sort_unstable();
        assert_eq!(sorted_tables, sorted_order);
        let distinct: BTreeSet<&str> = ROW_ORDER.iter().copied().collect();
        assert_eq!(distinct.len(), 81);
        let drawn: Vec<&str> = all_rows().map(|r| r.id).collect();
        assert_eq!(drawn, ROW_ORDER.to_vec());
    }

    #[test]
    fn each_core_option_has_unique_keys_under_flare_term() {
        assert_eq!(TERMINAL_OPTIONS.len(), 9);
        let mut keys: Vec<&str> = Vec::new();
        for r in TERMINAL_OPTIONS.iter() {
            for k in r.keys {
                assert!(k.starts_with("flare.term."), "{} has key {k}", r.id);
                keys.push(k);
            }
        }
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }

    #[test]
    fn there_is_no_opacity_confirm_close_tab_width_or_tab_style_row() {
        for id in ["term-opacity", "confirm-close", "tab-width", "tab-style"] {
            assert!(row(id).is_none(), "{id} must not be a row");
        }
        for r in all_rows() {
            assert!(!r.keys.contains(&"flare.term.opacity"), "{}", r.id);
        }
    }

    /// Issue #355: the tabs are always in the sidebar, so no row picks their place and no row names the old key.
    #[test]
    fn there_is_no_tab_position_row() {
        assert!(row("tab-layout").is_none());
        for r in all_rows() {
            assert!(!r.keys.contains(&"flare.window.tabLayout"), "{}", r.id);
            assert_ne!(r.label, "Tab position");
        }
    }

    #[test]
    fn dictation_keys_are_under_flare_dictation_each_named_once_and_only_gpu_has_none() {
        assert_eq!(DICTATION_OPTIONS.len(), 11);
        let mut keys: Vec<&str> = Vec::new();
        for r in DICTATION_OPTIONS.iter() {
            if r.id == "dictation-gpu" {
                assert!(r.keys.is_empty());
                continue;
            }
            // The voice models hold the model, its language and the added languages (one page, one choice).
            let want = if r.id == "dictation-model" { 3 } else { 1 };
            assert_eq!(r.keys.len(), want, "{}", r.id);
            for k in r.keys {
                assert!(k.starts_with("flare.dictation."), "{}", r.id);
                keys.push(k);
            }
        }
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }

    #[test]
    fn help_is_its_own_list_under_flare_help() {
        assert_eq!(HELP_OPTIONS.len(), 1);
        assert_eq!(HELP_OPTIONS[0].id, "help-enabled");
        assert_eq!(HELP_OPTIONS[0].keys, &["flare.help.enabled"]);
        assert!(HELP_OPTIONS[0].keys[0].starts_with("flare.help."));
    }

    #[test]
    fn only_the_gpu_row_needs_nvidia() {
        let nvidia: Vec<&str> = all_rows().filter(|r| r.only_nvidia).map(|r| r.id).collect();
        assert_eq!(nvidia, vec!["dictation-gpu"]);
    }

    #[test]
    fn the_storage_keys_are_the_snapshot() {
        let core: Vec<String> = table_order()
            .into_iter()
            .filter(|r| !is_app(r.id))
            .map(store_line)
            .collect();
        assert_eq!(
            core,
            vec![
                "term-shell=flare.term.shell",
                "term-font-family=flare.term.font",
                "term-font=flare.term.fontPct",
                "term-caret=flare.term.caretShape",
                "term-caret-blink=flare.term.caretBlink",
                "agent-indicator=flare.term.agentIndicator",
                "agent-color=flare.term.agentColor",
                "agent-done-color=flare.term.agentDoneColor",
                "agent-question-color=flare.term.agentQuestionColor",
                "dictation-enabled=flare.dictation.enabled",
                "dictation-mode=flare.dictation.mode",
                "dictation-hotkey=flare.dictation.hotkey",
                "dictation-mic=flare.dictation.mic",
                "dictation-words=flare.dictation.words",
                "dictation-pause-media=flare.dictation.pauseMedia",
                "dictation-sounds=flare.dictation.sounds",
                "dictation-look=flare.dictation.look",
                "dictation-model=flare.dictation.model+flare.dictation.language+flare.dictation.voices",
                "dictation-gpu=",
                "dictation-anywhere=flare.dictation.anywhere",
                "help-enabled=flare.help.enabled",
                "diag-verbose=",
                "diag-folder=",
                "diag-mark=",
            ]
        );
        assert_eq!(core.len(), 24);

        let app: Vec<String> = APP_OPTIONS.iter().map(store_line).collect();
        assert_eq!(
            app,
            vec![
                "tab-switch=flare.window.tabSwitch+flare.window.sidebar+flare.window.sidebarWidth",
                "window-edges=flare.window.edges",
                "app-icon=flare.window.appIcon",
                "git-info=flare.sidebar.git+flare.sidebar.git.push+flare.sidebar.git.pull+flare.sidebar.git.pr+flare.sidebar.git.fail+flare.sidebar.git.merged",
                "window-background=flare.window.background",
                "window-secondary=flare.window.secondary",
                "window-surface=flare.window.surface",
                "window-accent=flare.window.accent",
                "window-text=flare.window.text",
                "window-dim=flare.window.dim",
                "window-line=flare.window.line",
                "term-bg=flare.term.colour.bg",
                "term-fg=flare.term.colour.fg",
                "term-cursor=flare.term.colour.cursor",
                "term-red=flare.term.colour.red",
                "term-green=flare.term.colour.green",
                "term-yellow=flare.term.colour.yellow",
                "term-blue=flare.term.colour.blue",
                "term-magenta=flare.term.colour.magenta",
                "term-cyan=flare.term.colour.cyan",
                "term-grey=flare.term.colour.grey",
                "newtab-mode=flare.newtab.mode+flare.newtab.folder",
                "recent-shown=flare.newtab.recentShown",
                "recent-hide-open=flare.newtab.hideOpen",
                "explorer-verb=registry",
                "agent-keys=flare.window.agentKeys",
                "agent-guard=flare.window.agentGuard",
                "open-links=flare.window.openLinks",
                "open-previews=flare.window.openPreviews",
                "wrap-previews=flare.window.wrapPreviews",
                "hover-thumbs=flare.window.hoverThumbs",
                "agent-eval=flare.web.agentEval",
                "app-network=flare.web.appNetwork",
                "dev-preview=flare.window.devPreview",
                "agent-moves=flare.window.agentMoves",
                "taskbar-badge=flare.window.taskbarBadge",
                "tab-line=flare.window.tabLine",
                "worktrees-list=",
                "quickview-on=flare.quickview.on+flare.quickview.items+flare.quickview.look",
                "quickview-ai-claude=flare.quickview.hidden_ais",
                "quickview-ai-codex=flare.quickview.hidden_ais",
                "quickview-ai-agy=flare.quickview.hidden_ais",
                "chat-on=flare.chat.on",
                "chat-new-tabs=flare.chat.newTabs",
                "notify-ask=flare.window.notifyAsk",
                "notify-done=flare.window.notifyDone",
                "notify-failed=flare.window.notifyFailed",
                "notify-limit=flare.window.notifyLimit",
                "agent-continue-limit=flare.agents.continueAfterLimit",
                "agent-tell-pr=flare.agents.tellPullRequest",
                "keep-awake=flare.window.keepAwake",
                "device-shutdown=flare.device.shutdown_on_quit",
                "machines-sharing=flare.machines.sharing",
                "machines-add=",
                "accounts-add=",
                "accounts-auto-switch=flare.accounts.autoSwitch",
                "app-version=",
            ]
        );
        assert_eq!(app.len(), 57);
    }

    /// Rule 1731: the relay fallback is a hidden pref, never a Settings row.
    #[test]
    fn the_live_relay_has_no_row() {
        assert!(
            all_rows().all(|r| !r.keys.contains(&"flare.accounts.liveRelay")),
            "the relay fallback stays hidden"
        );
    }

    #[test]
    fn every_row_has_a_known_section_a_known_icon_and_a_subtext() {
        for r in all_rows() {
            assert!(
                section_title(r.section).is_some(),
                "{} section {}",
                r.id,
                r.section
            );
            assert!(is_setting_icon(r.icon), "{} icon {}", r.id, r.icon);
            assert!(!r.label.is_empty(), "{} has no label", r.id);
            assert!(!r.sub.is_empty(), "{} has no subtext", r.id);
            assert!(
                PAGES.iter().any(|p| p.id == r.page),
                "{} page {}",
                r.id,
                r.page
            );
        }
    }

    #[test]
    fn the_order_inside_each_section_follows_the_tables() {
        let sections: BTreeSet<&str> = all_rows().map(|r| r.section).collect();
        for s in sections {
            let by_row_order: Vec<&str> = all_rows()
                .filter(|r| r.section == s)
                .map(|r| r.id)
                .collect();
            let by_table: Vec<&str> = table_order()
                .into_iter()
                .filter(|r| r.section == s)
                .map(|r| r.id)
                .collect();
            assert_eq!(by_row_order, by_table, "section {s}");
        }
    }

    #[test]
    fn labels_and_subs_follow_the_copy_rules() {
        for r in all_rows() {
            assert!(
                label_problem(r.label).is_none(),
                "{}: {:?}",
                r.id,
                label_problem(r.label)
            );
            assert!(
                copy_problem(r.sub).is_none(),
                "{}: {:?}",
                r.id,
                copy_problem(r.sub)
            );
            if r.id == "agent-keys" {
                // The one row over the word limit, on purpose: Flare hotkeys, whose words are Max's own (2026-11-14,
                // rule 1262).
                assert!(sub_too_long(r.sub));
            } else {
                assert!(
                    !sub_too_long(r.sub),
                    "{} subtext runs past eight words",
                    r.id
                );
            }
        }
    }

    #[test]
    fn app_ids_are_unique_and_none_is_a_core_row() {
        let app_ids: Vec<&str> = APP_OPTIONS.iter().map(|a| a.id).collect();
        let mut sorted = app_ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), app_ids.len());
        let core_ids: Vec<&str> = TERMINAL_OPTIONS
            .iter()
            .chain(DICTATION_OPTIONS.iter())
            .chain(HELP_OPTIONS.iter())
            .chain(DIAGNOSTICS_OPTIONS.iter())
            .map(|r| r.id)
            .collect();
        for id in app_ids {
            assert!(!core_ids.contains(&id), "{id} is in a core list");
        }
    }

    #[test]
    fn app_rows_name_a_known_page_and_section() {
        for r in APP_OPTIONS.iter() {
            assert!(
                PAGES.iter().any(|p| p.id == r.page),
                "{} page {}",
                r.id,
                r.page
            );
            assert!(
                [
                    "window",
                    "sidebar",
                    "opening",
                    "keys",
                    "links",
                    "window-colours",
                    "term-colours",
                    "marks",
                    "tab-line",
                    "worktrees",
                    "chat",
                    "notify",
                    "agent-messages",
                    "sleep",
                    "claude",
                    "quickview",
                    "device",
                    "this-computer",
                    "machines",
                    "accounts",
                    "about"
                ]
                .contains(&r.section),
                "{} section {}",
                r.id,
                r.section
            );
        }
    }

    #[test]
    fn every_row_key_is_stored_by_a_module() {
        // The dictation keys are read by flare-dictation's prefs module (M8 Task 7).
        let sources = [
            include_str!("../../flare-dictation/src/prefs.rs"),
            include_str!("../../flare-dictation/src/voice.rs"),
            include_str!("help_prefs.rs"),
            include_str!("term_prefs.rs"),
            include_str!("tab_line.rs"),
            include_str!("tab_switch.rs"),
            include_str!("app_icon.rs"),
            include_str!("sidebar.rs"),
            include_str!("new_tab.rs"),
            include_str!("agent_prefs.rs"),
            include_str!("chat_prefs.rs"),
            include_str!("look.rs"),
            include_str!("window_colours.rs"),
            include_str!("machine_prefs.rs"),
            include_str!("quick_view.rs"),
        ];
        for r in all_rows() {
            for k in r.keys {
                let quoted = format!("\"{k}\"");
                assert!(
                    sources.iter().any(|s| s.contains(&quoted)),
                    "{} stores {k} in no module",
                    r.id
                );
            }
        }
    }

    #[test]
    fn row_finds_by_id_and_there_is_no_see_through_row() {
        assert!(
            row("term-acrylic").is_none(),
            "the see-through window was removed"
        );
        assert!(all_rows().all(|r| !r.keys.contains(&"flare.term.seeThrough")));
        assert_eq!(
            row("explorer-verb").map(|r| r.kind),
            Some(RowKind::Registry)
        );
        assert!(row("nope").is_none());
    }
}
