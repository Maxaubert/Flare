//! The agent prompt as a text box (Max's picks, 2026-11-14; rule 1235). With agent hotkeys on and Claude in the
//! tab in front, Ctrl+A selects the prompt being typed, Shift and the arrows select, typing over a selection
//! replaces it, Ctrl+X cuts, Ctrl+Z undoes, and a few keys are translated to Claude Code's own editor keys.
//!
//! Claude Code has no selection of its own, so Flare keeps one: its own selection highlight over the prompt's
//! cells, and the char range it stands for. A selection is deleted the way rule 17 deletes one on a shell's line:
//! the caret walks to its end with arrows, then one Backspace per character.
//!
//! Pure: the screen comes in as `BoxLine`s, the answer goes out as a `Plan` (bytes for the pty, the selection
//! to show, text to copy, and whether the key then goes on its usual way).
//!
//! Claude Code's editor keys, from its interactive-mode docs (code.claude.com/docs/en/interactive-mode, read
//! 2026-11-14): Ctrl+A and Ctrl+E go to the start and end of the line, Alt+B and Alt+F jump a word back and
//! forward, Alt+D deletes to the end of the word, Ctrl+Backspace (Windows, ^H) and Option+Delete (macOS, ESC DEL)
//! delete the word before the caret, Ctrl+_ undoes the last edit. A word is a run of letters and digits.
//!
//! Codex and Antigravity (agy) too, since 2026-12-14: what each one draws and which keys its editor takes is a row of
//! `AgentPrompt`, measured on the real programs (`tests/agent_record.rs`).

use flare_agent::kinds::AgentKind;

use crate::click_caret::arrow_keys;
use crate::keys::{KeyEvent, KeyOs, is_key};

/// An agent's prompt: what it draws and the keys its editor takes. Every entry is measured on the real program.
#[derive(Debug, PartialEq, Eq)]
pub struct AgentPrompt {
    /// For the diag line.
    pub name: &'static str,
    /// What the first row starts with, in the first column.
    marks: &'static [char],
    /// Columns right of the text that stay empty: it wraps at `cols - TEXT_COL - margin`.
    margin: usize,
    /// The box may be rows with a background of their own instead of rows between two rules.
    filled: bool,
    /// The caret is always the terminal's cursor: a cell in reverse video is something else.
    cursor_only: bool,
    /// A full row has an empty one after it, for the caret.
    spill: bool,
    /// A word that would fill a row to its last cell goes to the next one when more follows it.
    tight: bool,
    /// Characters after which a long row is also cut, with no space there.
    cut_after: &'static [char],
    /// How a tall prompt says that rows are out of sight.
    tall: Tall,
    /// What a chip starts with, after the `[`.
    chips: &'static [&'static str],
    /// The arrows walk through a chip's letters (Backspace still takes it whole).
    chip_by_letter: bool,
    /// Text in the ANSI cyan is one thing to the editor (a command picked in its menu), as a chip is.
    cyan_chips: bool,
    /// `_` is part of a word.
    underscore: bool,
    /// A run of other signs is a word of its own.
    sign_words: bool,
    /// Words on the screen that say the arrows are a menu's now.
    arrows_taken: Option<&'static str>,
    /// A word under the box that says letters are commands now (its vim mode), so nothing is typed text.
    modal: &'static [&'static str],
    /// With an empty prompt the selection keys are the agent's own.
    empty_is_its: bool,
    /// The mark of a message you sent; None: Ctrl+Shift+Up and Down are the agent's.
    pub message_mark: Option<char>,
    keys: EditorKeys,
}

/// How a tall prompt says that rows are out of sight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tall {
    /// Counted in the rules: `─── ↑ 16 more ──`.
    Rules,
    /// A grey arrow in the margin of the first or the last row, no count.
    Margin,
    /// The first or last row is `↑ 25 more lines`.
    Rows,
}

/// The bytes of an editor's keys.
#[derive(Debug, PartialEq, Eq)]
struct EditorKeys {
    word_left: &'static str,
    word_right: &'static str,
    home: &'static str,
    end: &'static str,
    /// The word before the caret, where the agent runs on Windows and on a Mac.
    rubout: (&'static str, &'static str),
    delete_word: &'static str,
    /// Where the agent runs on Windows and on a Mac; None: the key is the agent's.
    undo: (&'static str, Option<&'static str>),
    /// Empties a prompt of which rows are out of sight, once per row: backward, then forward.
    wipe: (&'static str, &'static str),
    /// All of a prompt of several rows goes by walking to its end, End, and more Backspaces than it can need: how many
    /// blanks hide at a wrap cannot be seen.
    sweep: bool,
}

/// Claude Code (rules 1235, 1570, 1618 to 1622).
pub static CLAUDE: AgentPrompt = AgentPrompt {
    name: "claude",
    marks: &['\u{276f}', '!', '>', '#', '&'],
    margin: 2,
    filled: false,
    cursor_only: false,
    spill: false,
    tight: false,
    cut_after: &[],
    tall: Tall::Rules,
    chips: &[
        "Pasted text #",
        "Image #",
        "...Truncated text #",
        "\u{2726} Team setup guide #",
    ],
    chip_by_letter: false,
    cyan_chips: false,
    underscore: false,
    sign_words: false,
    arrows_taken: None,
    modal: &[],
    empty_is_its: false,
    message_mark: Some('\u{276f}'),
    keys: EditorKeys {
        word_left: "\x1bb",
        word_right: "\x1bf",
        home: "\x01",
        end: "\x05",
        // ^H is Claude's word rubout under Windows Terminal; ESC DEL is Option+Delete's.
        rubout: ("\x08", "\x1b\x7f"),
        delete_word: "\x1bd",
        undo: ("\x1f", Some("\x1f")),
        // Claude's ^U deletes to the line's start and Backspace the break before it, ^K and Delete the same forward. The
        // pairs matter: a run of 62 ^U and 62 ^K in one write was dropped by Claude 2.1.346, these were not.
        wipe: ("\x15\x7f", "\x0b\x1b[3~"),
        sweep: false,
    },
};

/// Codex 0.177.4, measured on Windows; its source (`codex-rs/tui`, tag rust-v0.177.4) has the same keys on a Mac. Its ^A
/// and ^E step to the next line at a line's end, so Home and End are sent. ^Z is its undo on Windows only, F7 everywhere.
pub static CODEX: AgentPrompt = AgentPrompt {
    name: "codex",
    marks: &['\u{203a}', '!'],
    margin: 1,
    filled: true,
    cursor_only: true,
    spill: true,
    tight: false,
    // After `?` and `|` too, but there a space is the likelier reading.
    cut_after: &['-', '/'],
    tall: Tall::Margin,
    chips: &["Pasted Content ", "Image #"],
    chip_by_letter: false,
    cyan_chips: true,
    underscore: true,
    sign_words: true,
    arrows_taken: Some("\u{2190}/\u{2192} filter"),
    modal: &["NORMAL", "VISUAL", "REPLACE"],
    // Left opens its agents, Shift+Left a queued message.
    empty_is_its: true,
    message_mark: None,
    keys: EditorKeys {
        word_left: "\x1b[1;5D",
        word_right: "\x1b[1;5C",
        home: "\x1b[H",
        end: "\x1b[F",
        rubout: ("\x17", "\x17"),
        delete_word: "\x1b[3;5~",
        undo: ("\x1b[18~", Some("\x1b[18~")),
        wipe: ("\x15\x15", "\x1b[F\x1b[3~"),
        sweep: true,
    },
};

/// Antigravity (agy) 1.5.30, measured on Windows. Never ^K (it approves a subagent's action) nor ^D (it exits). Its undo
/// is Ctrl+_ and wants the encoded key: a bare ^_ does nothing under ConPTY.
pub static AGY: AgentPrompt = AgentPrompt {
    name: "agy",
    marks: &['>', '!'],
    margin: 1,
    filled: false,
    cursor_only: false,
    spill: false,
    tight: true,
    cut_after: &[],
    tall: Tall::Rows,
    chips: &["Pasted text #", "Image #"],
    chip_by_letter: true,
    cyan_chips: false,
    underscore: true,
    sign_words: false,
    arrows_taken: None,
    // It shows nothing in its normal mode (1.5.30).
    modal: &["VISUAL"],
    empty_is_its: true,
    message_mark: None,
    keys: EditorKeys {
        word_left: "\x1b[1;5D",
        word_right: "\x1b[1;5C",
        home: "\x1b[H",
        end: "\x1b[F",
        rubout: ("\x17", "\x17"),
        delete_word: "\x1b[3;5~",
        // Not measured on a Mac, and it starts with an Escape, which clears the prompt.
        undo: ("\x1b[95;5u", None),
        wipe: ("\x15\x15", "\x1b[F\x1b[3~"),
        sweep: true,
    },
};

/// agy 1.6.1 answers `/compact` in a new conversation with a note in its empty box, the caret hidden, until the next key
/// replaces it (measured, `session-compact-sent`). With a caret on the screen the same words are a draft, and outside the
/// two rules they are a message that was sent.
pub fn agy_note(s: &BoxScreen) -> bool {
    s.cursor.is_none()
        && s.lines.windows(3).any(|w| {
            let t: String = w[1].cells.iter().map(|c| c.c).collect();
            is_rule(&w[0]) && t.trim_end() == "> Nothing to compact yet." && is_rule(&w[2])
        })
}

/// The prompt of the agent armed in a tab.
pub fn agent_prompt(kind: AgentKind) -> &'static AgentPrompt {
    match kind {
        AgentKind::Claude => &CLAUDE,
        AgentKind::Codex => &CODEX,
        AgentKind::Agy => &AGY,
    }
}

/// A prompt key: what it does (the key that does it depends on the system, see `prompt_key_of`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptKey {
    /// Ctrl+A (Cmd+A): the whole prompt is selected.
    SelectAll,
    /// Shift+Left and Shift+Right: the selection grows or shrinks by a letter.
    SelectLeft,
    SelectRight,
    /// Ctrl+Shift+Left and Right (Option+Shift on a Mac): by a word.
    SelectWordLeft,
    SelectWordRight,
    /// Shift+Home and Shift+End (Cmd+Shift+Left and Right on a Mac): to the line's start or end.
    SelectHome,
    SelectEnd,
    /// Ctrl+Left and Right (Option on a Mac): a word back or forward (Alt+B, Alt+F).
    WordLeft,
    WordRight,
    /// Home and End (Cmd+Left and Right on a Mac): the line's start or end (Ctrl+A, Ctrl+E).
    Home,
    End,
    /// Ctrl+Backspace (Option+Backspace): the word before the caret.
    DeleteWordBack,
    /// Ctrl+Delete (Option+Delete): the word after the caret (Alt+D).
    DeleteWordForward,
    /// Ctrl+Z (Cmd+Z): Claude Code's undo (Ctrl+_).
    Undo,
    /// Ctrl+X (Cmd+X): copy the selection, then delete it. Without a selection the key is Claude's.
    Cut,
    /// Ctrl+Shift+Backspace (Cmd+Shift+Backspace): the whole prompt goes, the agent keeps working.
    ClearPrompt,
    /// Ctrl+Shift+Up and Down (Cmd+Shift on a Mac): the view to your previous or next message.
    PrevMessage,
    NextMessage,
}

/// Every prompt key, in the order the Settings list names them.
pub const PROMPT_KEYS: [PromptKey; 18] = [
    PromptKey::SelectAll,
    PromptKey::SelectLeft,
    PromptKey::SelectRight,
    PromptKey::SelectWordLeft,
    PromptKey::SelectWordRight,
    PromptKey::SelectHome,
    PromptKey::SelectEnd,
    PromptKey::WordLeft,
    PromptKey::WordRight,
    PromptKey::Home,
    PromptKey::End,
    PromptKey::DeleteWordBack,
    PromptKey::DeleteWordForward,
    PromptKey::Undo,
    PromptKey::Cut,
    PromptKey::ClearPrompt,
    PromptKey::PrevMessage,
    PromptKey::NextMessage,
];

/// The Mac's Cmd+Backspace in its glyphs: it deletes to the line's start (`Input::DeleteLineBack`, Mac only).
pub const MAC_DELETE_LINE_LABEL: &str = "\u{2318}\u{232b}";

/// What the UI calls a prompt key on this system (the Mac in its glyphs).
pub fn prompt_key_label(os: KeyOs, k: PromptKey) -> &'static str {
    use PromptKey as P;
    match os {
        KeyOs::Windows => match k {
            P::SelectAll => "Ctrl+A",
            P::SelectLeft => "Shift+Left",
            P::SelectRight => "Shift+Right",
            P::SelectWordLeft => "Ctrl+Shift+Left",
            P::SelectWordRight => "Ctrl+Shift+Right",
            P::SelectHome => "Shift+Home",
            P::SelectEnd => "Shift+End",
            P::WordLeft => "Ctrl+Left",
            P::WordRight => "Ctrl+Right",
            P::Home => "Home",
            P::End => "End",
            P::DeleteWordBack => "Ctrl+Backspace",
            P::DeleteWordForward => "Ctrl+Delete",
            P::Undo => "Ctrl+Z",
            P::Cut => "Ctrl+X",
            P::ClearPrompt => "Ctrl+Shift+Backspace",
            P::PrevMessage => "Ctrl+Shift+Up",
            P::NextMessage => "Ctrl+Shift+Down",
        },
        KeyOs::Mac => match k {
            P::SelectAll => "\u{2318}A",
            P::SelectLeft => "\u{21e7}\u{2190}",
            P::SelectRight => "\u{21e7}\u{2192}",
            P::SelectWordLeft => "\u{2325}\u{21e7}\u{2190}",
            P::SelectWordRight => "\u{2325}\u{21e7}\u{2192}",
            P::SelectHome => "\u{21e7}\u{2318}\u{2190}",
            P::SelectEnd => "\u{21e7}\u{2318}\u{2192}",
            P::WordLeft => "\u{2325}\u{2190}",
            P::WordRight => "\u{2325}\u{2192}",
            P::Home => "\u{2318}\u{2190}",
            P::End => "\u{2318}\u{2192}",
            P::DeleteWordBack => "\u{2325}\u{232b}",
            P::DeleteWordForward => "\u{2325}\u{2326}",
            P::Undo => "\u{2318}Z",
            P::Cut => "\u{2318}X",
            P::ClearPrompt => "\u{21e7}\u{2318}\u{232b}",
            P::PrevMessage => "\u{21e7}\u{2318}\u{2191}",
            P::NextMessage => "\u{21e7}\u{2318}\u{2193}",
        },
    }
}

fn mods(e: &KeyEvent) -> (bool, bool, bool, bool) {
    (e.ctrl, e.shift, e.alt, e.meta)
}

/// The prompt key this key press is, on this system; None for any other key.
pub fn prompt_key_of(e: &KeyEvent, os: KeyOs) -> Option<PromptKey> {
    use PromptKey as P;
    if !e.pressed {
        return None;
    }
    let key = e.key.as_str();
    match os {
        KeyOs::Windows => match (mods(e), key) {
            ((true, false, false, false), _) if is_key(e, 'a') => Some(P::SelectAll),
            ((true, false, false, false), _) if is_key(e, 'z') => Some(P::Undo),
            ((true, false, false, false), _) if is_key(e, 'x') => Some(P::Cut),
            ((false, true, false, false), "ArrowLeft") => Some(P::SelectLeft),
            ((false, true, false, false), "ArrowRight") => Some(P::SelectRight),
            ((true, true, false, false), "ArrowLeft") => Some(P::SelectWordLeft),
            ((true, true, false, false), "ArrowRight") => Some(P::SelectWordRight),
            ((false, true, false, false), "Home") => Some(P::SelectHome),
            ((false, true, false, false), "End") => Some(P::SelectEnd),
            ((true, false, false, false), "ArrowLeft") => Some(P::WordLeft),
            ((true, false, false, false), "ArrowRight") => Some(P::WordRight),
            ((false, false, false, false), "Home") => Some(P::Home),
            ((false, false, false, false), "End") => Some(P::End),
            ((true, false, false, false), "Backspace") => Some(P::DeleteWordBack),
            ((true, false, false, false), "Delete") => Some(P::DeleteWordForward),
            ((true, true, false, false), "Backspace") => Some(P::ClearPrompt),
            ((true, true, false, false), "ArrowUp") => Some(P::PrevMessage),
            ((true, true, false, false), "ArrowDown") => Some(P::NextMessage),
            _ => None,
        },
        KeyOs::Mac => {
            match (mods(e), key) {
                ((false, false, false, true), _) if is_key(e, 'a') => Some(P::SelectAll),
                ((false, false, false, true), _) if is_key(e, 'z') => Some(P::Undo),
                ((false, false, false, true), _) if is_key(e, 'x') => Some(P::Cut),
                ((false, true, false, false), "ArrowLeft") => Some(P::SelectLeft),
                ((false, true, false, false), "ArrowRight") => Some(P::SelectRight),
                ((false, true, true, false), "ArrowLeft") => Some(P::SelectWordLeft),
                ((false, true, true, false), "ArrowRight") => Some(P::SelectWordRight),
                ((false, true, false, true), "ArrowLeft")
                | ((false, true, false, false), "Home") => Some(P::SelectHome),
                ((false, true, false, true), "ArrowRight")
                | ((false, true, false, false), "End") => Some(P::SelectEnd),
                ((false, false, true, false), "ArrowLeft") => Some(P::WordLeft),
                ((false, false, true, false), "ArrowRight") => Some(P::WordRight),
                ((false, false, false, true), "ArrowLeft")
                | ((false, false, false, false), "Home") => Some(P::Home),
                ((false, false, false, true), "ArrowRight")
                | ((false, false, false, false), "End") => Some(P::End),
                ((false, false, true, false), "Backspace") => Some(P::DeleteWordBack),
                ((false, false, true, false), "Delete") => Some(P::DeleteWordForward),
                ((false, true, false, true), "Backspace") => Some(P::ClearPrompt),
                ((false, true, false, true), "ArrowUp") => Some(P::PrevMessage),
                ((false, true, false, true), "ArrowDown") => Some(P::NextMessage),
                _ => None,
            }
        }
    }
}

// ---- the prompt on the screen ------------------------------------------------------------------------------------

/// One cell of a screen row, as the prompt reader needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxCell {
    /// The character (' ' for an empty cell).
    pub c: char,
    /// 1, 2 for a wide character, 0 for the spacer after one.
    pub width: u8,
    /// Reverse video: Claude draws its caret this way, unless it shows the terminal's own cursor (rule 1618).
    pub caret: bool,
    /// Dim or grey: a placeholder or a suggestion, not typed text.
    pub ghost: bool,
    /// A background of its own (whatever colour): Codex draws its box this way.
    pub fill: bool,
    /// The ANSI cyan: what Codex writes a picked command in.
    pub cyan: bool,
}

impl BoxCell {
    pub fn plain(c: char) -> Self {
        Self {
            c,
            width: 1,
            caret: false,
            ghost: false,
            fill: false,
            cyan: false,
        }
    }

    fn blank(&self) -> bool {
        self.c == ' ' || self.c == '\0' || self.c == '\u{a0}'
    }

    /// Typed text: a character that is not a ghost.
    fn ink(&self) -> bool {
        !self.blank() && !self.ghost && self.width != 0
    }
}

/// One row of the live screen: its absolute row (0 is the top of the scrollback) and its cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxLine {
    pub row: usize,
    pub cells: Vec<BoxCell>,
}

impl BoxLine {
    /// A row of plain text (tests and probes).
    pub fn text(row: usize, s: &str) -> Self {
        Self {
            row,
            cells: s.chars().map(BoxCell::plain).collect(),
        }
    }

    /// A row with a background of its own from edge to edge.
    fn filled(&self) -> bool {
        self.cells.first().is_some_and(|c| c.fill) && self.cells.last().is_some_and(|c| c.fill)
    }

    fn blank(&self) -> bool {
        self.cells.iter().all(BoxCell::blank)
    }
}

/// The live screen as the prompt reader takes it: the rows and the terminal's cursor, read together, so no reader of
/// the box can leave the cursor out (rule 1618).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxScreen {
    pub lines: Vec<BoxLine>,
    pub cols: usize,
    /// The terminal's cursor as (index into `lines`, column); None while the program hides it.
    pub cursor: Option<(usize, usize)>,
}

/// Why the prompt box cannot be read: the diag line says it by `name` (rule 1622).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unread {
    /// No rule on the screen: another program, a picker, a panel.
    NoRule,
    /// Only one rule: a question or a panel under a rule.
    OneRule,
    /// Nothing between the two rules.
    EmptyBox,
    /// The first row between the rules has no prompt mark: a question.
    NoMark,
    /// A box, with no reverse-video caret in it and the terminal's cursor hidden.
    CursorHidden,
    /// A box, with no reverse-video caret in it and the terminal's cursor somewhere else.
    CursorOutside,
    /// A menu has the arrow keys now.
    ArrowsTaken,
    /// The agent's vim mode, and not its insert mode.
    VimMode,
    /// The caret stands between the letters of a chip.
    InChip,
}

impl Unread {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoRule => "no-rule",
            Self::OneRule => "one-rule",
            Self::EmptyBox => "empty-box",
            Self::NoMark => "no-mark",
            Self::CursorHidden => "cursor-hidden",
            Self::CursorOutside => "cursor-outside",
            Self::ArrowsTaken => "arrows-taken",
            Self::VimMode => "vim-mode",
            Self::InChip => "in-chip",
        }
    }
}

/// What a chip (`[Pasted text #1 +11 lines]`, `[Image #1]`) is in `PromptText::chars`: one character, as it is for
/// Claude's caret and its Backspace (rule 1620).
pub const CHIP: char = '\u{fffc}';

/// One character of the prompt and where it is drawn. A line break has the cell just after its line's text, and so
/// has the space Claude wrapped a line at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PChar {
    pub c: char,
    pub row: usize,
    pub col: usize,
    /// Where it ends: its last row and the column after it (a chip may be wrapped).
    pub end: (usize, usize),
    /// How many arrow keys cross it.
    pub steps: usize,
}

impl PChar {
    fn at(c: char, row: usize, col: usize, width: u8) -> Self {
        Self {
            c,
            row,
            col,
            end: (row, col + usize::from(width.max(1))),
            steps: 1,
        }
    }
}

/// The prompt being typed, as read from the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptText {
    /// Whose prompt it is.
    pub agent: &'static AgentPrompt,
    pub chars: Vec<PChar>,
    /// The caret, as a char index (0..=len).
    pub caret: usize,
    /// The first and last screen rows of the box's text (absolute).
    pub rows: (usize, usize),
    /// Rows of a tall prompt scrolled out above and below (`↑ 16 more` in Claude's rules, rule 1621); `UNCOUNTED` where
    /// the agent says only that there are some.
    pub hidden: (usize, usize),
    /// What each `CHIP` shows, in order.
    pub chips: Vec<String>,
    /// The mark is the `!` of shell mode.
    pub shell: bool,
}

/// A rule of the prompt box: 20 or more box-drawing dashes and nothing else.
fn is_rule(l: &BoxLine) -> bool {
    let mut dashes = 0;
    for c in &l.cells {
        if c.c == '\u{2500}' {
            dashes += 1;
        } else if !c.blank() {
            return false;
        }
    }
    dashes >= 20
}

/// The top rule of a named session's box (Claude Code 2.1.346, recorded; rule 1570): the session's name sits in the
/// rule near its right end, `──── name ─`. A long name leaves no dashes before it and ends cut: ` long name… ─`.
/// So: dashes from the first column up to a blank, then the name, then a blank and one dash at the right edge.
fn is_labelled_rule(l: &BoxLine) -> bool {
    let cells = &l.cells;
    let Some(e) = cells.iter().rposition(|c| !c.blank()) else {
        return false;
    };
    if cells[e].c != '\u{2500}' || e + 2 < cells.len() || e < 3 || !cells[e - 1].blank() {
        return false;
    }
    let k = cells.iter().position(BoxCell::blank).unwrap_or(e);
    if cells[..k].iter().any(|c| c.c != '\u{2500}') || k + 1 >= e - 1 {
        return false;
    }
    let label = &cells[k + 1..e - 1];
    let Some(last) = label.iter().rposition(|c| !c.blank()) else {
        return false;
    };
    // With no dash before it, the name must be one Claude cut short: a typed row never passes for the rule.
    k > 0 || label[last].c == '\u{2026}'
}

/// A rule that also counts the rows a tall prompt has scrolled out (Claude Code 2.1.346, rule 1621): `─── ↑ 16 more ──`
/// at the top, with the session's name after it or not, `─── ↓ 16 more ──` at the bottom. The count, and the rule with
/// the count taken out (dashes again).
fn without_count(l: &BoxLine, arrow: char) -> Option<(BoxLine, usize)> {
    let at = l
        .cells
        .iter()
        .position(|c| !c.blank() && c.c != '\u{2500}')?;
    if at < 2 || l.cells[at].c != arrow || !l.cells[at - 1].blank() || l.cells[0].blank() {
        return None;
    }
    let label: String = l.cells[at + 1..].iter().map(|c| c.c).take(16).collect();
    let digits: String = label
        .strip_prefix(' ')?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let n: usize = digits.parse().ok()?;
    if !label[1 + digits.len()..].starts_with(" more ") {
        return None;
    }
    // The blank before the arrow, the arrow, " N more ".
    let mut rest = l.clone();
    for c in &mut rest.cells[at - 1..at + 1 + 1 + digits.len() + 6] {
        *c = BoxCell::plain('\u{2500}');
    }
    Some((rest, n))
}

/// The box's top rule, and the rows scrolled out above it.
fn top_rule(l: &BoxLine) -> Option<usize> {
    let ok = |l: &BoxLine| is_rule(l) || is_labelled_rule(l);
    // The count first: it could pass for a name.
    match without_count(l, '\u{2191}') {
        Some((rest, n)) if ok(&rest) => Some(n),
        _ => ok(l).then_some(0),
    }
}

/// The box's bottom rule (no name on it), and the rows scrolled out below it.
fn bottom_rule(l: &BoxLine) -> Option<usize> {
    if is_rule(l) {
        return Some(0);
    }
    without_count(l, '\u{2193}')
        .filter(|(rest, _)| is_rule(rest))
        .map(|(_, n)| n)
}

/// The marks Claude starts its prompt with, in the first column: `❯`, `!` in shell mode, and the ones of its other
/// modes and of a console without the sign. Nothing else: a question has a row between two rules too, and it starts
/// with `←` or `☐` (rule 1619). Its ink says nothing: Claude dims its mark while something runs. Codex and agy have marks
/// of their own (`AgentPrompt::marks`); for the diag line's shape any of them is one.
fn is_mark(c: char) -> bool {
    [&CLAUDE, &CODEX, &AGY].iter().any(|a| a.marks.contains(&c))
}

/// The column the prompt's text starts in, on every row: after the mark and a blank.
const TEXT_COL: usize = 2;

/// Rows out of sight that the agent does not count. The keys that empty a tall prompt go once per row, and Codex takes
/// some seconds for a few hundred of them, so a prompt with more rows out of sight keeps the rest (rule 1235).
const UNCOUNTED: usize = 100;

/// Codex's box on a ground of its own: the rows with a fill around the cursor, from a row with the mark that has an
/// empty filled row above it, to the empty filled row at the bottom. The range of the text's rows. Sent messages look
/// the same, so only the one with the cursor counts.
fn filled_rows(a: &AgentPrompt, s: &BoxScreen) -> Option<(usize, usize)> {
    let lines = &s.lines;
    let at = s.cursor?.0;
    let top = (0..=at)
        .rev()
        .take_while(|&i| lines.get(i).is_some_and(BoxLine::filled))
        .find(|&i| {
            lines[i]
                .cells
                .first()
                .is_some_and(|c| a.marks.contains(&c.c))
        })?;
    let pad = lines.get(top.checked_sub(1)?)?;
    let end = (at..lines.len())
        .take_while(|&i| lines[i].filled())
        .last()?;
    (pad.filled() && pad.blank() && lines[end].blank() && end > at).then_some((top, end))
}

/// The rows between two plain rules around the cursor (agy, and Codex where it does not know the ground's colour). Its
/// menus may draw rules of their own.
fn ruled_rows(s: &BoxScreen) -> Result<(usize, usize), Unread> {
    if !s.lines.iter().any(is_rule) {
        return Err(Unread::NoRule);
    }
    let at = s.cursor.ok_or(Unread::CursorHidden)?.0;
    let top = (0..at).rev().find(|&i| is_rule(&s.lines[i]));
    let end = (at..s.lines.len()).find(|&i| is_rule(&s.lines[i]));
    match (top, end) {
        (Some(t), Some(e)) if e > t + 1 => Ok((t + 1, e)),
        (None, None) => Err(Unread::NoRule),
        _ => Err(Unread::OneRule),
    }
}

/// agy's row for the rows out of sight: grey, `↑ 25 more lines` or `↓ 1 more lines`, after the mark's columns.
fn more_lines(l: &BoxLine, arrow: char) -> Option<usize> {
    let cells = l.cells.get(TEXT_COL..)?;
    if cells.iter().any(BoxCell::ink) {
        return None;
    }
    let t: String = cells.iter().map(|c| c.c).collect();
    let t = t.trim_end().strip_prefix(arrow)?.strip_prefix(' ')?;
    t.strip_suffix(" more lines")
        .or_else(|| t.strip_suffix(" more line"))?
        .parse()
        .ok()
}

/// The prompt box on the live screen: Claude Code's input between its two rules, the first row starting with the
/// prompt mark. An error says why there is none (a question is up, another program draws). The bottom rule is plain;
/// the top one may carry the session's name (`is_labelled_rule`), both a count (`without_count`).
///
/// The caret (rule 1618) is the one reverse-video cell of the box, or, with Claude's native cursor (the server flag
/// `tengu_native_cursor`, or CLAUDE_CODE_NATIVE_CURSOR), the terminal's own cursor when it is shown and in the box's
/// text. A hidden cursor is none: Claude hides it on its pickers and questions.
///
/// Claude wraps a long line itself, at `cols - 4`, so a row break is a typed line break, a wrap at a space (the space
/// is a character of the prompt, drawn as nothing), or a word cut because it is longer than a row (no character).
/// Judged as the word wrap does: when the next row's first word would have fitted on this row, the break was typed. A
/// line break typed where the next word would not have fitted reads as a space: the count of characters is the same.
pub fn read_box(s: &BoxScreen) -> Result<PromptText, Unread> {
    read_prompt(&CLAUDE, s)
}

/// The prompt box of `a` on the live screen (Claude's is told at `read_box`). Codex and agy draw theirs the same way but
/// for what their `AgentPrompt` says; with them the box is the one the terminal's cursor is in.
pub fn read_prompt(a: &'static AgentPrompt, s: &BoxScreen) -> Result<PromptText, Unread> {
    let (mut first, end, mut above, mut below) = if a.tall == Tall::Rules {
        claude_rows(s)?
    } else {
        let filled = if a.filled { filled_rows(a, s) } else { None };
        let (first, end) = match filled {
            Some(r) => r,
            None => ruled_rows(s)?,
        };
        (first, end, 0, 0)
    };
    let mut rows = &s.lines[first..end];
    // A tall prompt's first rows may be scrolled out: Claude's mark with them.
    let cells = &rows[0].cells;
    let marked = if a.tall == Tall::Rules && above > 0 {
        cells.iter().take(TEXT_COL).all(BoxCell::blank)
    } else {
        cells
            .first()
            .is_some_and(|c| a.marks.contains(&c.c) && !c.caret)
            && cells.get(1).is_none_or(|c| c.blank() || c.caret)
    };
    if !marked {
        return Err(Unread::NoMark);
    }
    let shell = above == 0 && cells[0].c == '!';
    match a.tall {
        Tall::Rules => {}
        Tall::Margin => {
            let edge = |l: &BoxLine, arrow| {
                if l.cells.last().is_some_and(|c| c.c == arrow && c.ghost) {
                    UNCOUNTED
                } else {
                    0
                }
            };
            above = edge(&rows[0], '\u{2191}');
            below = edge(&rows[rows.len() - 1], '\u{2193}');
        }
        Tall::Rows => {
            if let Some(n) = more_lines(&rows[0], '\u{2191}') {
                above = n;
                rows = &rows[1..];
                first += 1;
            }
            if let Some(n) = rows.last().and_then(|l| more_lines(l, '\u{2193}')) {
                below = n;
                rows = &rows[..rows.len() - 1];
            }
            if rows.is_empty() {
                return Err(Unread::EmptyBox);
            }
        }
    }
    if let Some(words) = a.arrows_taken
        && s.lines.iter().any(|l| {
            let t: String = l.cells.iter().map(|c| c.c).collect();
            t.contains(words)
        })
    {
        return Err(Unread::ArrowsTaken);
    }
    if !a.modal.is_empty()
        && s.lines[end..].iter().any(|l| {
            let t: String = l.cells.iter().map(|c| c.c).collect();
            t.split_whitespace().any(|w| a.modal.contains(&w))
        })
    {
        return Err(Unread::VimMode);
    }
    let (caret_at, drawn) = find_caret(a, s, first, rows)?;

    let mut chars: Vec<PChar> = Vec::new();
    let mut caret = None;
    let wrap = s.cols.saturating_sub(TEXT_COL + a.margin);
    // The previous row's text: how many cells it used, the column after it, and its last word's cells.
    let mut prev: Option<(usize, usize, usize)> = None;
    for (ri, l) in rows.iter().enumerate() {
        // A continuation row is indented like the first; a row with text in the indent starts at 0.
        let start = if l.cells.iter().take(TEXT_COL).any(BoxCell::ink) && ri > 0 {
            0
        } else {
            TEXT_COL
        };
        let is_caret_row = caret_at.0 == ri;
        // The row's text ends after its last typed cell, or after the caret.
        let end = l
            .cells
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(ci, c)| c.ink() || (is_caret_row && *ci == caret_at.1))
            .map(|(ci, c)| ci + usize::from(c.width.max(1)))
            .max()
            .unwrap_or(start);
        // The caret cell is a character when typed text follows it on its row, or when it covers a typed character; a
        // blank caret at a row's end, or one on a placeholder's or a suggestion's first letter, is not. A caret drawn
        // in reverse video hides that letter's own ink, so the letter after it tells.
        let caret_is_char = is_caret_row && {
            let cell = l.cells[caret_at.1];
            let ink_after = l.cells.iter().skip(caret_at.1 + 1).any(BoxCell::ink);
            let next_ghost = l.cells.get(caret_at.1 + 1).is_some_and(|c| c.ghost);
            ink_after
                || if drawn {
                    !cell.blank() && !next_ghost
                } else {
                    cell.ink()
                }
        };
        let row_text_end = if is_caret_row && !caret_is_char && caret_at.1 + 1 >= end {
            caret_at.1
        } else {
            end
        };
        let first_word = l
            .cells
            .iter()
            .skip(start)
            .take_while(|c| c.ink() || c.width == 0)
            .map(|c| usize::from(c.width))
            .sum::<usize>();
        if let Some((used, end_col, last_word)) = prev {
            let follows = usize::from(a.tight && row_text_end > start + first_word);
            let soft = used > 0 && first_word > 0 && used + 1 + first_word + follows > wrap;
            let cut = soft && used >= wrap && last_word + first_word > wrap;
            // A row filled to its last cell has the caret after it on a blank row of its own (recorded).
            let last = is_caret_row && ri + 1 == rows.len();
            let spill = used == wrap && (last || a.spill) && row_text_end == start;
            // Codex also cuts after a hyphen or a slash, where there is no space.
            let joined = soft && {
                let mut back = rows[ri - 1].cells[..end_col].iter().rev();
                back.next().is_some_and(|c| a.cut_after.contains(&c.c))
                    && back.next().is_some_and(BoxCell::ink)
            };
            if !cut && !spill && !joined {
                // The break sits in the cell after the line's text, on the line it ends.
                let c = if soft { ' ' } else { '\n' };
                chars.push(PChar::at(c, rows[ri - 1].row, end_col, 1));
            }
        }
        for (ci, cell) in l.cells.iter().enumerate().take(end).skip(start) {
            if cell.width == 0 {
                continue;
            }
            if is_caret_row && ci == caret_at.1 {
                caret = Some(chars.len());
                if !caret_is_char {
                    continue;
                }
            }
            if ci >= row_text_end {
                continue;
            }
            let c = if cell.blank() { ' ' } else { cell.c };
            chars.push(PChar::at(c, l.row, ci, cell.width));
        }
        let last_word = l.cells[start.min(row_text_end)..row_text_end]
            .iter()
            .rev()
            .take_while(|c| c.ink() || c.width == 0)
            .map(|c| usize::from(c.width))
            .sum();
        prev = Some((row_text_end.saturating_sub(start), row_text_end, last_word));
    }
    let mut t = PromptText {
        agent: a,
        chars,
        caret: caret.ok_or(Unread::CursorOutside)?,
        rows: (rows[0].row, rows[rows.len() - 1].row),
        hidden: (above, below),
        chips: Vec::new(),
        shell,
    };
    let cyan = |p: &PChar| {
        a.cyan_chips
            && p.c != '\n'
            && rows[p.row - rows[0].row]
                .cells
                .get(p.col)
                .is_some_and(|c| c.cyan)
    };
    if !t.join_chips(cyan) {
        return Err(Unread::InChip);
    }
    Ok(t)
}

/// Claude's box: the index of its first text row and of its bottom rule, and the rows scrolled out above and below.
fn claude_rows(s: &BoxScreen) -> Result<(usize, usize, usize, usize), Unread> {
    let lines = &s.lines;
    let (low, below) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, l)| bottom_rule(l).map(|n| (i, n)))
        .ok_or(Unread::NoRule)?;
    let (top, above) = lines[..low]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, l)| top_rule(l).map(|n| (i, n)))
        .ok_or(Unread::OneRule)?;
    if low < top + 2 {
        return Err(Unread::EmptyBox);
    }
    Ok((top + 1, low, above, below))
}

/// The caret in the box's rows as (row index, column), and whether it is drawn in reverse video. `first` is the index
/// of the box's first row on the screen.
fn find_caret(
    a: &AgentPrompt,
    s: &BoxScreen,
    first: usize,
    rows: &[BoxLine],
) -> Result<((usize, usize), bool), Unread> {
    let mut drawn = rows.iter().enumerate().flat_map(|(ri, l)| {
        l.cells
            .iter()
            .enumerate()
            .skip(TEXT_COL)
            .filter(|(_, c)| c.caret && !a.cursor_only)
            .map(move |(ci, _)| (ri, ci))
    });
    let (one, more) = (drawn.next(), drawn.next().is_some());
    let cursor = s.cursor.and_then(|(r, c)| {
        let ri = r.checked_sub(first).filter(|&ri| ri < rows.len())?;
        (c >= TEXT_COL && c < rows[ri].cells.len()).then_some((ri, c))
    });
    match (one, cursor) {
        // Several reverse cells are no caret (a selection Claude draws itself), the cursor is.
        (Some(_), Some(c)) if more => Ok((c, false)),
        (Some(c), _) => Ok((c, true)),
        (None, Some(c)) => Ok((c, false)),
        (None, None) if s.cursor.is_some() => Err(Unread::CursorOutside),
        (None, None) => Err(Unread::CursorHidden),
    }
}

/// The length in chars of the chip that starts at `chars[0]`, if one does: the agent's own names for a paste, a picture
/// and the like (Claude 2.1.346: `[Pasted text #1 +11 lines]`, `[Image #1]`, `[...Truncated text #1 +9 lines...]`; Codex
/// 0.177.4: `[Pasted Content 2330 chars]`, with ` #2` after it for a second of that size; agy 1.5.30: `[Pasted text #1
/// +60 lines]`).
fn chip_len(names: &[&str], chars: &[PChar]) -> Option<usize> {
    if chars.first()?.c != '[' {
        return None;
    }
    let close = chars.iter().take(64).position(|p| p.c == ']')?;
    let body: String = chars[1..close].iter().map(|p| p.c).collect();
    let rest = names.iter().find_map(|n| body.strip_prefix(n))?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let tail = rest[digits..].trim_end_matches("...");
    let number = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    let sized = tail
        .strip_prefix(" chars")
        .is_some_and(|t| t.is_empty() || t.strip_prefix(" #").is_some_and(number))
        || tail
            .strip_prefix(" +")
            .and_then(|t| t.strip_suffix(" lines").or_else(|| t.strip_suffix(" line")))
            .is_some_and(number);
    (digits > 0 && (tail.is_empty() || sized)).then_some(close + 1)
}

/// The shape of the screen's last 16 rows that are not blank, for the diag line when the box cannot be read (rules
/// 1570 and 1622): one letter per row, from the top down. `R` a plain rule, `L` a rule with a name, `U` and `D` a rule
/// with a count of the rows above or below, `r` another row of 20 or more dashes, `M` a row that starts with a prompt
/// mark, `F` another row with a background of its own, `T` any other row. Then the number of reverse-video cells. Never a character of the screen: the prompt is
/// private.
pub fn box_shape(lines: &[BoxLine]) -> String {
    let mut rows: Vec<char> = lines
        .iter()
        .rev()
        .filter(|l| !l.blank() || l.filled())
        .take(16)
        .map(|l| {
            if is_rule(l) {
                'R'
            } else if top_rule(l).is_some_and(|n| n > 0) {
                'U'
            } else if is_labelled_rule(l) {
                'L'
            } else if bottom_rule(l).is_some() {
                'D'
            } else if l.cells.iter().filter(|c| c.c == '\u{2500}').count() >= 20 {
                'r'
            } else if l.cells.first().is_some_and(|c| is_mark(c.c))
                && l.cells.get(1).is_none_or(|c| c.blank() || c.caret)
            {
                'M'
            } else if l.filled() {
                'F'
            } else {
                'T'
            }
        })
        .collect();
    rows.reverse();
    let inverse: usize = lines
        .iter()
        .map(|l| l.cells.iter().filter(|c| c.caret).count())
        .sum();
    format!("{} inv={inverse}", rows.into_iter().collect::<String>())
}

impl PromptText {
    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn text(&self) -> String {
        self.slice(0, self.len())
    }

    /// The text of chars `a..b`, a chip as it reads on the screen.
    pub fn slice(&self, a: usize, b: usize) -> String {
        let (a, b) = (a.min(self.len()), b.min(self.len()));
        let mut chip = self.chars[..a].iter().filter(|p| p.c == CHIP).count();
        let mut out = String::new();
        for p in &self.chars[a..b] {
            if p.c == CHIP
                && let Some(s) = self.chips.get(chip)
            {
                out.push_str(s);
                chip += 1;
            } else {
                out.push(p.c);
            }
        }
        out
    }

    /// Part of a tall prompt is scrolled out of the box: what is read is not all of it (rule 1621).
    pub fn scrolled(&self) -> bool {
        self.hidden != (0, 0)
    }

    /// Whether this is still the prompt a selection was made on. Blanks at a line's end are drawn as nothing once the
    /// caret has left them: the selection knows them, so they are put back here (rule 1620).
    pub fn still(&mut self, sel: &PromptSel) -> bool {
        if self.text() == sel.text {
            return true;
        }
        let mut t = self.clone();
        let mut known = sel.text.as_str();
        let (mut i, mut chip) = (0, 0);
        while !known.is_empty() || i < t.chars.len() {
            let here = t.chars.get(i).map(|p| p.c);
            let shown = match here {
                Some(CHIP) => t.chips.get(chip).cloned().unwrap_or_default(),
                Some(c) => c.to_string(),
                None => String::new(),
            };
            if !shown.is_empty() && known.starts_with(&shown) {
                known = &known[shown.len()..];
                chip += usize::from(here == Some(CHIP));
            } else if known.starts_with(' ') && matches!(here, None | Some('\n')) {
                let (row, col) = match i.checked_sub(1).map(|b| t.chars[b]) {
                    Some(p) if p.c != '\n' => p.end,
                    // A line of blanks only: the break before it says which row.
                    Some(p) => (p.row + 1, TEXT_COL),
                    None => (t.rows.0, TEXT_COL),
                };
                t.chars.insert(i, PChar::at(' ', row, col, 1));
                // The line's break moves along: it is drawn after the blanks.
                if let Some(b) = t.chars.get_mut(i + 1) {
                    *b = PChar::at(b.c, row, col + 1, 1);
                }
                if t.caret > i {
                    t.caret += 1;
                }
                known = &known[1..];
            } else {
                return false;
            }
            i += 1;
        }
        *self = t;
        true
    }

    /// Each chip becomes one character, as the agent's Backspace takes it (rule 1620), and its caret but for agy, whose
    /// arrows walk through the letters. False: the caret stands in one, and no key could be planned from there.
    fn join_chips(&mut self, cyan: impl Fn(&PChar) -> bool) -> bool {
        let mut i = 0;
        while i < self.chars.len() {
            let run = self.chars[i..].iter().take_while(|p| cyan(p)).count();
            let n = chip_len(self.agent.chips, &self.chars[i..]).or((run > 1).then_some(run));
            if let Some(n) = n {
                self.chips
                    .push(self.chars[i..i + n].iter().map(|p| p.c).collect());
                let end = self.chars[i + n - 1].end;
                if self.agent.chip_by_letter {
                    self.chars[i].steps = n;
                    if self.caret > i && self.caret < i + n {
                        return false;
                    }
                }
                self.chars[i].c = CHIP;
                self.chars[i].end = end;
                self.chars.drain(i + 1..i + n);
                if self.caret >= i + n {
                    self.caret -= n - 1;
                } else if self.caret > i {
                    self.caret = i;
                }
            }
            i += 1;
        }
        true
    }

    /// The keys that move the agent's caret from `from` to `to` (one arrow per character, a line break is one).
    fn walk(&self, from: usize, to: usize, app_cursor: bool) -> String {
        let n = self.len();
        let (a, b) = (from.min(to).min(n), from.max(to).min(n));
        let d: usize = self.chars[a..b].iter().map(|p| p.steps).sum();
        let d = i32::try_from(d).unwrap_or(0);
        arrow_keys(if to < from { -d } else { d }, app_cursor)
    }

    /// What the agent's word keys take the character for: None between words, else the kind of word it is in. Letters and
    /// digits are one kind, for Codex and agy `_` too; for Codex a run of other signs is a word as well.
    fn word_kind(&self, i: usize) -> Option<u8> {
        let c = self.chars[i].c;
        if c.is_alphanumeric() || (c == '_' && self.agent.underscore) {
            Some(0)
        } else if !self.agent.sign_words || c.is_whitespace() {
            None
        } else if c == CHIP {
            Some(1)
        } else {
            Some(2)
        }
    }

    /// The start of the word before `i` (the agent's Alt+B).
    pub fn word_left(&self, i: usize) -> usize {
        let mut j = i.min(self.len());
        while j > 0 && self.word_kind(j - 1).is_none() {
            j -= 1;
        }
        let kind = j.checked_sub(1).and_then(|b| self.word_kind(b));
        while j > 0 && kind.is_some() && self.word_kind(j - 1) == kind {
            j -= 1;
        }
        j
    }

    /// The end of the word after `i` (the agent's Alt+F).
    pub fn word_right(&self, i: usize) -> usize {
        let n = self.len();
        let mut j = i.min(n);
        while j < n && self.word_kind(j).is_none() {
            j += 1;
        }
        let kind = if j < n { self.word_kind(j) } else { None };
        while j < n && self.word_kind(j) == kind {
            j += 1;
        }
        j
    }

    /// The start of the line `i` is on.
    pub fn line_start(&self, i: usize) -> usize {
        let mut j = i.min(self.len());
        while j > 0 && self.chars[j - 1].c != '\n' {
            j -= 1;
        }
        j
    }

    /// The end of the line `i` is on.
    pub fn line_end(&self, i: usize) -> usize {
        let n = self.len();
        let mut j = i.min(n);
        while j < n && self.chars[j].c != '\n' {
            j += 1;
        }
        j
    }

    /// The cells chars `a..b` cover, as selection boundaries: (row, col) of the first, (row, col after) the last.
    pub fn cells_of(&self, a: usize, b: usize) -> Option<((usize, usize), (usize, usize))> {
        if a >= b || b > self.len() {
            return None;
        }
        let s = self.chars[a];
        let e = self.chars[b - 1];
        Some(((s.row, s.col), e.end))
    }

    /// The char range a selection between boundaries `s` and `e` (end exclusive) covers, when it lies in the box.
    pub fn range_of_cells(&self, s: (usize, usize), e: (usize, usize)) -> Option<(usize, usize)> {
        let (lo, hi) = self.rows;
        if s.0 < lo || e.0 > hi || s >= e {
            return None;
        }
        let at = |p: &PChar| (p.row, p.col);
        let a = self.chars.iter().position(|p| at(p) >= s)?;
        let b = self
            .chars
            .iter()
            .position(|p| at(p) >= e)
            .unwrap_or(self.len());
        (a < b).then_some((a, b))
    }
}

// ---- the plan -----------------------------------------------------------------------------------------------------

/// Flare's selection over the prompt: the fixed end, the moving end, where Claude's caret is now (Flare walked it
/// there; the screen may not show it yet), and the prompt's text it was made on (a different text drops it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptSel {
    pub anchor: usize,
    pub head: usize,
    pub caret: usize,
    pub text: String,
    /// Made by select all: it stands for the rows a tall prompt has scrolled out as well (rule 1621).
    pub whole: bool,
}

impl PromptSel {
    pub fn range(&self) -> Option<(usize, usize)> {
        let (a, b) = (self.anchor.min(self.head), self.anchor.max(self.head));
        (a < b).then_some((a, b))
    }
}

/// A key as the prompt sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Key(PromptKey),
    /// Typed text or a paste: replaces a selection.
    Type,
    /// Backspace or Delete alone: deletes a selection.
    Erase,
    /// Cmd+Backspace on a Mac: deletes a selection, else the line before the caret (^U).
    DeleteLineBack,
    /// Left or Right alone: a selection collapses to that end.
    Collapse(bool),
    /// A modifier going down: changes nothing.
    Ignore,
    /// Anything else: the selection is let go (the highlight stays a plain selection).
    Other,
}

/// What a key is to the prompt, on this system. `option_as_meta` is the Mac's "Use Option as Meta" setting: with
/// it on, Option+letter goes out as ESC and the letter (a Meta key for Claude's editor), not as typed text.
pub fn classify(e: &KeyEvent, os: KeyOs, option_as_meta: bool) -> Input {
    if !e.pressed {
        return Input::Ignore;
    }
    if matches!(
        e.key.as_str(),
        "Shift" | "Control" | "Alt" | "AltGraph" | "Meta" | "Super" | "CapsLock" | "Fn"
    ) {
        return Input::Ignore;
    }
    if let Some(k) = prompt_key_of(e, os) {
        return Input::Key(k);
    }
    let paste = match os {
        KeyOs::Windows => e.ctrl && !e.alt && !e.meta && is_key(e, 'v'),
        KeyOs::Mac => e.meta && !e.ctrl && !e.alt && is_key(e, 'v'),
    };
    if paste {
        return Input::Type;
    }
    let none = !e.ctrl && !e.alt && !e.shift && !e.meta;
    match e.key.as_str() {
        "Backspace" | "Delete" if none => return Input::Erase,
        "ArrowLeft" if none => return Input::Collapse(false),
        "ArrowRight" if none => return Input::Collapse(true),
        "Backspace" if os.is_mac() && e.meta && !e.ctrl && !e.alt && !e.shift => {
            return Input::DeleteLineBack;
        }
        _ => {}
    }
    // Option as Meta: Option+B, F, D and the like are Claude's word keys, not text over the selection.
    if os.is_mac() && option_as_meta && e.alt && !e.ctrl {
        return Input::Other;
    }
    // Typed text: no Ctrl (AltGr is Ctrl+Alt on Windows) and no Cmd, and no control character.
    let typed = e
        .text
        .as_deref()
        .is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control));
    if typed && !e.meta && (!e.ctrl || e.alt) {
        return Input::Type;
    }
    Input::Other
}

/// What the highlight does after the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    /// Leave Flare's selection as it is.
    Keep,
    /// Clear it.
    Clear,
    /// Show chars `a..b` of the prompt.
    Set(usize, usize),
}

/// What to do with a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Bytes for the pty, first.
    pub send: String,
    /// The prompt selection after the key.
    pub sel: Option<PromptSel>,
    pub highlight: Highlight,
    /// Text for the clipboard (a cut).
    pub copy: Option<String>,
    /// The key then goes on its usual way (typed text, a paste, a key that is not the prompt's).
    pub pass: bool,
}

impl Plan {
    fn pass(highlight: Highlight) -> Self {
        Self {
            send: String::new(),
            sel: None,
            highlight,
            copy: None,
            pass: true,
        }
    }

    fn done(send: String, highlight: Highlight) -> Self {
        Self {
            send,
            sel: None,
            highlight,
            copy: None,
            pass: false,
        }
    }
}

/// The keys that delete chars `a..b` with the caret at `caret`: walk to `b`, one Backspace per char.
fn delete_keys(t: &PromptText, caret: usize, a: usize, b: usize, app_cursor: bool) -> String {
    let mut s = t.walk(caret, b, app_cursor);
    s.push_str(&"\x7f".repeat(b.saturating_sub(a)));
    s
}

/// The keys that empty a tall prompt, whatever row the caret is on and however many rows are out of sight (rule 1621),
/// once per row. More on an empty prompt do nothing.
fn wipe_keys(t: &PromptText) -> String {
    let (back, on) = t.agent.keys.wipe;
    let n = t.rows.1 + 1 - t.rows.0 + t.hidden.0 + t.hidden.1;
    if t.agent.keys.sweep {
        // To the very end first, the lines after the caret joined to its own, then all of it backward.
        on.repeat(n) + t.agent.keys.end + &back.repeat(n)
    } else {
        back.repeat(n) + &on.repeat(n)
    }
}

/// The plan for a key, given the prompt on the screen, Flare's prompt selection (already checked against this
/// text by the caller, or made from a mouse selection in the box), the cursor-key mode and the system the agent runs
/// on (its word delete is that system's: a remote tab's host, rule 1391, not the keyboard's).
pub fn plan(
    input: Input,
    t: &PromptText,
    sel: Option<&PromptSel>,
    app_cursor: bool,
    os: KeyOs,
) -> Plan {
    use PromptKey as P;
    let k = &t.agent.keys;
    let n = t.len();
    if n == 0 && sel.is_none() && t.agent.empty_is_its && is_select(input) {
        return Plan::pass(Highlight::Keep);
    }
    let caret = sel.map_or(t.caret, |s| s.caret).min(n);
    let range = sel.and_then(PromptSel::range);
    let text = t.text();
    let mk = |anchor: usize, head: usize, caret: usize| PromptSel {
        anchor,
        head,
        caret,
        text: text.clone(),
        whole: false,
    };
    // All of a tall prompt is selected: more than the rows on the screen.
    let wipe = t.scrolled() && sel.is_some_and(|s| s.whole);
    let shown = |s: &PromptSel| match s.range() {
        Some((a, b)) => Highlight::Set(a, b),
        None => Highlight::Clear,
    };
    // A move of the selection's head: Claude's caret walks with it.
    let extend = |to: &dyn Fn(usize) -> usize| {
        let (anchor, head) = sel.map_or((caret, caret), |s| (s.anchor, s.head));
        let new_head = to(head).min(n);
        let s = mk(anchor, new_head, new_head);
        Plan {
            send: t.walk(caret, new_head, app_cursor),
            highlight: shown(&s),
            sel: Some(s),
            copy: None,
            pass: false,
        }
    };
    let delete_range = |a: usize, b: usize| {
        let keys = if wipe {
            wipe_keys(t)
        } else if (a, b) == (0, n) && t.rows.0 == t.rows.1 && n > 0 {
            // All of a prompt of one row: End and ^U, one edit for Claude, so its undo brings all of it back. Claude
            // splits a run of Backspaces in two and its undo then leaves the last letter out (6 of 6, rule 1620).
            format!("{}\x15", k.end)
        } else if (a, b) == (0, n) && k.sweep {
            // Enough for what a wrap hides; one edit for the agent's undo. Not in shell mode, where one Backspace too
            // many ends it.
            let more = if t.shell {
                0
            } else {
                2 * (t.rows.1 - t.rows.0)
            };
            t.walk(caret, n, app_cursor) + k.end + &"\x7f".repeat(n + more)
        } else {
            delete_keys(t, caret, a, b, app_cursor)
        };
        Plan::done(keys, Highlight::Clear)
    };
    match input {
        Input::Ignore => Plan {
            sel: sel.cloned(),
            ..Plan::pass(Highlight::Keep)
        },
        Input::Other => Plan::pass(Highlight::Keep),
        Input::Key(P::SelectAll) => {
            if n == 0 {
                return Plan::done(String::new(), Highlight::Clear);
            }
            let s = PromptSel {
                whole: true,
                ..mk(0, n, caret)
            };
            Plan {
                send: String::new(),
                highlight: shown(&s),
                sel: Some(s),
                copy: None,
                pass: false,
            }
        }
        Input::Key(P::SelectLeft) => extend(&|h| h.saturating_sub(1)),
        Input::Key(P::SelectRight) => extend(&|h| h + 1),
        Input::Key(P::SelectWordLeft) => extend(&|h| t.word_left(h)),
        Input::Key(P::SelectWordRight) => extend(&|h| t.word_right(h)),
        Input::Key(P::SelectHome) => extend(&|h| t.line_start(h)),
        Input::Key(P::SelectEnd) => extend(&|h| t.line_end(h)),
        Input::Key(P::WordLeft) => match range {
            Some((a, _)) => Plan::done(t.walk(caret, a, app_cursor), Highlight::Clear),
            None => Plan::done(k.word_left.into(), Highlight::Keep),
        },
        Input::Key(P::WordRight) => match range {
            Some((_, b)) => Plan::done(t.walk(caret, b, app_cursor), Highlight::Clear),
            None => Plan::done(k.word_right.into(), Highlight::Keep),
        },
        Input::Key(P::Home) => Plan::done(k.home.into(), clear_if(range)),
        Input::Key(P::End) => Plan::done(k.end.into(), clear_if(range)),
        Input::Key(P::DeleteWordBack) => match range {
            Some((a, b)) => delete_range(a, b),
            None => Plan::done(
                if os.is_mac() { k.rubout.1 } else { k.rubout.0 }.into(),
                Highlight::Keep,
            ),
        },
        Input::Key(P::DeleteWordForward) => match range {
            Some((a, b)) => delete_range(a, b),
            None => Plan::done(k.delete_word.into(), Highlight::Keep),
        },
        Input::Key(P::Undo) => match if os.is_mac() {
            k.undo.1
        } else {
            Some(k.undo.0)
        } {
            Some(undo) => Plan::done(undo.into(), clear_if(range)),
            None => Plan::pass(Highlight::Keep),
        },
        // The clipboard cannot have the rows out of sight, so a cut of them all would lose them: nothing is cut.
        Input::Key(P::Cut) if wipe => Plan {
            sel: sel.cloned(),
            ..Plan::done(String::new(), Highlight::Keep)
        },
        Input::Key(P::Cut) => match range {
            Some((a, b)) => Plan {
                copy: Some(t.slice(a, b)),
                ..delete_range(a, b)
            },
            // Ctrl+X starts Claude's own two-key chords (Ctrl+X Ctrl+K, Ctrl+X Ctrl+E).
            None => Plan::pass(Highlight::Keep),
        },
        Input::Key(P::ClearPrompt) => {
            if t.scrolled() {
                Plan::done(wipe_keys(t), Highlight::Clear)
            } else if n == 0 {
                Plan::done(String::new(), clear_if(range))
            } else {
                delete_range(0, n)
            }
        }
        // The message keys are the caller's (they scroll the view, the prompt plays no part).
        Input::Key(P::PrevMessage | P::NextMessage) => Plan::pass(Highlight::Keep),
        Input::Type => match range {
            Some((a, b)) => Plan {
                pass: true,
                ..delete_range(a, b)
            },
            None => Plan::pass(Highlight::Keep),
        },
        Input::Erase => match range {
            Some((a, b)) => delete_range(a, b),
            None => Plan::pass(Highlight::Keep),
        },
        // ^U is Claude's (and readline's) delete to the line's start, what the Mac's Cmd+Backspace sends.
        Input::DeleteLineBack => match range {
            Some((a, b)) => delete_range(a, b),
            None => Plan::done("\x15".into(), Highlight::Keep),
        },
        Input::Collapse(right) => match range {
            Some((a, b)) => Plan::done(
                t.walk(caret, if right { b } else { a }, app_cursor),
                Highlight::Clear,
            ),
            None => Plan::pass(Highlight::Keep),
        },
    }
}

/// The keys that make or grow a selection.
fn is_select(input: Input) -> bool {
    use PromptKey as P;
    matches!(
        input,
        Input::Key(
            P::SelectAll
                | P::SelectLeft
                | P::SelectRight
                | P::SelectWordLeft
                | P::SelectWordRight
                | P::SelectHome
                | P::SelectEnd
        )
    )
}

fn clear_if(range: Option<(usize, usize)>) -> Highlight {
    if range.is_some() {
        Highlight::Clear
    } else {
        Highlight::Keep
    }
}

// ---- your messages ------------------------------------------------------------------------------------------------

/// The scroll that brings your previous (`up`) or next message to the top of the view, in lines (positive is older),
/// given the rows your messages start on (`❯` in the first column, Claude's mark for what you sent), the view's top
/// row and the top row the view has at the bottom. Up with no older message, or a message already at the very top,
/// does nothing (None); down past the last one goes to the bottom.
pub fn message_scroll(marks: &[usize], top: usize, bottom_top: usize, up: bool) -> Option<i32> {
    let target = if up {
        *marks.iter().rev().find(|&&r| r < top)?
    } else {
        marks
            .iter()
            .copied()
            .find(|&r| r > top)
            .unwrap_or(bottom_top)
            .min(bottom_top)
    };
    let d = i64::try_from(top).unwrap_or(0) - i64::try_from(target).unwrap_or(0);
    (d != 0).then(|| i32::try_from(d).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader on rows alone, the terminal's cursor hidden: Claude's caret drawn in reverse video.
    fn read_box(lines: &[BoxLine], cols: usize) -> Option<PromptText> {
        read_at(lines, cols, None).ok()
    }

    fn read_at(
        lines: &[BoxLine],
        cols: usize,
        cursor: Option<(usize, usize)>,
    ) -> Result<PromptText, Unread> {
        super::read_box(&BoxScreen {
            lines: lines.to_vec(),
            cols,
            cursor,
        })
    }

    const L: &str = "\x1b[D";
    const R: &str = "\x1b[C";
    const BS: &str = "\x7f";
    const W: KeyOs = KeyOs::Windows;

    fn rule(row: usize) -> BoxLine {
        BoxLine::text(row, &"\u{2500}".repeat(40))
    }

    /// A Claude prompt box, 40 columns: rows of text after the mark (first) or the indent, with the caret drawn
    /// in reverse video on the cell `caret` = (row index, column).
    fn screen(rows: &[&str], caret: (usize, usize)) -> Vec<BoxLine> {
        let mut out = vec![BoxLine::text(0, "done"), rule(1)];
        for (i, r) in rows.iter().enumerate() {
            let s = if i == 0 {
                format!("\u{276f} {r}")
            } else {
                format!("  {r}")
            };
            let mut l = BoxLine::text(2 + i, &s);
            while l.cells.len() <= caret.1 {
                l.cells.push(BoxCell::plain(' '));
            }
            if i == caret.0 {
                l.cells[caret.1].caret = true;
            }
            out.push(l);
        }
        out.push(rule(2 + rows.len()));
        out.push(BoxLine::text(3 + rows.len(), "  auto mode on"));
        out
    }

    fn read(rows: &[&str], caret: (usize, usize)) -> PromptText {
        read_box(&screen(rows, caret), 40).expect("a box")
    }

    fn ev(key: &str) -> KeyEvent {
        let code = if key.chars().count() == 1 {
            format!("Key{}", key.to_uppercase())
        } else {
            key.to_string()
        };
        KeyEvent::new(key, &code)
    }

    #[test]
    fn the_box_reads_the_text_and_the_caret_at_its_end() {
        let t = read(&["fix the thing"], (0, 15));
        assert_eq!(t.text(), "fix the thing");
        assert_eq!(t.caret, 13);
        assert_eq!(t.rows, (2, 2));
    }

    #[test]
    fn a_caret_on_a_character_is_before_it() {
        let t = read(&["fix the thing"], (0, 6));
        assert_eq!(t.text(), "fix the thing");
        assert_eq!(t.caret, 4);
        // On the last character too.
        let t = read(&["abc"], (0, 4));
        assert_eq!((t.text().as_str(), t.caret), ("abc", 2));
    }

    #[test]
    fn a_placeholder_is_no_text() {
        let mut s = screen(&["Try \"fix lint\""], (0, 2));
        for c in s[2].cells.iter_mut().skip(3) {
            c.ghost = true;
        }
        let t = read_box(&s, 40).expect("a box");
        assert_eq!(t.text(), "");
        assert_eq!(t.caret, 0);
    }

    #[test]
    fn rows_are_a_typed_break_or_a_wrap() {
        // "hello" then "world" fits on one row: the break was typed.
        let t = read(&["hello", "world"], (1, 7));
        assert_eq!(t.text(), "hello\nworld");
        assert_eq!(t.caret, 11);
        // A full row whose next word would not fit: Claude wrapped it.
        let long = "aaaa bbbb cccc dddd eeee ffff gggg";
        let t = read(&[long, "hhhhhh"], (1, 8));
        assert_eq!(t.text(), format!("{long} hhhhhh"));
    }

    #[test]
    fn a_caret_at_the_end_of_a_middle_line_is_before_the_break() {
        let t = read(&["abc", "def"], (0, 5));
        assert_eq!(t.text(), "abc\ndef");
        assert_eq!(t.caret, 3);
    }

    #[test]
    fn no_box_no_prompt() {
        let lines = vec![BoxLine::text(0, "PS C:\\> dir")];
        assert_eq!(read_box(&lines, 40), None);
        // A question box: no mark row between rules.
        let mut s = screen(&["x"], (0, 3));
        s[2] = BoxLine::text(2, "  1. Yes");
        assert_eq!(read_box(&s, 40), None);
        // No caret drawn.
        let mut s = screen(&["x"], (0, 3));
        s[2].cells[3].caret = false;
        assert_eq!(read_box(&s, 40), None);
    }

    /// A named session's top rule (Claude Code 2.1.346, rule 1570): the name near the right end, or cut short with
    /// no dash before it when it is long.
    #[test]
    fn a_rule_with_the_sessions_name_is_the_boxs_top() {
        let named = format!("{} fix login \u{2500}", "\u{2500}".repeat(28));
        let cut = " a very long name that goes on and on\u{2026} \u{2500}".to_string();
        for top in [named, cut] {
            assert_eq!(top.chars().count(), 40);
            let mut s = screen(&["fix it"], (0, 8));
            s[1] = BoxLine::text(1, &top);
            let t = read_box(&s, 40).expect("a box under a named rule");
            assert_eq!((t.text().as_str(), t.caret), ("fix it", 6));
        }
    }

    /// Claude's native cursor (rule 1618): no cell is in reverse video, the terminal's cursor is the caret. A hidden
    /// cursor is none, nor is one outside the box's text.
    #[test]
    fn the_terminals_cursor_is_the_caret_when_none_is_drawn() {
        let mut s = screen(&["fix it", "now"], (0, 4));
        s[2].cells[4].caret = false;
        let t = read_at(&s, 40, Some((2, 4))).expect("a box");
        assert_eq!((t.text().as_str(), t.caret), ("fix it\nnow", 2));
        let t = read_at(&s, 40, Some((3, 2))).expect("a box");
        assert_eq!(t.caret, 7);
        assert_eq!(read_at(&s, 40, None), Err(Unread::CursorHidden));
        for outside in [(0, 4), (4, 4), (5, 4), (2, 0), (2, 1), (2, 40)] {
            let got = read_at(&s, 40, Some(outside));
            assert_eq!(got, Err(Unread::CursorOutside), "{outside:?}");
        }
        // Drawn in reverse video it is the caret, wherever the cursor is.
        s[2].cells[7].caret = true;
        assert_eq!(read_at(&s, 40, Some((2, 4))).map(|t| t.caret), Ok(5));
        // Two reverse cells are a selection Claude draws: the cursor is the caret.
        s[2].cells[6].caret = true;
        assert_eq!(read_at(&s, 40, Some((2, 4))).map(|t| t.caret), Ok(2));
    }

    /// Ghost text under the terminal's cursor (rule 1618): the cursor sits on a placeholder's or a suggestion's first
    /// letter, which shows its own ink.
    #[test]
    fn ghost_text_under_the_cursor_is_no_text() {
        for (typed, ghost) in [("", "Press up"), ("/comp", "act"), ("/rename ", "n")] {
            let at = 2 + typed.len();
            let mut s = screen(&[&format!("{typed}{ghost}")], (0, at));
            s[2].cells[at].caret = false;
            for c in &mut s[2].cells[at..] {
                c.ghost = true;
            }
            let t = read_at(&s, 40, Some((2, at))).expect("a box");
            assert_eq!((t.text().as_str(), t.caret), (typed, typed.len()));
        }
    }

    /// A question stands between two plain rules like the prompt (recorded in `tools/e2e/fixtures/question_screens.json`),
    /// and its "Type something" shows the cursor: it is no prompt (rule 1619).
    #[test]
    fn a_question_between_two_rules_is_no_prompt() {
        for head in [
            "\u{2190}  \u{2610} Colour  \u{2610} Size  \u{2714} Submit  \u{2192}",
            " \u{2610} Colour",
            "\u{2610} Colour",
            "Pick a colour?",
        ] {
            let mut s = vec![rule(0)];
            let rest = [
                "",
                "Pick a colour?",
                "",
                "  1. Red",
                "\u{276f} 2. Type something.",
            ];
            s.push(BoxLine::text(1, head));
            s.extend(
                rest.iter()
                    .enumerate()
                    .map(|(i, r)| BoxLine::text(2 + i, r)),
            );
            s.push(rule(7));
            s.push(BoxLine::text(8, "  3. Chat about this"));
            assert_eq!(read_at(&s, 40, Some((6, 5))), Err(Unread::NoMark), "{head}");
        }
        // One rule alone, and none.
        let s = [rule(0), BoxLine::text(1, "\u{276f} 1. Yes")];
        assert_eq!(read_at(&s, 40, Some((1, 5))), Err(Unread::OneRule));
        assert_eq!(read_at(&s[1..], 40, Some((0, 5))), Err(Unread::NoRule));
    }

    /// A tall prompt (rule 1621): the rules count the rows out of sight, the first row may have no mark. Select all
    /// stands for all of it: Backspace empties it whole, a cut takes nothing, a selection by letters is as ever.
    #[test]
    fn a_tall_prompts_rules_count_the_rows_out_of_sight() {
        let dashes = |n: usize| "\u{2500}".repeat(n);
        let mut s = screen(&["abc", "def"], (1, 5));
        s[1] = BoxLine::text(
            1,
            &format!(
                "{} \u{2191} 16 more {} name \u{2500}",
                dashes(3),
                dashes(18)
            ),
        );
        s[2] = BoxLine::text(2, "  abc");
        s[4] = BoxLine::text(4, &format!("{} \u{2193} 2 more {}", dashes(3), dashes(27)));
        let t = read_box(&s, 40).expect("a tall box");
        assert_eq!(
            (t.text().as_str(), t.caret, t.hidden),
            ("abc\ndef", 7, (16, 2))
        );
        assert_eq!(box_shape(&s), "TUTTDT inv=1");
        let all = plan(Input::Key(PromptKey::SelectAll), &t, None, false, W).sel;
        let p = plan(Input::Erase, &t, all.as_ref(), false, W);
        assert_eq!(p.send, "\x15\x7f".repeat(20) + &"\x0b\x1b[3~".repeat(20));
        let p = plan(Input::Key(PromptKey::Cut), &t, all.as_ref(), false, W);
        assert_eq!((p.send.as_str(), p.copy, p.pass), ("", None, false));
        assert_eq!(p.sel, all);
        let one = plan(Input::Key(PromptKey::SelectLeft), &t, None, false, W).sel;
        assert_eq!(
            plan(Input::Erase, &t, one.as_ref(), false, W).send,
            format!("{R}{BS}")
        );
        // A row with no mark is a prompt's only when rows above are counted.
        s[1] = rule(1);
        assert_eq!(read_at(&s, 40, None), Err(Unread::NoMark));
    }

    /// Rule 1620: a chip is one character for Claude's caret and its Backspace, and one here.
    #[test]
    fn a_chip_is_one_character() {
        let row = "a [Pasted text #1 +11 lines] b";
        let t = read(&[row], (0, 32));
        assert_eq!((t.len(), t.caret), (5, 5));
        assert_eq!(t.text(), row);
        assert_eq!(t.slice(2, 3), "[Pasted text #1 +11 lines]");
        assert_eq!(t.cells_of(2, 3), Some(((2, 4), (2, 30))));
        for (s, n) in [
            ("[Image #2]", 1),
            ("[Pasted text #3 +1 line]", 1),
            ("[Image 2]", 9),
            ("[x] #1", 6),
        ] {
            assert_eq!(read(&[s], (0, 2 + s.len())).len(), n, "{s}");
        }
    }

    /// Blanks at a line's end are drawn as nothing once the caret has left them: the selection made from there still
    /// stands, and deletes them too (rule 1620).
    #[test]
    fn a_selection_survives_the_blanks_its_caret_left() {
        let t = read(&["fix the ", "x"], (0, 10));
        assert_eq!(t.text(), "fix the \nx");
        let s = plan(Input::Key(PromptKey::SelectHome), &t, None, false, W)
            .sel
            .expect("a selection");
        assert_eq!((s.range(), s.caret), (Some((0, 8)), 0));
        let mut now = read(&["fix the", "x"], (0, 2));
        assert_eq!(now.text(), "fix the\nx");
        assert!(now.still(&s));
        assert_eq!((now.text().as_str(), now.caret), ("fix the \nx", 0));
        let p = plan(Input::Erase, &now, Some(&s), false, W);
        assert_eq!(p.send, R.repeat(8) + &BS.repeat(8));
        for other in ["fix thee", "fix"] {
            assert!(!read(&[other, "x"], (0, 2)).still(&s), "{other}");
        }
    }

    /// The wrap is at `cols - 4` (recorded): a wrap at a space has that space, a word cut in two has nothing, and a
    /// row filled to its last cell has only the caret on the row after it.
    #[test]
    fn a_wrap_keeps_its_space_and_a_cut_word_has_none() {
        let full = "x".repeat(36);
        let t = read(&[&full, "xxx"], (1, 5));
        assert_eq!((t.len(), t.caret), (39, 39));
        let words = format!("{} {}", "a".repeat(17), "b".repeat(18));
        let t = read(&[&words, "cc"], (1, 4));
        assert_eq!(t.text(), format!("{words} cc"));
        let t = read(&[&words, ""], (1, 2));
        assert_eq!((t.text(), t.caret), (words, 36));
    }

    /// Only the top rule may carry a name, and only a row shaped like one counts: a typed row that ends in a dash
    /// is text, a box under no rule is no box.
    #[test]
    fn a_dash_in_the_text_is_no_rule() {
        let ends_in_dash = format!("  {}a \u{2500}", "b".repeat(35));
        assert_eq!(ends_in_dash.chars().count(), 40);
        // A row above the box that ends in a dash, with no dash before its text, is no top rule.
        let mut s = screen(&["fix it"], (0, 8));
        s[1] = BoxLine::text(1, &ends_in_dash);
        assert_eq!(read_box(&s, 40), None);
        // The mark row's own text ending in a dash at the edge stays text.
        let row = format!("\u{276f} {}x \u{2500}", "y".repeat(34));
        let mut s = screen(&["x"], (0, 3));
        s[2] = BoxLine::text(2, &row);
        s[2].cells.push(BoxCell {
            caret: true,
            ..BoxCell::plain(' ')
        });
        let t = read_box(&s, 41).expect("a box");
        assert!(t.text().ends_with("x \u{2500}"), "{:?}", t.text());
        // A named rule at the bottom is no bottom rule.
        let named = format!("{} fix login \u{2500}", "\u{2500}".repeat(28));
        let mut s = screen(&["fix it"], (0, 8));
        s[3] = BoxLine::text(3, &named);
        assert_eq!(read_box(&s, 40), None);
        // Dashes then a word that does not reach the edge: no rule.
        let mut s = screen(&["fix it"], (0, 8));
        s[1] = BoxLine::text(1, &format!("{} note", "\u{2500}".repeat(20)));
        assert_eq!(read_box(&s, 40), None);
    }

    #[test]
    fn the_shape_names_rows_never_their_text() {
        let named = format!("{} fix login \u{2500}", "\u{2500}".repeat(28));
        let mut s = screen(&["secret words"], (0, 14));
        assert_eq!(box_shape(&s), "TRMRT inv=1");
        s[1] = BoxLine::text(1, &named);
        let shape = box_shape(&s);
        assert_eq!(shape, "TLMRT inv=1");
        assert!(!shape.contains("secret") && !shape.contains("login"));
        s[1] = BoxLine::text(1, &format!("{} note", "\u{2500}".repeat(20)));
        assert_eq!(box_shape(&s), "TrMRT inv=1");
    }

    #[test]
    fn words_lines_and_cells() {
        let t = read(&["src/utils/foo.ts go"], (0, 21));
        assert_eq!(t.word_left(16), 14);
        assert_eq!(t.word_left(14), 10);
        assert_eq!(t.word_right(0), 3);
        assert_eq!(t.word_right(3), 9);
        let t = read(&["ab", "cd"], (1, 4));
        assert_eq!(t.line_start(4), 3);
        assert_eq!(t.line_end(0), 2);
        assert_eq!(t.cells_of(0, 2), Some(((2, 2), (2, 4))));
        assert_eq!(t.cells_of(1, 5), Some(((2, 3), (3, 4))));
        assert_eq!(t.range_of_cells((2, 3), (3, 3)), Some((1, 4)));
        assert_eq!(t.range_of_cells((0, 0), (3, 3)), None);
    }

    #[test]
    fn the_keys_on_windows() {
        let w = KeyOs::Windows;
        let cases = [
            (ev("a").ctrl(), PromptKey::SelectAll),
            (ev("ArrowLeft").shift(), PromptKey::SelectLeft),
            (ev("ArrowRight").shift(), PromptKey::SelectRight),
            (ev("ArrowLeft").ctrl().shift(), PromptKey::SelectWordLeft),
            (ev("ArrowRight").ctrl().shift(), PromptKey::SelectWordRight),
            (ev("Home").shift(), PromptKey::SelectHome),
            (ev("End").shift(), PromptKey::SelectEnd),
            (ev("ArrowLeft").ctrl(), PromptKey::WordLeft),
            (ev("ArrowRight").ctrl(), PromptKey::WordRight),
            (ev("Home"), PromptKey::Home),
            (ev("End"), PromptKey::End),
            (ev("Backspace").ctrl(), PromptKey::DeleteWordBack),
            (ev("Delete").ctrl(), PromptKey::DeleteWordForward),
            (ev("z").ctrl(), PromptKey::Undo),
            (ev("x").ctrl(), PromptKey::Cut),
            (ev("Backspace").ctrl().shift(), PromptKey::ClearPrompt),
            (ev("ArrowUp").ctrl().shift(), PromptKey::PrevMessage),
            (ev("ArrowDown").ctrl().shift(), PromptKey::NextMessage),
        ];
        for (e, k) in cases {
            assert_eq!(prompt_key_of(&e, w), Some(k), "{e:?}");
        }
        assert_eq!(prompt_key_of(&ev("a").meta(), w), None);
        assert_eq!(prompt_key_of(&ev("a").ctrl().alt(), w), None);
        assert_eq!(prompt_key_of(&ev("a").ctrl().released(), w), None);
        // Dvorak's Ctrl+A is the key labelled A wherever it sits.
        assert_eq!(
            prompt_key_of(&KeyEvent::new("a", "KeyQ").ctrl(), w),
            Some(PromptKey::SelectAll)
        );
    }

    #[test]
    fn the_keys_on_the_mac() {
        let m = KeyOs::Mac;
        let cases = [
            (ev("a").meta(), PromptKey::SelectAll),
            (ev("ArrowLeft").shift(), PromptKey::SelectLeft),
            (ev("ArrowRight").shift(), PromptKey::SelectRight),
            (ev("ArrowLeft").alt().shift(), PromptKey::SelectWordLeft),
            (ev("ArrowRight").alt().shift(), PromptKey::SelectWordRight),
            (ev("ArrowRight").meta().shift(), PromptKey::SelectEnd),
            (ev("ArrowLeft").meta().shift(), PromptKey::SelectHome),
            (ev("Home").shift(), PromptKey::SelectHome),
            (ev("End").shift(), PromptKey::SelectEnd),
            (ev("ArrowLeft").alt(), PromptKey::WordLeft),
            (ev("ArrowRight").alt(), PromptKey::WordRight),
            (ev("ArrowLeft").meta(), PromptKey::Home),
            (ev("ArrowRight").meta(), PromptKey::End),
            (ev("Home"), PromptKey::Home),
            (ev("End"), PromptKey::End),
            (ev("Backspace").alt(), PromptKey::DeleteWordBack),
            (ev("Delete").alt(), PromptKey::DeleteWordForward),
            (ev("z").meta(), PromptKey::Undo),
            (ev("x").meta(), PromptKey::Cut),
            (ev("Backspace").meta().shift(), PromptKey::ClearPrompt),
            (ev("ArrowUp").meta().shift(), PromptKey::PrevMessage),
            (ev("ArrowDown").meta().shift(), PromptKey::NextMessage),
        ];
        for (e, k) in &cases {
            assert_eq!(prompt_key_of(e, m), Some(*k), "{e:?}");
        }
        // Every kind of prompt key has a Mac key above.
        let seen: std::collections::HashSet<_> = cases.iter().map(|(_, k)| *k).collect();
        assert_eq!(seen.len(), PROMPT_KEYS.len());
        // Ctrl+A on a Mac is the line start, Claude's own key; Ctrl+Z its suspend, Ctrl+X its chords.
        assert_eq!(prompt_key_of(&ev("a").ctrl(), m), None);
        assert_eq!(prompt_key_of(&ev("z").ctrl(), m), None);
        assert_eq!(prompt_key_of(&ev("x").ctrl(), m), None);
        // The Windows keys are not the Mac's.
        assert_eq!(prompt_key_of(&ev("ArrowLeft").ctrl().shift(), m), None);
        assert_eq!(prompt_key_of(&ev("Backspace").ctrl(), m), None);
    }

    #[test]
    fn every_label_names_a_key_on_both_systems() {
        for k in PROMPT_KEYS {
            assert!(!prompt_key_label(KeyOs::Windows, k).is_empty(), "{k:?}");
            assert!(!prompt_key_label(KeyOs::Mac, k).is_empty(), "{k:?}");
            assert!(!prompt_key_label(KeyOs::Windows, k).contains('\u{2014}'));
        }
    }

    #[test]
    fn classify_types_erases_and_ignores_modifiers() {
        let w = KeyOs::Windows;
        assert_eq!(classify(&ev("q").text("q"), w, false), Input::Type);
        assert_eq!(classify(&ev("Q").shift().text("Q"), w, false), Input::Type);
        // AltGr on Windows is Ctrl+Alt with text.
        assert_eq!(
            classify(
                &KeyEvent::new("@", "Digit2").ctrl().alt().text("@"),
                w,
                false
            ),
            Input::Type
        );
        assert_eq!(classify(&ev("v").ctrl(), w, false), Input::Type);
        assert_eq!(classify(&ev("Backspace"), w, false), Input::Erase);
        assert_eq!(classify(&ev("Delete"), w, false), Input::Erase);
        assert_eq!(classify(&ev("ArrowLeft"), w, false), Input::Collapse(false));
        assert_eq!(classify(&ev("Shift").shift(), w, false), Input::Ignore);
        assert_eq!(classify(&ev("Control").ctrl(), w, false), Input::Ignore);
        assert_eq!(classify(&ev("Enter").text("\r"), w, false), Input::Other);
        assert_eq!(classify(&ev("c").ctrl(), w, false), Input::Other);
        assert_eq!(classify(&ev("Escape"), w, false), Input::Other);
        assert_eq!(classify(&ev("v").meta(), KeyOs::Mac, false), Input::Type);
    }

    #[test]
    fn cmd_backspace_on_the_mac_deletes_the_selection_or_the_line_before_the_caret() {
        let m = KeyOs::Mac;
        let cmd_bs = ev("Backspace").meta();
        assert_eq!(classify(&cmd_bs, m, false), Input::DeleteLineBack);
        assert_eq!(classify(&cmd_bs, m, true), Input::DeleteLineBack);
        // Cmd+Shift+Backspace stays the clear-prompt key; on Windows the Win key is no prompt key.
        assert_eq!(
            classify(&ev("Backspace").meta().shift(), m, false),
            Input::Key(PromptKey::ClearPrompt)
        );
        assert_eq!(classify(&cmd_bs, W, false), Input::Other);
        // "fix the login bug" with "the" selected: only "the" goes, from Flare's walked caret.
        let t = read(&["fix the login bug"], (0, 19));
        let s = PromptSel {
            anchor: 4,
            head: 7,
            caret: 7,
            text: t.text(),
            whole: false,
        };
        let p = plan(Input::DeleteLineBack, &t, Some(&s), false, m);
        assert_eq!(p.send, BS.repeat(3));
        assert_eq!(p.highlight, Highlight::Clear);
        assert!(!p.pass);
        // Without a selection it is Claude's delete to the line's start.
        let p = plan(Input::DeleteLineBack, &t, None, false, m);
        assert_eq!(p.send, "\x15");
        assert!(!p.pass);
        assert_eq!(MAC_DELETE_LINE_LABEL, "\u{2318}\u{232b}");
    }

    #[test]
    fn option_letters_type_unless_option_is_meta() {
        let m = KeyOs::Mac;
        let opt_d = KeyEvent::new("\u{2202}", "KeyD").alt().text("\u{2202}");
        let opt_2 = KeyEvent::new("@", "Digit2").alt().text("@");
        // Off: Option types the layout's character (Norwegian Option+2 is @), so it replaces a selection.
        assert_eq!(classify(&opt_d, m, false), Input::Type);
        assert_eq!(classify(&opt_2, m, false), Input::Type);
        // On: Option+letter is ESC and the letter, Claude's word keys; the selection is let go, not erased.
        assert_eq!(classify(&opt_d, m, true), Input::Other);
        assert_eq!(classify(&opt_2, m, true), Input::Other);
        let t = read(&["fix the login bug"], (0, 19));
        let s = PromptSel {
            anchor: 4,
            head: 7,
            caret: 7,
            text: t.text(),
            whole: false,
        };
        let p = plan(classify(&opt_d, m, true), &t, Some(&s), false, m);
        assert_eq!(p.send, "");
        assert!(p.pass);
        // Option's prompt keys are still the prompt's with the setting on.
        assert_eq!(
            classify(&ev("ArrowLeft").alt(), m, true),
            Input::Key(PromptKey::WordLeft)
        );
        assert_eq!(
            classify(&ev("Backspace").alt(), m, true),
            Input::Key(PromptKey::DeleteWordBack)
        );
        // Windows ignores the setting: AltGr text still types.
        assert_eq!(
            classify(
                &KeyEvent::new("@", "Digit2").ctrl().alt().text("@"),
                W,
                true
            ),
            Input::Type
        );
    }

    #[test]
    fn select_all_shows_the_whole_prompt_and_sends_nothing() {
        let t = read(&["fix it"], (0, 5));
        let p = plan(Input::Key(PromptKey::SelectAll), &t, None, false, W);
        assert_eq!(p.send, "");
        assert_eq!(p.highlight, Highlight::Set(0, 6));
        assert!(!p.pass);
        let s = p.sel.expect("a selection");
        assert_eq!((s.anchor, s.head, s.caret), (0, 6, 3));
        // Typing over it deletes the line in one edit, then the key goes on.
        let p = plan(Input::Type, &t, Some(&s), false, W);
        assert_eq!(p.send, "\x05\x15");
        assert!(p.pass);
        assert_eq!(p.highlight, Highlight::Clear);
        assert_eq!(p.sel, None);
    }

    #[test]
    fn shift_arrows_walk_the_caret_and_grow_the_selection() {
        let t = read(&["hello world"], (0, 13));
        let p = plan(Input::Key(PromptKey::SelectLeft), &t, None, false, W);
        assert_eq!(p.send, L);
        assert_eq!(p.highlight, Highlight::Set(10, 11));
        let s = p.sel.expect("sel");
        // The screen has not caught up: the next press reads Flare's own caret.
        let p = plan(
            Input::Key(PromptKey::SelectWordLeft),
            &t,
            Some(&s),
            false,
            W,
        );
        assert_eq!(p.send, L.repeat(4));
        assert_eq!(p.highlight, Highlight::Set(6, 11));
        let s = p.sel.expect("sel");
        // Back over the anchor: the selection is empty, nothing is shown.
        let p = plan(Input::Key(PromptKey::SelectEnd), &t, Some(&s), false, W);
        assert_eq!(p.send, R.repeat(5));
        assert_eq!(p.highlight, Highlight::Clear);
        let s = p.sel.expect("sel");
        let p = plan(Input::Key(PromptKey::SelectHome), &t, Some(&s), true, W);
        assert_eq!(p.send, "\x1bOD".repeat(11));
        assert_eq!(p.highlight, Highlight::Set(0, 11));
    }

    #[test]
    fn a_selection_is_erased_cut_or_collapsed() {
        let t = read(&["hello world"], (0, 13));
        let s = PromptSel {
            anchor: 0,
            head: 5,
            caret: 5,
            text: t.text(),
            whole: false,
        };
        let p = plan(Input::Erase, &t, Some(&s), false, W);
        assert_eq!(p.send, BS.repeat(5));
        assert!(!p.pass);
        let p = plan(Input::Key(PromptKey::Cut), &t, Some(&s), false, W);
        assert_eq!(p.copy.as_deref(), Some("hello"));
        assert_eq!(p.send, BS.repeat(5));
        let p = plan(Input::Collapse(false), &t, Some(&s), false, W);
        assert_eq!(p.send, L.repeat(5));
        assert_eq!(p.highlight, Highlight::Clear);
        let p = plan(
            Input::Key(PromptKey::DeleteWordForward),
            &t,
            Some(&s),
            false,
            W,
        );
        assert_eq!(p.send, BS.repeat(5));
    }

    #[test]
    fn without_a_selection_the_keys_are_claudes_own() {
        let t = read(&["hello world"], (0, 13));
        let send = |k| plan(Input::Key(k), &t, None, false, W).send;
        assert_eq!(send(PromptKey::WordLeft), "\x1bb");
        assert_eq!(send(PromptKey::WordRight), "\x1bf");
        assert_eq!(send(PromptKey::Home), "\x01");
        assert_eq!(send(PromptKey::End), "\x05");
        assert_eq!(send(PromptKey::DeleteWordForward), "\x1bd");
        assert_eq!(send(PromptKey::Undo), "\x1f");
        assert_eq!(send(PromptKey::DeleteWordBack), "\x08");
        let mac = plan(
            Input::Key(PromptKey::DeleteWordBack),
            &t,
            None,
            false,
            KeyOs::Mac,
        );
        assert_eq!(mac.send, "\x1b\x7f");
        // Cut and the erase keys without a selection go on as they are.
        assert!(plan(Input::Key(PromptKey::Cut), &t, None, false, W).pass);
        assert!(plan(Input::Erase, &t, None, false, W).pass);
        assert!(plan(Input::Type, &t, None, false, W).pass);
        assert!(plan(Input::Collapse(true), &t, None, false, W).pass);
    }

    #[test]
    fn clear_prompt_deletes_every_line_from_anywhere() {
        let t = read(&["abc", "de"], (0, 3));
        assert_eq!(t.caret, 1);
        let p = plan(Input::Key(PromptKey::ClearPrompt), &t, None, false, W);
        assert_eq!(p.send, format!("{}{}", R.repeat(5), BS.repeat(6)));
        let empty = read(&[""], (0, 2));
        assert_eq!(
            plan(Input::Key(PromptKey::ClearPrompt), &empty, None, false, W).send,
            ""
        );
    }

    #[test]
    fn a_modifier_keeps_the_selection_and_another_key_lets_it_go() {
        let t = read(&["abc"], (0, 5));
        let s = PromptSel {
            anchor: 0,
            head: 2,
            caret: 2,
            text: t.text(),
            whole: false,
        };
        let p = plan(Input::Ignore, &t, Some(&s), false, W);
        assert_eq!(p.sel.as_ref(), Some(&s));
        assert!(p.pass);
        let p = plan(Input::Other, &t, Some(&s), false, W);
        assert_eq!(p.sel, None);
        assert_eq!(p.highlight, Highlight::Keep);
    }

    #[test]
    fn the_message_keys_scroll_to_your_messages() {
        let marks = [10, 40, 90];
        // At the bottom (top row 100): up goes to 90, then 40, then 10, then nothing.
        assert_eq!(message_scroll(&marks, 100, 100, true), Some(10));
        assert_eq!(message_scroll(&marks, 90, 100, true), Some(50));
        assert_eq!(message_scroll(&marks, 10, 100, true), None);
        // Down: the next one, then the bottom.
        assert_eq!(message_scroll(&marks, 10, 100, false), Some(-30));
        assert_eq!(message_scroll(&marks, 90, 100, false), Some(-10));
        assert_eq!(message_scroll(&marks, 100, 100, false), None);
    }

    /// Not measured on a Mac, and the bytes start with an Escape, which clears agy's prompt (rule 1235).
    #[test]
    fn agys_undo_is_its_own_on_a_mac() {
        let lines = [
            BoxLine::text(0, &"\u{2500}".repeat(40)),
            BoxLine::text(1, "> fix"),
            BoxLine::text(2, &"\u{2500}".repeat(40)),
        ];
        let mut lines = lines.to_vec();
        lines[1].cells.resize(40, BoxCell::plain(' '));
        let screen = BoxScreen {
            lines,
            cols: 40,
            cursor: Some((1, 5)),
        };
        let t = read_prompt(&AGY, &screen).expect("a box");
        let undo = |os| plan(Input::Key(PromptKey::Undo), &t, None, false, os);
        assert_eq!(undo(KeyOs::Windows).send, "\x1b[95;5u");
        let mac = undo(KeyOs::Mac);
        assert!(mac.pass && mac.send.is_empty());
    }
}
