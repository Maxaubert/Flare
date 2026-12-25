//! KeyEvent, TermKeyAction, term_key_action.
//! Port of Prism Terminal's termKeys.ts: the decision order for keys the host may take
//! before the pty sees them. Keys are stringly like PT (`key`, `code` W3C names), so the
//! physical `code` decides the chords (rule 11, O2).

/// One key press or release, as the window adapter reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub pressed: bool,
    pub key: String,
    pub code: String,
    pub text: Option<String>,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    /// The system's autorepeat of a key already held, not a new press. A chord that acts once does nothing on it; the
    /// bytes a key sends are the same either way.
    pub repeat: bool,
}

impl KeyEvent {
    /// A key press with no text and no modifiers.
    pub fn new(key: &str, code: &str) -> Self {
        Self {
            pressed: true,
            key: key.to_string(),
            code: code.to_string(),
            text: None,
            ctrl: false,
            shift: false,
            alt: false,
            meta: false,
            repeat: false,
        }
    }
    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }
    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }
    pub fn alt(mut self) -> Self {
        self.alt = true;
        self
    }
    pub fn meta(mut self) -> Self {
        self.meta = true;
        self
    }
    pub fn text(mut self, t: &str) -> Self {
        self.text = Some(t.to_string());
        self
    }
    /// The same key as the system repeats it while it is held.
    pub fn held(mut self) -> Self {
        self.repeat = true;
        self
    }
    pub fn released(mut self) -> Self {
        self.pressed = false;
        self
    }
}

/// What the host does with a key before (or instead of) the pty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKeyAction {
    Copy,
    Deleted,
    Host,
    Newline,
    /// The key is Flare's and does nothing (Windows Ctrl+Shift+C with nothing selected): the shell never hears it.
    Nothing,
    Paste,
    PastePlain,
    Pty,
    /// macOS Cmd+A: the whole buffer is selected (Windows has no such key: Ctrl+A is the shell's).
    SelectAll,
}

/// Whose key conventions apply: Windows (Ctrl is the app's key) or macOS (Cmd is the app's key, and
/// Ctrl+letter always reaches the terminal as a control character). The default is Windows, so
/// every caller and test that names no system keeps the Windows behaviour; the app passes `HOST`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyOs {
    #[default]
    Windows,
    Mac,
}

impl KeyOs {
    /// The system this build runs on.
    pub const HOST: KeyOs = if cfg!(target_os = "macos") {
        KeyOs::Mac
    } else {
        KeyOs::Windows
    };

    pub fn is_mac(self) -> bool {
        self == KeyOs::Mac
    }

    /// The app's primary modifier alone (Ctrl on Windows, Cmd on macOS), Shift allowed.
    pub fn primary(self, e: &KeyEvent) -> bool {
        match self {
            KeyOs::Windows => e.ctrl && !e.alt && !e.meta,
            KeyOs::Mac => e.meta && !e.ctrl && !e.alt,
        }
    }
}

/// True when the key is `letter`, by its ASCII key name, else by its physical code (regression rule 11, O2).
pub fn is_key(e: &KeyEvent, letter: char) -> bool {
    let mut chars = e.key.chars();
    // An ASCII key name is the layout the user types on, and it decides alone (Dvorak Ctrl+J
    // is not a copy). The physical code answers only for a key named outside ASCII (Russian,
    // Greek), where the letter cannot be read from the name.
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii()
    {
        return c.to_ascii_lowercase() == letter;
    }
    e.code == format!("Key{}", letter.to_ascii_uppercase())
}

/// What the decision needs to know about the terminal and the host.
pub struct KeyState<'a> {
    pub has_selection: bool,
    pub delete_selection: &'a mut dyn FnMut() -> bool,
    pub host_owns: &'a dyn Fn(&KeyEvent) -> bool,
    pub agent_here: bool,
    /// The program made a selection of its own (it has the mouse): Ctrl+Shift+C is its copy key then.
    pub program_selecting: bool,
}

/// What the UI calls the new-line key where an agent runs (`TermKeyAction::Newline`): Shift+Enter on both systems, the
/// Mac in its glyphs.
pub fn newline_label(os: KeyOs) -> &'static str {
    match os {
        KeyOs::Windows => "Shift+Enter",
        KeyOs::Mac => "\u{21e7}\u{21a9}",
    }
}

/// Shift+PageUp and Shift+PageDown on the main screen: a page of the history, true for up. None for every other key,
/// and on the alternate screen, which has no history: a full-screen program gets the keys there. A held key goes on.
pub fn history_page(e: &KeyEvent, alt_screen: bool) -> Option<bool> {
    if !e.pressed || alt_screen || !e.shift || e.ctrl || e.alt || e.meta {
        return None;
    }
    match e.key.as_str() {
        "PageUp" => Some(true),
        "PageDown" => Some(false),
        _ => None,
    }
}

/// What the UI calls the keys of `history_page`, up first.
pub fn history_labels(os: KeyOs) -> (&'static str, &'static str) {
    match os {
        KeyOs::Windows => ("Shift+PgUp", "Shift+PgDn"),
        KeyOs::Mac => ("\u{21e7}PgUp", "\u{21e7}PgDn"),
    }
}

/// Decision order (PT termKeyAction): !pressed -> Pty; Ctrl+C, Ctrl+Shift+C or Ctrl+Insert with a
/// selection and no other modifier -> Copy; Backspace or Delete with no modifier and a selection
/// the line takes -> Deleted (the closure runs only then); host_owns -> Host; Ctrl+Shift+C with no
/// selection -> Nothing (its byte is the interrupt), unless the program has a selection of its own;
/// Shift+Enter where an agent runs -> Newline; Ctrl+V (no Alt) -> Paste, or PastePlain with Shift;
/// else Pty.
pub fn term_key_action(e: &KeyEvent, s: &mut KeyState) -> TermKeyAction {
    term_key_action_on(KeyOs::Windows, e, s)
}

/// `term_key_action` for one system. macOS: Cmd+C copies a selection, Cmd+V pastes (Cmd+Shift+V
/// plain), Cmd+A selects all; Ctrl+C and Ctrl+V are the shell's control characters there.
pub fn term_key_action_on(os: KeyOs, e: &KeyEvent, s: &mut KeyState) -> TermKeyAction {
    if !e.pressed {
        return TermKeyAction::Pty;
    }
    if os.is_mac() {
        return mac_key_action(e, s);
    }
    if is_key(e, 'c') && e.ctrl && !e.shift && !e.alt && s.has_selection {
        return TermKeyAction::Copy;
    }
    let ctrl_shift_c = is_key(e, 'c') && e.ctrl && e.shift && !e.alt && !e.meta;
    let ctrl_insert = e.key == "Insert" && e.ctrl && !e.shift && !e.alt && !e.meta;
    if (ctrl_shift_c || ctrl_insert) && s.has_selection {
        return TermKeyAction::Copy;
    }
    let plain = !e.ctrl && !e.shift && !e.alt && !e.meta;
    if (e.key == "Backspace" || e.key == "Delete")
        && plain
        && s.has_selection
        && (s.delete_selection)()
    {
        return TermKeyAction::Deleted;
    }
    if (s.host_owns)(e) {
        return TermKeyAction::Host;
    }
    if ctrl_shift_c && !s.program_selecting {
        return TermKeyAction::Nothing;
    }
    if e.key == "Enter" && e.shift && s.agent_here {
        return TermKeyAction::Newline;
    }
    if is_key(e, 'v') && e.ctrl && !e.alt {
        return if e.shift {
            TermKeyAction::PastePlain
        } else {
            TermKeyAction::Paste
        };
    }
    TermKeyAction::Pty
}

/// The macOS order: the same as Windows with Cmd in Ctrl's place for copy and paste.
fn mac_key_action(e: &KeyEvent, s: &mut KeyState) -> TermKeyAction {
    let cmd_only = e.meta && !e.ctrl && !e.alt;
    if cmd_only && !e.shift && is_key(e, 'c') && s.has_selection {
        return TermKeyAction::Copy;
    }
    let plain = !e.ctrl && !e.shift && !e.alt && !e.meta;
    if (e.key == "Backspace" || e.key == "Delete")
        && plain
        && s.has_selection
        && (s.delete_selection)()
    {
        return TermKeyAction::Deleted;
    }
    if (s.host_owns)(e) {
        return TermKeyAction::Host;
    }
    if e.key == "Enter" && e.shift && s.agent_here {
        return TermKeyAction::Newline;
    }
    if cmd_only && is_key(e, 'v') {
        return if e.shift {
            TermKeyAction::PastePlain
        } else {
            TermKeyAction::Paste
        };
    }
    if cmd_only && !e.shift && is_key(e, 'a') {
        return TermKeyAction::SelectAll;
    }
    TermKeyAction::Pty
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> KeyEvent {
        let code = if k.chars().count() == 1 {
            format!("Key{}", k.to_uppercase())
        } else {
            k.to_string()
        };
        KeyEvent::new(k, &code)
    }

    /// Runs the decision with the given selection, delete answer, host answer and agent flag.
    fn run(e: &KeyEvent, sel: bool, del: bool, host: bool, agent: bool) -> TermKeyAction {
        let mut d = move || del;
        let h = move |_: &KeyEvent| host;
        let mut s = KeyState {
            has_selection: sel,
            delete_selection: &mut d,
            host_owns: &h,
            agent_here: agent,
            program_selecting: false,
        };
        term_key_action(e, &mut s)
    }

    #[test]
    fn ctrl_c_copies_a_selection_and_interrupts_without_one() {
        assert_eq!(
            run(&key("c").ctrl(), true, false, false, false),
            TermKeyAction::Copy
        );
        assert_eq!(
            run(&key("c").ctrl(), false, false, false, false),
            TermKeyAction::Pty
        );
    }

    #[test]
    fn ctrl_c_reads_the_physical_key() {
        let cyr_c = KeyEvent::new("\u{441}", "KeyC").ctrl();
        assert_eq!(run(&cyr_c, true, false, false, false), TermKeyAction::Copy);
        let cyr_v = KeyEvent::new("\u{43c}", "KeyV").ctrl();
        assert_eq!(
            run(&cyr_v, false, false, false, false),
            TermKeyAction::Paste
        );
    }

    #[test]
    fn backspace_deletes_only_when_the_line_takes_it() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let mut yes = || {
            calls.set(calls.get() + 1);
            true
        };
        let h = |_: &KeyEvent| false;
        let bs = key("Backspace");
        let mut s = KeyState {
            has_selection: true,
            delete_selection: &mut yes,
            host_owns: &h,
            agent_here: false,
            program_selecting: false,
        };
        assert_eq!(term_key_action(&bs, &mut s), TermKeyAction::Deleted);

        let mut no = || false;
        let mut s = KeyState {
            has_selection: true,
            delete_selection: &mut no,
            host_owns: &h,
            agent_here: false,
            program_selecting: false,
        };
        assert_eq!(term_key_action(&bs, &mut s), TermKeyAction::Pty);

        let mut yes2 = || {
            calls.set(calls.get() + 1);
            true
        };
        let mut s = KeyState {
            has_selection: false,
            delete_selection: &mut yes2,
            host_owns: &h,
            agent_here: false,
            program_selecting: false,
        };
        assert_eq!(term_key_action(&bs, &mut s), TermKeyAction::Pty);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn host_chords_never_reach_the_pty() {
        assert_eq!(
            run(&key("t").ctrl(), false, false, true, false),
            TermKeyAction::Host
        );
    }

    #[test]
    fn shift_enter_is_a_newline_only_where_an_agent_runs() {
        assert_eq!(
            run(&key("Enter").shift(), false, false, false, true),
            TermKeyAction::Newline
        );
        assert_eq!(
            run(&key("Enter").shift(), false, false, false, false),
            TermKeyAction::Pty
        );
        // The label the hotkeys sheet shows names that key.
        assert_eq!(newline_label(KeyOs::Windows), "Shift+Enter");
        assert_eq!(newline_label(KeyOs::Mac), "\u{21e7}\u{21a9}");
    }

    #[test]
    fn ctrl_v_paste_ctrl_shift_v_plain_keyup_pty() {
        assert_eq!(
            run(&key("v").ctrl(), false, false, false, false),
            TermKeyAction::Paste
        );
        assert_eq!(
            run(&key("V").ctrl().shift(), false, false, false, false),
            TermKeyAction::PastePlain
        );
        assert_eq!(
            run(&key("v").ctrl().released(), false, false, false, false),
            TermKeyAction::Pty
        );
    }

    #[test]
    fn ctrl_v_with_alt_is_not_a_paste() {
        assert_eq!(
            run(&key("v").ctrl().alt(), false, false, false, false),
            TermKeyAction::Pty
        );
    }

    #[test]
    fn ctrl_shift_c_and_ctrl_insert_copy_a_selection_and_ctrl_alt_c_does_not() {
        let with_sel = |e: &KeyEvent| run(e, true, false, false, false);
        let insert = || key("Insert");
        assert_eq!(with_sel(&key("C").ctrl().shift()), TermKeyAction::Copy);
        assert_eq!(with_sel(&insert().ctrl()), TermKeyAction::Copy);
        // The Russian layout: the letter is not "c", the physical key is.
        let cyr_c = KeyEvent::new("\u{421}", "KeyC").ctrl().shift();
        assert_eq!(with_sel(&cyr_c), TermKeyAction::Copy);
        // Dvorak's J sits on the physical C key.
        let dvorak_j = KeyEvent::new("J", "KeyC").ctrl().shift();
        assert_eq!(with_sel(&dvorak_j), TermKeyAction::Pty);
        for e in [
            key("c").ctrl().alt(),
            key("C").ctrl().shift().alt(),
            key("C").ctrl().shift().released(),
            insert(),
            insert().shift(),
            insert().ctrl().shift(),
            insert().ctrl().alt(),
        ] {
            assert_eq!(with_sel(&e), TermKeyAction::Pty, "{e:?}");
        }
    }

    #[test]
    fn ctrl_shift_c_with_no_selection_does_nothing_unless_the_program_selects() {
        let act = |program_selecting: bool, sel: bool| {
            let mut d = || false;
            let h = |_: &KeyEvent| false;
            let mut s = KeyState {
                has_selection: sel,
                delete_selection: &mut d,
                host_owns: &h,
                agent_here: true,
                program_selecting,
            };
            term_key_action(&key("C").ctrl().shift(), &mut s)
        };
        assert_eq!(act(false, false), TermKeyAction::Nothing);
        assert_eq!(act(true, false), TermKeyAction::Pty);
        // Flare's own selection comes first.
        assert_eq!(act(true, true), TermKeyAction::Copy);
    }

    #[test]
    fn ctrl_insert_with_no_selection_is_the_shells() {
        assert_eq!(
            run(&key("Insert").ctrl(), false, false, false, false),
            TermKeyAction::Pty
        );
    }

    #[test]
    fn only_shift_and_a_page_key_on_the_main_screen_scrolls() {
        let up = || key("PageUp");
        let down = || key("PageDown");
        assert_eq!(history_page(&up().shift(), false), Some(true));
        assert_eq!(history_page(&down().shift(), false), Some(false));
        assert_eq!(history_page(&up().shift().held(), false), Some(true));
        // A full-screen program gets them.
        assert_eq!(history_page(&up().shift(), true), None);
        assert_eq!(history_page(&down().shift(), true), None);
        for e in [
            up(),
            down(),
            up().ctrl(),
            up().shift().ctrl(),
            up().shift().alt(),
            up().shift().meta(),
            up().shift().released(),
            key("Home").shift(),
            key("ArrowUp").shift(),
        ] {
            assert_eq!(history_page(&e, false), None, "{e:?}");
        }
        // The labels the hotkeys sheet shows name those keys.
        assert_eq!(history_labels(KeyOs::Windows), ("Shift+PgUp", "Shift+PgDn"));
        assert_eq!(history_labels(KeyOs::Mac), ("\u{21e7}PgUp", "\u{21e7}PgDn"));
    }

    #[test]
    fn chords_follow_the_layout_letter() {
        // Dvorak: Ctrl+J is physical KeyC, and must not copy.
        let e = KeyEvent::new("j", "KeyC").ctrl();
        assert!(!is_key(&e, 'c'));
        assert!(is_key(&e, 'j'));
        // Dvorak: the key labelled C is physical KeyI, and does copy.
        assert!(is_key(&KeyEvent::new("c", "KeyI"), 'c'));
        // Russian: a Cyrillic name falls back to the physical key.
        assert!(is_key(&KeyEvent::new("\u{441}", "KeyC"), 'c'));
    }

    fn run_mac(e: &KeyEvent, sel: bool) -> TermKeyAction {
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
    fn mac_cmd_c_copies_and_ctrl_c_stays_the_shells_interrupt() {
        assert_eq!(run_mac(&key("c").meta(), true), TermKeyAction::Copy);
        // No selection: not a copy; the Mac key translation then sends nothing for a Cmd key.
        assert_eq!(run_mac(&key("c").meta(), false), TermKeyAction::Pty);
        assert_eq!(run_mac(&key("c").ctrl(), true), TermKeyAction::Pty);
        assert_eq!(run_mac(&key("c").ctrl(), false), TermKeyAction::Pty);
        assert_eq!(run_mac(&key("c").meta().shift(), true), TermKeyAction::Pty);
        // The Windows copy keys are the terminal's on a Mac.
        for sel in [true, false] {
            let c = key("C").ctrl().shift();
            assert_eq!(run_mac(&c, sel), TermKeyAction::Pty);
            assert_eq!(run_mac(&key("Insert").ctrl(), sel), TermKeyAction::Pty);
        }
    }

    #[test]
    fn mac_cmd_v_pastes_and_ctrl_v_reaches_the_shell() {
        assert_eq!(run_mac(&key("v").meta(), false), TermKeyAction::Paste);
        assert_eq!(
            run_mac(&key("V").meta().shift(), false),
            TermKeyAction::PastePlain
        );
        assert_eq!(run_mac(&key("v").ctrl(), false), TermKeyAction::Pty);
        assert_eq!(run_mac(&key("v").meta().alt(), false), TermKeyAction::Pty);
    }

    #[test]
    fn mac_cmd_a_selects_all_and_ctrl_a_is_line_start() {
        assert_eq!(run_mac(&key("a").meta(), false), TermKeyAction::SelectAll);
        assert_eq!(run_mac(&key("a").ctrl(), false), TermKeyAction::Pty);
        // Windows: Ctrl+A is the shell's, and Cmd+A means nothing to the decision.
        assert_eq!(
            run(&key("a").ctrl(), false, false, false, false),
            TermKeyAction::Pty
        );
        assert_eq!(
            run(&key("a").meta(), false, false, false, false),
            TermKeyAction::Pty
        );
    }

    #[test]
    fn mac_cmd_reads_the_physical_key_like_ctrl_does() {
        let cyr_c = KeyEvent::new("\u{441}", "KeyC").meta();
        assert_eq!(run_mac(&cyr_c, true), TermKeyAction::Copy);
    }

    #[test]
    fn the_primary_modifier_is_ctrl_on_windows_and_cmd_on_the_mac() {
        assert!(KeyOs::Windows.primary(&key("t").ctrl()));
        assert!(!KeyOs::Windows.primary(&key("t").meta()));
        assert!(KeyOs::Mac.primary(&key("t").meta()));
        assert!(KeyOs::Mac.primary(&key("T").meta().shift()));
        assert!(!KeyOs::Mac.primary(&key("t").ctrl()));
        assert!(!KeyOs::Mac.primary(&key("t").meta().ctrl()));
        assert_eq!(KeyOs::default(), KeyOs::Windows);
        assert_eq!(KeyOs::HOST.is_mac(), cfg!(target_os = "macos"));
    }
}
