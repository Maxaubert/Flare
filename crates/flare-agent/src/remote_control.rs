//! Reading Claude Code's Remote Control state and its `/remote-control` screens (rules 1521 to 1523; spec
//! `docs/superpowers/specs/2026-12-11-remote-control-flyout-design.md`).
//!
//! Every string here is MEASURED (Claude Code 2.1.345, fullscreen, plan step 0, fixture
//! `tests/fixtures/remote_control_screens.json`), but for what says NOT MEASURED. The status panel's rows are those of
//! 2.1.345: where a newer Claude words them differently, [`panel_step`] is None. Each matcher is anchored on the structure
//! around its text, never on the text alone: a conversation that quotes these words (this very repo is worked on in Claude) is not a state.
//!
//! The rows are a screen's rows, top to bottom, as the emulator gives them. A no-break space (Claude's prompt glyph is
//! U+276F then U+00A0) reads as a space, and trailing blanks are dropped, so the emulator's trimmed rows and the
//! fixture's rows read the same.

/// What a fullscreen header says of Remote Control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RcState {
    /// The header ends ` · /rc` (MEASURED).
    Active,
    /// The header ends ` · /rc connecting…` (MEASURED).
    Connecting,
    /// ` · /rc reconnecting` (Claude's binary; NOT MEASURED): shown, never acted on.
    Reconnecting,
    /// ` · /rc failed` (Claude's binary; NOT MEASURED): shown, never acted on.
    Failed,
    /// The header row is whole on the screen and carries no `/rc` text (MEASURED).
    Off,
    /// No header, a header that may be cut, or anything else.
    Unknown,
}

/// The step of the connected status panel that is up: which of its three choices is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelStep {
    /// `❯ Disconnect this session`.
    OnDisconnect,
    /// `❯ Show QR code`.
    OnShowQr,
    /// `❯ Continue` (the default; Enter here closes the panel and changes nothing, MEASURED in round 1).
    OnContinue,
}

/// The selected slash-menu row for `/remote-control`, which names what its Enter will do (MEASURED both ways).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashRow {
    /// "Disconnect Remote Control": the session is connected; the Enter opens the status panel.
    Disconnect,
    /// "Control this session from your phone or claude.ai/code": the session is off; the Enter connects.
    Connect,
}

/// The longest header suffix ([`HEADER_CONNECTING`]): a header row read as `Off` must have had room for it.
const LONGEST_SUFFIX: &str = " · /rc reconnecting";
const HEADER_ACTIVE: &str = " · /rc";
const HEADER_CONNECTING: &str = " · /rc connecting…";
const HEADER_RECONNECTING: &str = " · /rc reconnecting";
const HEADER_FAILED: &str = " · /rc failed";
/// The header's three logo rows start with these (the version row holds "Claude Code v").
const LOGO_TOP: &str = "Claude Code v";
const LOGO_MID: &str = "▝▜██████▀";
const LOGO_LOW: &str = " ▝▝   ▝▝   ";
/// The header sits at the top of the screen: its logo starts within these rows.
const HEADER_ROWS: usize = 6;

/// The command, as typed and as the slash menu and transcript echo it.
pub const COMMAND: &str = "/remote-control";
/// The command that turns Remote Control off with no panel, from Claude Code 2.1.347 on (its changelog). The box
/// reads so (MEASURED, 2.1.354 without a login); the transcript's echo of it is NOT MEASURED.
pub const COMMAND_OFF: &str = "/remote-control off";
const SLASH_DISCONNECT: &str = "Disconnect Remote Control";
const SLASH_CONNECT: &str = "Control this session from your phone or claude.ai/code";

const PANEL_TITLE: &str = "Remote Control";
const PANEL_TEXT: &str =
    "This session is available in the Claude mobile app and at https://claude.ai/code/session_";
const PANEL_DISCONNECT: &str = "Disconnect this session";
const PANEL_QR: &str = "Show QR code   Scan with your phone to open this session";
const PANEL_CONTINUE: &str = "Continue";
const PANEL_FOOTER: &str = "↑/↓ to navigate · enter to select · n to close";

const RESULT_OFF: &str = "Remote Control disconnected.";
const RESULT_ON: &str = "/remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_";

/// One row as the matchers read it: a no-break space is a space, trailing blanks dropped.
fn norm(row: &str) -> String {
    row.replace('\u{a0}', " ").trim_end().to_string()
}

fn rows_norm(rows: &[String]) -> Vec<String> {
    rows.iter().map(|r| norm(r)).collect()
}

/// The status panel's top edge: a long run of `▔`.
fn is_panel_rule(r: &str) -> bool {
    let t = r.trim();
    t.chars().count() >= 20 && t.chars().all(|c| c == '▔')
}

/// A row without the snow to its right: Claude's start screen lets single flakes (`·`, `*`, `✻`) fall in the empty
/// cells of the header rows (MEASURED, 2.1.356). A flake is one sign with a space before it; an ellipsis is a cut row.
fn without_snow(row: &str) -> &str {
    let mut row = row.trim_end();
    while let Some((rest, last)) = row.rsplit_once(' ') {
        let mut signs = last.chars();
        match (signs.next(), signs.next()) {
            (Some(c), None) if !c.is_alphanumeric() && c != '…' => row = rest.trim_end(),
            _ => break,
        }
    }
    row
}

/// The fullscreen header's state. `cols` is the tab's width: a header row is read as `Off` only when the longest
/// suffix would have fitted beside it (a cut path could hide the suffix), and never when it ends in an ellipsis.
pub fn rc_state(rows: &[String], cols: usize) -> RcState {
    let rows = rows_norm(rows);
    let Some(i) = (0..HEADER_ROWS.min(rows.len())).find(|&i| {
        rows[i].contains(LOGO_TOP)
            && rows.get(i + 1).is_some_and(|r| r.starts_with(LOGO_MID))
            && rows.get(i + 2).is_some_and(|r| r.starts_with(LOGO_LOW))
    }) else {
        return RcState::Unknown;
    };
    let head = without_snow(&rows[i + 2]);
    if head.ends_with(HEADER_ACTIVE) {
        RcState::Active
    } else if head.ends_with(HEADER_CONNECTING) {
        RcState::Connecting
    } else if head.ends_with(HEADER_RECONNECTING) {
        RcState::Reconnecting
    } else if head.ends_with(HEADER_FAILED) {
        RcState::Failed
    } else if head.contains("/rc") || head.ends_with('…') {
        RcState::Unknown
    } else if head.chars().count() + LONGEST_SUFFIX.chars().count() <= cols {
        RcState::Off
    } else {
        RcState::Unknown
    }
}

/// The prompt box's top border, as the prompt readers find it (a named session has its name in it, rule 1795).
fn box_top(rows: &[String]) -> Option<usize> {
    crate::question::box_borders(rows).map(|(top, _)| top)
}

/// The last non-blank row above `end`.
fn last_above(rows: &[String], end: usize) -> Option<usize> {
    rows[..end].iter().rposition(|r| !r.trim().is_empty())
}

/// The selected slash-menu row for `/remote-control`: the row right on top of the prompt box, `❯ /remote-control`, a
/// run of spaces and its description, exactly.
pub fn slash_row(rows: &[String]) -> Option<SlashRow> {
    let rows = rows_norm(rows);
    let top = box_top(&rows)?;
    let r = rows.get(top.checked_sub(1)?)?;
    let rest = r.strip_prefix("  ❯ ")?.strip_prefix(COMMAND)?;
    if !rest.starts_with("  ") {
        return None;
    }
    match rest.trim_start() {
        SLASH_DISCONNECT => Some(SlashRow::Disconnect),
        SLASH_CONNECT => Some(SlashRow::Connect),
        _ => None,
    }
}

/// The connected status panel, when it is the whole bottom of the screen exactly as measured: its top edge, the title,
/// the text, the three choices in order with one selected, the footer, and nothing under it.
pub fn panel_step(rows: &[String]) -> Option<PanelStep> {
    let rows = rows_norm(rows);
    let edge = rows.iter().rposition(|r| is_panel_rule(r))?;
    let body: Vec<&String> = rows[edge + 1..]
        .iter()
        .filter(|r| !r.trim().is_empty())
        .collect();
    let [title, text, a, b, c, footer] = body.as_slice() else {
        return None;
    };
    if title.as_str() != format!("  {PANEL_TITLE}")
        || !text.starts_with(&format!("  {PANEL_TEXT}"))
        || footer.as_str() != format!("  {PANEL_FOOTER}")
    {
        return None;
    }
    let choice = |row: &str, words: &str| -> Option<bool> {
        if row == format!("  ❯ {words}") {
            Some(true)
        } else if row == format!("    {words}") {
            Some(false)
        } else {
            None
        }
    };
    let picks = [
        choice(a, PANEL_DISCONNECT)?,
        choice(b, PANEL_QR)?,
        choice(c, PANEL_CONTINUE)?,
    ];
    match picks {
        [true, false, false] => Some(PanelStep::OnDisconnect),
        [false, true, false] => Some(PanelStep::OnShowQr),
        [false, false, true] => Some(PanelStep::OnContinue),
        _ => None,
    }
}

/// A Remote Control screen is up in place of the prompt box, measured or not: the panel's top edge with its title right
/// under it, whatever the rest says (the QR code, words of a newer Claude), or the first-use question, with no prompt box
/// under it. Only to hold typing back (rule 1800), never to press a key: [`panel_step`] is for that.
pub fn screen_up(rows: &[String]) -> bool {
    let rows = rows_norm(rows);
    let panel = rows
        .iter()
        .rposition(|r| is_panel_rule(r))
        .is_some_and(|edge| {
            let under = &rows[edge + 1..];
            under
                .iter()
                .find(|r| !r.trim().is_empty())
                .is_some_and(|r| r.trim() == PANEL_TITLE)
                && !crate::question::prompt_box_up(under)
        });
    panel || (first_use_dialog(&rows) && !crate::question::prompt_box_up(&rows))
}

/// The result of a `/remote-control` that is the last thing in the transcript: the row right under the transcript's
/// `❯ /remote-control` (or `❯ /remote-control off`) echo, with nothing after it above the prompt box. `Some(true)` for
/// "is active", `Some(false)` for "disconnected". Typing the command fires no hook, so this is newer than any hook report while it stands.
pub fn last_result(rows: &[String]) -> Option<bool> {
    let rows = rows_norm(rows);
    let top = box_top(&rows)?;
    let r = last_above(&rows, top)?;
    let echo = last_above(&rows, r)?;
    if ![COMMAND, COMMAND_OFF].contains(&rows[echo].strip_prefix("❯ ")?) {
        return None;
    }
    let row = rows[r].trim_start();
    if let Some(rest) = row.strip_prefix('⎿') {
        return (rest.trim() == RESULT_OFF).then_some(false);
    }
    row.strip_prefix(RESULT_ON)
        .filter(|id| !id.is_empty() && !id.contains(' '))
        .map(|_| true)
}

/// Claude's first-use question for Remote Control (the words "Enable Remote Control" and "Never mind" are from Claude's
/// binary; the layout is NOT MEASURED): two choice rows next to each other, each the whole row (after an optional
/// `❯ ` marker and an optional `1. ` number), one of them selected. A reply that quotes the words is prose, not two
/// such rows. Only the job's outcome rests on it: the runner presses no key in the Watch phase either way.
pub fn first_use_dialog(rows: &[String]) -> bool {
    let rows = rows_norm(rows);
    let lines: Vec<&str> = rows
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty())
        .collect();
    /// The row's words and whether it is selected, when it is a choice row.
    fn choice(row: &str) -> (bool, &str) {
        let (picked, rest) = match row.strip_prefix('❯') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, row),
        };
        let rest = match rest.split_once(". ") {
            Some((n, words)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => words,
            _ => rest,
        };
        (picked, rest)
    }
    lines.windows(2).any(|w| {
        let (a_on, a) = choice(w[0]);
        let (b_on, b) = choice(w[1]);
        a == "Enable Remote Control" && b == "Never mind" && (a_on != b_on)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/remote_control_screens.json"
        ))
        .expect("fixture")
    }

    fn case(name: &str) -> Vec<String> {
        fixture()[name]
            .as_array()
            .unwrap_or_else(|| panic!("case {name}"))
            .iter()
            .map(|v| v.as_str().expect("row").to_string())
            .collect()
    }

    /// The rows as Flare's emulator gives them: trailing blanks, a no-break space among them, trimmed.
    fn emulated(rows: &[String]) -> Vec<String> {
        rows.iter().map(|r| r.trim_end().to_string()).collect()
    }

    const COLS: usize = 140;

    /// Rule 1521: each measured header reads as itself, in the fixture's rows and in the emulator's trimmed ones.
    #[test]
    fn each_measured_state_reads_as_itself() {
        for (name, want) in [
            ("fsConnecting", RcState::Connecting),
            ("fsActiveIdle", RcState::Active),
            ("r2PanelOnDisconnect", RcState::Active),
            ("r2AfterDisconnect", RcState::Off),
            ("r2OffAfterReply", RcState::Off),
            ("r2SlashMenuOff", RcState::Off),
            ("r2AfterReconnect", RcState::Active),
        ] {
            assert_eq!(rc_state(&case(name), COLS), want, "{name}");
            assert_eq!(rc_state(&emulated(&case(name)), COLS), want, "{name}");
        }
    }

    /// Rule 1521: the header scrolled away (a long reply) reads Unknown, never Off.
    #[test]
    fn no_header_or_footer_reads_unknown() {
        for name in [
            "fsAfter120Lines",
            "fsSlashMenuConnected",
            "fsPanelConnected",
            "fsAfterPanelContinue",
        ] {
            assert_eq!(rc_state(&case(name), COLS), RcState::Unknown, "{name}");
        }
        assert_eq!(rc_state(&[], COLS), RcState::Unknown);
    }

    /// Rule 1521: `Off` needs the whole header row: a header lower on the screen (a quote in the transcript) or one
    /// with a cut path is no reading.
    #[test]
    fn off_needs_the_row_that_would_carry_rc() {
        let mut quoted = vec![String::new(); 8];
        quoted.extend(case("r2AfterDisconnect").into_iter().take(4));
        assert_eq!(rc_state(&quoted, COLS), RcState::Unknown);
        let mut cut = case("r2AfterDisconnect");
        cut[3] = format!("{}…", cut[3].chars().take(40).collect::<String>());
        assert_eq!(rc_state(&cut, COLS), RcState::Unknown);
    }

    /// Rule 1521 (issue #439): Claude's start screen lets snow fall over the header row (MEASURED, 2.1.356). A flake to
    /// the right changes no state; a word or a cut path still does.
    #[test]
    fn snow_beside_the_header_changes_no_state() {
        for (name, want) in [
            ("fsActiveIdle", RcState::Active),
            ("fsConnecting", RcState::Connecting),
            ("r2AfterDisconnect", RcState::Off),
        ] {
            for snow in ["             ·", " *", "    ✻  ·      *"] {
                let mut rows = case(name);
                rows[3] = format!("{}{snow}", norm(&rows[3]));
                assert_eq!(rc_state(&rows, COLS), want, "{name} with {snow:?}");
            }
        }
        for tail in ["   *   word", " …", "*"] {
            let mut rows = case("fsActiveIdle");
            rows[3] = format!("{}{tail}", norm(&rows[3]));
            assert_eq!(rc_state(&rows, COLS), RcState::Unknown, "{tail:?}");
        }
    }

    /// Rule 1521: a narrow tab, where the suffix may not have fitted, reads Unknown (70 columns were not measured).
    #[test]
    fn a_narrow_tab_reads_unknown_not_off() {
        let rows = case("r2AfterDisconnect");
        let head = rows[3].chars().count();
        assert_eq!(rc_state(&rows, head), RcState::Unknown);
        assert_eq!(
            rc_state(&rows, head + LONGEST_SUFFIX.chars().count()),
            RcState::Off
        );
        // An active header stays readable whatever the width: its suffix is on the row.
        assert_eq!(rc_state(&case("fsActiveIdle"), 70), RcState::Active);
    }

    /// Rule 1523: the panel steps match only the measured screens.
    #[test]
    fn the_panel_steps_match_only_the_measured_screens() {
        assert_eq!(
            panel_step(&case("fsPanelConnected")),
            Some(PanelStep::OnContinue)
        );
        assert_eq!(
            panel_step(&case("r2PanelOnContinue")),
            Some(PanelStep::OnContinue)
        );
        assert_eq!(
            panel_step(&case("r2PanelOnShowQr")),
            Some(PanelStep::OnShowQr)
        );
        assert_eq!(
            panel_step(&emulated(&case("r2PanelOnDisconnect"))),
            Some(PanelStep::OnDisconnect)
        );
        for name in [
            "fsActiveIdle",
            "r2SlashMenuConnected",
            "r2AfterDisconnect",
            "fsAfterPanelContinue",
        ] {
            assert_eq!(panel_step(&case(name)), None, "{name}");
        }
        // One row changed, one row more, or two choices selected: no step.
        let mut odd = case("r2PanelOnShowQr");
        odd[39] = "  ↑/↓ to navigate · enter to select · esc to close".into();
        assert_eq!(panel_step(&odd), None);
        let mut more = case("r2PanelOnShowQr");
        more[38] = "  Are you sure?".into();
        assert_eq!(panel_step(&more), None);
        let mut two = case("r2PanelOnShowQr");
        two[37] = "  ❯ Continue".into();
        assert_eq!(panel_step(&two), None);
    }

    /// Rule 1800: a panel whose words changed still holds typing back, though no key is pressed on it; a box under it,
    /// or a reply that only names it, does not.
    #[test]
    fn a_remote_control_screen_is_up_whatever_its_rows_say() {
        for name in ["fsPanelConnected", "r2PanelOnShowQr", "r2PanelOnDisconnect"] {
            assert!(screen_up(&case(name)), "{name}");
        }
        for name in ["fsActiveIdle", "r2SlashMenuConnected", "r2AfterDisconnect"] {
            assert!(!screen_up(&case(name)), "{name}");
        }
        let mut changed = case("r2PanelOnShowQr");
        changed[38] = "  Something new".into();
        assert_eq!(panel_step(&changed), None);
        assert!(screen_up(&changed));
        let rule = "─".repeat(40);
        let mut closed = changed.clone();
        closed.extend([rule.clone(), "❯ ".into(), rule]);
        assert!(!screen_up(&closed), "the prompt box is back under it");
        let mut ask = case("r2AfterDisconnect");
        ask.extend(["❯ Enable Remote Control".into(), "  Never mind".into()]);
        assert!(
            first_use_dialog(&ask) && !screen_up(&ask),
            "quoted, the box is up"
        );
        assert!(screen_up(&[
            "❯ Enable Remote Control".to_string(),
            "  Never mind".to_string()
        ]));
    }

    /// Rules 1522 and 1523: the selected slash row says which way its Enter goes, in the measured words only.
    #[test]
    fn the_slash_row_names_its_direction() {
        assert_eq!(
            slash_row(&case("r2SlashMenuConnected")),
            Some(SlashRow::Disconnect)
        );
        assert_eq!(
            slash_row(&case("fsSlashMenuConnected")),
            Some(SlashRow::Disconnect)
        );
        assert_eq!(
            slash_row(&emulated(&case("r2SlashMenuOff"))),
            Some(SlashRow::Connect)
        );
        for name in [
            "r2ActiveAfterReply",
            "r2AfterDisconnect",
            "fsPanelConnected",
        ] {
            assert_eq!(slash_row(&case(name)), None, "{name}");
        }
        let mut other = case("r2SlashMenuOff");
        other[33] = "  ❯ /remote-control                   Something new".into();
        assert_eq!(slash_row(&other), None);
    }

    /// Rule 1521: the result row counts only as the last thing in the transcript, right under its echo.
    #[test]
    fn the_result_row_counts_only_right_under_its_echo() {
        assert_eq!(last_result(&case("r2AfterDisconnect")), Some(false));
        assert_eq!(last_result(&case("r2AfterReconnect")), Some(true));
        assert_eq!(
            last_result(&case("r2OffAfterReply")),
            None,
            "a reply came after it"
        );
        assert_eq!(last_result(&case("fsAfterPanelContinue")), None);
        assert_eq!(last_result(&case("r2ActiveAfterReply")), None);
        // Under `/remote-control off` (NOT MEASURED: the fixture's screen with that echo), and under no other argument.
        let mut off = case("r2AfterDisconnect");
        off[12] = format!("❯ {COMMAND_OFF}");
        assert_eq!(last_result(&off), Some(false));
        off[12] = "❯ /remote-control offer".into();
        assert_eq!(last_result(&off), None);
    }

    /// Rule 1521: a reply that quotes the header, the panel or the result words is no state.
    #[test]
    fn a_reply_that_mentions_rc_active_is_not_the_state() {
        let mut rows = case("r2OffAfterReply");
        rows[17] = "● The header ends · /rc and the panel says ❯ Disconnect this session".into();
        rows[18] = "  Remote Control disconnected.".into();
        rows[19] = "  ❯ /remote-control                   Disconnect Remote Control".into();
        assert_eq!(rc_state(&rows, COLS), RcState::Off);
        assert_eq!(slash_row(&rows), None, "no slash menu: the row is a quote");
        assert_eq!(last_result(&rows), None);
        assert_eq!(panel_step(&rows), None);
        assert!(!first_use_dialog(&rows));
    }

    #[test]
    fn the_first_use_dialog_needs_both_choices() {
        let mut rows = case("r2SlashMenuOff");
        assert!(!first_use_dialog(&rows));
        rows[30] = "  Enable Remote Control?".into();
        rows[31] = "  ❯ Enable Remote Control".into();
        rows[32] = "    Never mind".into();
        assert!(first_use_dialog(&rows));
        // Numbered choices, the second selected.
        rows[31] = "    1. Enable Remote Control".into();
        rows[32] = "  ❯ 2. Never mind".into();
        assert!(first_use_dialog(&rows));
    }

    /// The first-use question is anchored on its two choice rows, never on the words alone (NOT MEASURED layout).
    #[test]
    fn a_reply_that_quotes_the_first_use_words_is_no_dialog() {
        let mut rows = case("r2OffAfterReply");
        rows[17] = "● Pick Enable Remote Control, or Never mind to skip it.".into();
        assert!(!first_use_dialog(&rows));
        // Both words on rows of their own, but apart, or with no choice selected.
        rows[17] = "  Enable Remote Control".into();
        rows[18] = "  something else".into();
        rows[19] = "  ❯ Never mind".into();
        assert!(!first_use_dialog(&rows));
        rows[18] = "  Never mind".into();
        rows[19] = String::new();
        assert!(!first_use_dialog(&rows), "no choice selected");
    }

    /// Rule 1799: a named session has its name in the box's top border (rule 1795). The slash row and the result row
    /// above that box read the same.
    #[test]
    fn a_named_sessions_box_reads_the_same() {
        let named = |name: &str| {
            let mut rows = rows_norm(&case(name));
            let (top, low) = crate::question::box_borders(&rows).expect("the box");
            let wide = rows[low].chars().count();
            let end = " my-session ─";
            rows[top] = format!("{}{end}", "─".repeat(wide - end.chars().count()));
            rows
        };
        for (name, want) in [
            ("r2SlashMenuConnected", SlashRow::Disconnect),
            ("r2SlashMenuOff", SlashRow::Connect),
        ] {
            assert_eq!(slash_row(&named(name)), Some(want), "{name}");
        }
        assert_eq!(last_result(&named("r2AfterDisconnect")), Some(false));
        assert_eq!(last_result(&named("r2AfterReconnect")), Some(true));
    }

    /// The fixture's own key list: the text, Enter and Up, each after its measured screen (the runner types no Up any more).
    #[test]
    fn the_fixture_keys_are_the_measured_ones() {
        let keys = fixture()["r2Keys"].as_array().expect("r2Keys").clone();
        let hex: Vec<&str> = keys.iter().map(|k| k["hex"].as_str().unwrap()).collect();
        assert_eq!(
            hex,
            [
                "2f72656d6f74652d636f6e74726f6c",
                "0d",
                "1b5b41",
                "1b5b41",
                "0d",
                "2f72656d6f74652d636f6e74726f6c",
                "0d"
            ]
        );
        assert_eq!(
            hex[0],
            COMMAND
                .bytes()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
    }
}
