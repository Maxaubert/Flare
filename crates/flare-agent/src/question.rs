//! Reading a question on the Claude screen (Task 6). Ported from Prism Terminal's `agentQuestion.ts`.
//!
//! IS THE AGENT WAITING ON YOU? Claude Code says nothing to the terminal about a question. MEASURED:
//! the title goes idle exactly as it does when the agent has finished. What differs is the SCREEN: the
//! question box draws its footer, "Enter to select · ↑/↓ to navigate · Esc to cancel", and a permission
//! prompt asks "Do you want to ...?" over numbered choices ("1. Yes"). The rows here are the bottom rows
//! of the screen (trailing blanks trimmed), read when the title goes idle and again as output settles.

use regex::Regex;
use std::sync::LazyLock;

use crate::question_widget::is_name_rule;

static FOOTER_SELECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Enter to select").expect("FOOTER_SELECT"));
static FOOTER_CANCEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Esc to cancel").expect("FOOTER_CANCEL"));
/// The question widget's hint of Claude Code 2.1.351, from its opening at the start of a row to "esc to cancel" at the
/// end of one (measured 2026-12-17): it words the hint after the cursor's row, and a page with several answers has no
/// "Enter to select". In a narrow tab the hint wraps over up to two more rows, "cancel" alone on the last (measured at
/// 60 columns).
static FOOTER_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?im)^[ \t]*(?:↑/↓ to navigate|enter to (?:select|confirm|submit)|space to toggle|←/→ to switch)\b[^\n]*(?:\n[^\n]*){0,2}?\besc(?:[ \t]+|[ \t]*\n[ \t]*)to(?:[ \t]+|[ \t]*\n[ \t]*)cancel[ \t]*$",
    )
    .expect("FOOTER_ROW")
});
/// Claude Code's question hint while the cursor is in the typed-answer row: "ctrl+g to edit in Notepad" (the editor's
/// name differs per system). The hint is worded after the cursor's row, so it shows only there (measured 2026-12-17).
static TYPED_ROW_HINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bctrl\+g to edit in\b").expect("TYPED_ROW_HINT"));
static PERMISSION_ASK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Do you want to [^\n]*\?").expect("PERMISSION_ASK"));
pub(crate) static PERMISSION_YES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)(^|\s)1\.\s+Yes\b").expect("PERMISSION_YES"));

/// True when Claude shows its "This session belongs to another account" dialog (rule 1623): its title on a row of its
/// own, its "Exit Claude Code" choice below that, and its footer on the last row with text. The same words quoted in a
/// conversation have something else under them, so they are no dialog; an old prompt box above it does not matter.
/// Pressing `n` exits Claude cleanly without approving an account move or copy.
pub fn account_mismatch_dialog(rows: &[String]) -> bool {
    let Some(last) = rows.iter().rposition(|r| !r.trim().is_empty()) else {
        return false;
    };
    let footer = rows[last].trim();
    if !(footer.starts_with("enter to confirm") && footer.ends_with("n to exit")) {
        return false;
    }
    let title = rows[..last]
        .iter()
        .rposition(|r| r.trim() == "This session belongs to another account");
    title.is_some_and(|t| {
        let body = &rows[t + 1..last];
        !input_box_up(body)
            && body
                .iter()
                .any(|r| r.trim().trim_start_matches('❯').trim_start() == "Exit Claude Code")
    })
}

/// True when the rows show a question box: the question tool's footer, or a permission prompt.
pub fn looks_like_question(rows: &[String]) -> bool {
    // A question box takes the place of the prompt box. With the empty input box up, between its two
    // rules, nothing is being asked: words that quote the footer or "Do you want to ...?" are
    // conversation (review #49).
    if input_box_up(rows) {
        return false;
    }
    let text = rows.join("\n");
    // The question tool's footer.
    if (FOOTER_SELECT.is_match(&text) && FOOTER_CANCEL.is_match(&text))
        || FOOTER_ROW.is_match(&text)
    {
        return true;
    }
    // A permission prompt: the question and its first, numbered answer.
    PERMISSION_ASK.is_match(&text) && PERMISSION_YES.is_match(&text)
}

/// True when a question box shows with its cursor in the typed-answer row (rule 1809): text goes into that row as typed
/// or pasted, so words for it need not wait for the answer. The hint counts only inside the question tool's own
/// footer (the last one on the rows): a permission box, or the words quoted in conversation, never pass.
pub fn question_typed_row(rows: &[String]) -> bool {
    if !looks_like_question(rows) {
        return false;
    }
    let text = rows.join("\n");
    FOOTER_ROW
        .find_iter(&text)
        .last()
        .is_some_and(|m| TYPED_ROW_HINT.is_match(m.as_str()) && text[m.end()..].trim().is_empty())
}

/// How many rows above its "1. Yes" a permission prompt's "Do you want to ...?" line may start (a long line wraps).
const ASK_ROWS_ABOVE_YES: usize = 5;

/// The "Do you want to ...?" line of the permission prompt on these rows (question bridge, phase 1), trimmed, or None
/// when no permission prompt shows. It holds to [`looks_like_question`]'s guard (no prompt box up), and takes the line
/// only from the few rows just above the LAST numbered "1. Yes", and below any rule between them: the rows reach into
/// scrollback, where the conversation may quote the phrase, and a prompt that asks in other words ("Would you like to
/// proceed?") must not borrow an older line. A line wrapped over rows is joined first.
pub fn permission_line(rows: &[String]) -> Option<String> {
    if input_box_up(rows) {
        return None;
    }
    let yes = rows.iter().rposition(|r| PERMISSION_YES.is_match(r))?;
    let floor = rows[..yes]
        .iter()
        .rposition(|r| RULE.is_match(r))
        .map_or(0, |i| i + 1);
    let start = yes.saturating_sub(ASK_ROWS_ABOVE_YES).max(floor);
    // The line starts its own row: a command or a quote that holds the phrase further along a row is not it.
    let start = start
        + rows[start..yes]
            .iter()
            .rposition(|r| r.trim_start().to_lowercase().starts_with("do you want to "))?;
    let joined = rows[start..yes]
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let line = PERMISSION_ASK.find_iter(&joined).last()?.as_str().trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// A rule of the prompt's box: a long run of box-drawing dashes.
pub(crate) static RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*─{20,}\s*$").expect("RULE"));
/// The top rule of a named session's box (Claude Code 2.1.346, recorded; rule 1582): the session's name sits in it,
/// `──── name ─`. A long name is cut and leaves no dash before it: ` long name… ─`. One blank goes before the name and
/// one after it. A row inside the box starts with the mark or two blanks, so typed text never reads as this rule.
static NAMED_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:─+ \S.*| \S.*…) ─\s*$").expect("NAMED_RULE"));
/// A named rule is a screen wide: shorter rows are text.
const NAMED_RULE_MIN: usize = 20;

/// The row is a plain rule of the prompt's box (its bottom, and its top while the session has no name).
pub(crate) fn is_rule(row: &str) -> bool {
    RULE.is_match(row)
}

/// The row can be the prompt box's top rule: a plain one, or one that carries the session's name (rule 1582).
pub fn is_top_rule(row: &str) -> bool {
    is_rule(row) || (NAMED_RULE.is_match(row) && row.trim_end().chars().count() >= NAMED_RULE_MIN)
}

/// Row `i` is the top border of the prompt box whose lower rule is row `low`: a plain rule, or in a named session one as
/// wide as `low` with the session's name in it, straight above the box's `❯` row (rule 1795; a draft's own row that ends
/// in a dash is none).
fn box_top(rows: &[String], i: usize, low: usize) -> bool {
    RULE.is_match(&rows[i])
        || (rows.get(i + 1).is_some_and(|p| p.starts_with('❯'))
            && is_name_rule(&rows[i], rows[low].chars().count()))
}

/// The prompt box is on the screen: a rule, the `❯` input row (and any more rows of a draft), a rule.
pub(crate) fn input_box_up(rows: &[String]) -> bool {
    (0..rows.len()).any(|i| {
        rows.get(i + 1).is_some_and(|p| p.starts_with('❯'))
            && (i + 2..rows.len().min(i + 8))
                .any(|low| RULE.is_match(&rows[low]) && box_top(rows, i, low))
    })
}

/// The two lowest borders on these rows, top and bottom: the prompt box's, when one is up.
pub(crate) fn box_borders(rows: &[String]) -> Option<(usize, usize)> {
    let low = rows.iter().rposition(|r| RULE.is_match(r))?;
    let top = (0..low).rev().find(|i| box_top(rows, *i, low))?;
    Some((top, low))
}

/// The rows between them.
fn box_rows(rows: &[String]) -> Option<&[String]> {
    let (top, low) = box_borders(rows)?;
    Some(&rows[top + 1..low])
}

/// Text already typed in Claude's prompt box, unsent: a row of the box (between its two rules) holds
/// something after the `❯` mark. `false` when no box is on the screen to be read: the caller then cannot
/// tell, and the send's other checks stand (review #27).
pub fn prompt_has_draft(rows: &[String]) -> bool {
    prompt_draft(rows).unwrap_or(false)
}

/// [`prompt_has_draft`], telling "no box on the screen" (`None`) from an empty box (`Some(false)`): the
/// dictation send watches its words land in the box and its Enter empty it, and can only when it is there.
pub fn prompt_draft(rows: &[String]) -> Option<bool> {
    Some(box_rows(rows)?.iter().any(|r| {
        let body = r.trim_start_matches(['❯', '>']);
        !body
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}')
            .is_empty()
    }))
}

/// Claude's prompt box is up: a rule, a `❯` row under it, and a rule a few rows below. Unlike [`prompt_text`] (any two
/// rules), never true for a question widget's page (rule 1510).
pub fn prompt_box_up(rows: &[String]) -> bool {
    input_box_up(rows)
}

/// The text in Claude's prompt box (its rows between the two rules, the `❯` mark and blank rows dropped, joined by
/// one space): `None` when no box is on the screen, `Some("")` for an empty one. The "Claude sessions" rows press the
/// Enter after `/exit` only once the box shows exactly that (rule 1381).
pub fn prompt_text(rows: &[String]) -> Option<String> {
    let parts: Vec<&str> = box_rows(rows)?
        .iter()
        .map(|r| {
            r.trim_start_matches(['❯', '>'])
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}')
        })
        .filter(|s| !s.is_empty())
        .collect();
    Some(parts.join(" "))
}

/// The keys that settle a question: Enter, Esc, Ctrl+C, or exactly one digit 1 to 9.
///
/// A question lasts until it is answered. Turning a permission prompt down or cancelling with Esc ends
/// the turn with no hook, so these keys are heard too. Walking the choices is not one.
pub fn answers_question(key: &str) -> bool {
    if key == "\r" || key == "\x1b" || key == "\x03" {
        return true;
    }
    let mut chars = key.chars();
    matches!((chars.next(), chars.next()), (Some('1'..='9'), None))
}

/// A key that settles a box, with the box gone from the screen after it. A box still up is the next of
/// several questions, still waiting, and so is the form's last page, which has no hint of keys (rule 2096).
pub fn question_answered(key: &str, rows: &[String]) -> bool {
    answers_question(key) && !looks_like_question(rows) && !submit_page_up(rows)
}

/// The form's last page is the lowest thing on the rows: "Ready to submit your answers?" and its two choices. Read from
/// the bottom, as the page's top may be above the rows of a tail.
fn submit_page_up(rows: &[String]) -> bool {
    let mut up = rows
        .iter()
        .rev()
        .map(|r| r.trim().trim_start_matches('❯').trim_start())
        .filter(|r| !r.is_empty());
    up.next() == Some("2. Cancel")
        && up.next() == Some("1. Submit answers")
        && up.next() == Some("Ready to submit your answers?")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a row list from string slices.
    fn rows(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| (*s).to_string()).collect()
    }

    /// Rule 2096: the Enter that leads to the form's last page (recorded) answers nothing yet; one that leaves it does.
    #[test]
    fn the_forms_submit_page_still_waits() {
        let all: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/question_widget_screens.json"
        ))
        .unwrap();
        let page: Vec<String> =
            serde_json::from_value(all["run2-08-enter-answer"].clone()).unwrap();
        let end = page.iter().rposition(|r| !r.trim().is_empty()).unwrap() + 1;
        assert!(!question_answered("\r", &page[..end]));
        assert!(
            !question_answered("\r", &page[end - 6..end]),
            "a short tail"
        );
        let mut after = page[..end].to_vec();
        after.extend(rows(&["", "● Thanks, going on."]));
        assert!(question_answered("\r", &after), "words quoted above");
    }

    /// Rule 1795: a named session's prompt box has the name in its top border. The box is up, its draft is read, and a
    /// draft's own row that ends in a dash is no border.
    #[test]
    fn a_named_sessions_prompt_box_is_a_prompt_box() {
        let top = format!("{} my-session ─", "─".repeat(27));
        let low = "─".repeat(40);
        let boxed = |inner: &[&str]| {
            let mut r = rows(&["Do you want to go on?", "1. Yes", "", &top]);
            r.extend(rows(inner));
            r.extend(rows(&[&low, "  ⏵⏵ auto mode on"]));
            r
        };
        let empty = boxed(&["❯ "]);
        assert!(prompt_box_up(&empty) && !looks_like_question(&empty));
        assert_eq!(prompt_draft(&empty), Some(false));
        assert_eq!(prompt_text(&empty).as_deref(), Some(""));
        let dash = format!("  {} ─", "x".repeat(36));
        let draft = boxed(&["❯ hello", &dash, ""]);
        assert!(prompt_text(&draft).is_some_and(|t| t.starts_with("hello")));
        assert_eq!(prompt_draft(&draft), Some(true));
        // A top border of another width is none.
        let mut other = empty;
        other[3] = "──── my-session ─".into();
        assert!(!prompt_box_up(&other));
    }

    fn question_box() -> Vec<String> {
        rows(&[
            "● Which colour do you prefer?",
            "",
            "  ❯ 1. Red",
            "    2. Blue",
            "    3. Type something.",
            "",
            "Enter to select · ↑/↓ to navigate · Esc to cancel",
        ])
    }

    fn permission() -> Vec<String> {
        rows(&[
            " Bash command",
            "",
            "   echo hello-signals",
            "   Print a test string",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and don't ask again for echo commands in this folder",
            "   3. No, and tell Claude what to do differently (esc)",
        ])
    }

    fn finished() -> Vec<String> {
        rows(&[
            "● I ran the command and it printed: hello-signals",
            "",
            "✻ Worked for 7s · done 18:49",
            "",
            "────────────────────────────────────────",
            "❯ ",
            "────────────────────────────────────────",
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ])
    }

    fn rule() -> String {
        "╌".repeat(40)
    }

    fn a_box() -> Vec<String> {
        let dashes = "─".repeat(40);
        let rule = rule();
        rows(&[
            "  ⎿  Waiting…",
            "",
            &dashes,
            " Bash command",
            " Run a 25-second sleep via PowerShell",
            &rule,
            " powershell -NoProfile -Command Start-Sleep 25",
            &rule,
            " Permission rule Bash(powershell *) requires confirmation for this command.",
            " /permissions to update rules",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend",
        ])
    }

    fn a_after_yes() -> Vec<String> {
        let dashes = "─".repeat(40);
        rows(&[
            "❯ Use the Bash tool to run exactly this command once, nothing else, then reply OK: powershell -NoProfile -Command Start-Sleep 25",
            "",
            "● Bash(powershell -NoProfile -Command Start-Sleep 25)",
            "  ⎿  Running…",
            "",
            "✻ Cultivating… (4s · ↓ 220 tokens)",
            "",
            &dashes,
            "❯ ",
            &dashes,
            "  ⏸ manual mode on · esc to interrupt · ← 3 agents                                       ◐ medium · /effort",
        ])
    }

    fn g2_box() -> Vec<String> {
        let dashes = "─".repeat(40);
        let rule = rule();
        rows(&[
            "✻ Waiting for 2 background agents to finish",
            "",
            &dashes,
            " Bash command · from the general-purpose agent",
            " Run a 25-second sleep via PowerShell",
            &rule,
            " powershell -NoProfile -Command Start-Sleep 25",
            &rule,
            " Permission rule Bash(powershell *) requires confirmation for this command.",
            " /permissions to update rules",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend · ctrl+x ctrl+k twice to stop background agents",
        ])
    }

    fn g2_after_yes() -> Vec<String> {
        let dashes = "─".repeat(40);
        rows(&[
            "✻ Waiting for 2 background agents to finish",
            "",
            &dashes,
            "❯ ",
            &dashes,
            "  ⏸ manual mode on · ? for shortcuts · ← 3 agents · ↓ to manage                        ◐ medium · /effort",
            "",
            "  ● main",
            "  ◯ general-purpose  Run 25s sleep command                                     19s · ↓ 34.6k tokens",
            "  ◯ general-purpose  Run five sequential echo calls                            19s · ↓ 37.3k tokens",
        ])
    }

    #[test]
    fn knows_the_question_tools_box() {
        assert!(looks_like_question(&question_box()));
    }

    #[test]
    fn knows_a_permission_prompt() {
        assert!(looks_like_question(&permission()));
    }

    #[test]
    fn does_not_take_a_finished_answer_or_an_idle_prompt_for_a_question() {
        assert!(!looks_like_question(&finished()));
        assert!(!looks_like_question(&rows(&["PS C:\\Users\\me> "])));
    }

    #[test]
    fn a_draft_in_the_prompt_box_is_seen_and_an_empty_box_is_not() {
        let dashes = "─".repeat(40);
        let with =
            |input: &str| rows(&["● done", "", &dashes, input, &dashes, "  ⏵⏵ auto mode on"]);
        assert!(!prompt_has_draft(&with("❯ ")));
        assert!(!prompt_has_draft(&with("❯\u{a0}")));
        assert!(prompt_has_draft(&with("❯ fix the thing")));
        assert!(prompt_has_draft(&with("❯\u{a0}half a thought")));
        // No box on the screen: unknown, so no draft is claimed.
        assert!(!prompt_has_draft(&rows(&["PS C:\\w> npm test"])));
    }

    #[test]
    fn prompt_draft_tells_no_box_from_an_empty_box_and_sees_a_long_paste() {
        let dashes = "─".repeat(40);
        let with = |input: &str| rows(&["● done", &dashes, input, &dashes, "  ⏵⏵ auto mode on"]);
        assert_eq!(prompt_draft(&with("❯ ")), Some(false));
        assert_eq!(prompt_draft(&with("❯ fix it")), Some(true));
        // Claude shows a long paste as one line that names it.
        assert_eq!(
            prompt_draft(&with("❯ [Pasted text #3 +40 lines]")),
            Some(true)
        );
        assert_eq!(prompt_draft(&rows(&["PS C:\\w> npm test"])), None);
    }

    /// Rule 1381: the box's text, empty for an empty box, none without a box; the rows under the box (the slash
    /// command list, the mode line) are not in it.
    #[test]
    fn prompt_text_reads_the_box_only() {
        let dashes = "─".repeat(40);
        let with = |input: &str| {
            rows(&[
                "● done",
                &dashes,
                input,
                &dashes,
                "  /exit   Exit the REPL",
                "  ⏵⏵ auto mode on",
            ])
        };
        assert_eq!(prompt_text(&with("❯ ")).as_deref(), Some(""));
        assert_eq!(prompt_text(&with("❯\u{a0}/exit")).as_deref(), Some("/exit"));
        assert_eq!(
            prompt_text(&with("❯ fix it /exit")).as_deref(),
            Some("fix it /exit")
        );
        assert_eq!(prompt_text(&rows(&["PS C:\\w> /exit"])), None);
    }

    /// Rule 1582: the session's name in the top rule is still the box's top; a typed row never is, and the bottom
    /// rule never carries a name.
    #[test]
    fn a_named_top_rule_is_the_boxs_top_and_typed_text_is_not() {
        let dashes = "─".repeat(40);
        let named = format!("{} fix login ─", "─".repeat(28));
        let cut = " a very long name that goes on and on… ─";
        for top in [named.as_str(), cut] {
            let with = |input: &[&str]| {
                let mut r = vec!["● Enter to select · Esc to cancel", "", top];
                r.extend(input);
                r.extend([dashes.as_str(), "  ⏵⏵ auto mode on"]);
                rows(&r)
            };
            assert_eq!(prompt_text(&with(&["❯ "])).as_deref(), Some(""));
            assert_eq!(prompt_draft(&with(&["❯ "])), Some(false));
            assert_eq!(prompt_draft(&with(&["❯ fix it"])), Some(true));
            assert!(!looks_like_question(&with(&["❯ "])), "a quoted footer");
            // Rows of a draft that look like a rule stay text.
            let draft = with(&["❯ one", "  two goes on and on and on… ─", "  ── three ─"]);
            assert_eq!(
                prompt_text(&draft).as_deref(),
                Some("one two goes on and on and on… ─ ── three ─")
            );
        }
        for no in [
            "── a ─",
            "─── note",
            " a name cut by nobody ─",
            "  two blanks before the words… ─",
        ] {
            assert!(!is_top_rule(no), "{no}");
        }
        // A name at the bottom is no bottom rule.
        assert_eq!(prompt_text(&rows(&[&dashes, "❯ ", &named])), None);
    }

    #[test]
    fn conversation_that_quotes_a_question_above_the_prompt_box_is_not_one() {
        let dashes = "─".repeat(40);
        let quoting = rows(&[
            "● The footer says \"Enter to select · Esc to cancel\" and the prompt",
            "  asks: Do you want to proceed?",
            "   1. Yes",
            "",
            &dashes,
            "❯ ",
            &dashes,
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ]);
        assert!(!looks_like_question(&quoting));
        // The same words with the real box up (no input box) still read as a question.
        assert!(looks_like_question(&permission()));
    }

    #[test]
    fn does_not_take_words_that_merely_mention_it() {
        assert!(!looks_like_question(&rows(&[
            "Press Esc to cancel a build.",
            "Done."
        ])));
        assert!(!looks_like_question(&rows(&[
            "Do you want to know more? Read the docs."
        ])));
    }

    #[test]
    fn enter_esc_ctrl_c_and_a_numbered_choice_settle_a_box() {
        for k in ["\r", "\x1b", "\x03", "1", "3", "9"] {
            assert!(answers_question(k), "key {k:?}");
        }
    }

    #[test]
    fn walking_the_choices_or_typing_a_letter_does_not() {
        for k in ["\x1b[A", "\x1b[B", "\t", "a", " ", "0", "12", ""] {
            assert!(!answers_question(k), "key {k:?}");
        }
    }

    #[test]
    fn an_answering_key_with_the_box_gone_is_an_answer() {
        assert!(question_answered("\r", &finished()));
        assert!(question_answered("\x1b", &rows(&["PS C:\\Users\\me> "])));
    }

    #[test]
    fn the_box_still_up_is_not() {
        assert!(!question_answered("\r", &question_box()));
        assert!(!question_answered("1", &permission()));
    }

    #[test]
    fn a_key_that_answers_nothing_is_not() {
        assert!(!question_answered("\x1b[B", &finished()));
    }

    /// Rule 1683: Claude Code 2.1.351's hint wraps in a narrow tab (measured 2026-12-17, tools/question-probe, 60
    /// columns, `tui: fullscreen`): "esc to" ends one row and "cancel" stands alone on the next. The question is still on
    /// screen, so a key typed there (a digit in the typed row) must not read as the box gone.
    #[test]
    fn a_wrapped_2_1_351_hint_is_still_a_question() {
        let typed_row = rows(&[
            "  Ask  Fruits ✔   Colour   Days   Submit",
            "",
            "  │ What is your favourite colour? Type it if it is not",
            "  │ listed.",
            "    1. Red",
            "       Warm.",
            "    2. Blue",
            "       Cool.",
            "  ❯ 3. t",
            "",
            "  enter to submit · ctrl+g to edit in Notepad · esc to",
            "  cancel",
        ]);
        assert!(looks_like_question(&typed_row));
        assert!(!question_answered("1", &typed_row));
        let multi_typed_row = rows(&[
            "    4. [ ] Mango",
            "           Tropical.",
            "  ❯ 5. [ ] Type something else",
            "       Next",
            "",
            "  enter to confirm · ctrl+g to edit in Notepad · esc to",
            "  cancel",
        ]);
        assert!(looks_like_question(&multi_typed_row));
        // The hint's words inside a line of conversation (not opening a row, not ending one) are not one, even with no
        // prompt box on the rows.
        assert!(!looks_like_question(&rows(&[
            "● The hint says enter to submit, and esc to",
            "  cancel the form.",
        ])));
        assert!(!looks_like_question(&rows(&[
            "● Press enter to submit · then esc to",
            "  cancel",
        ])));
    }

    /// Rule 1809: the typed-answer row is told by Claude's "ctrl+g to edit in" hint; an option row, a permission box
    /// and the hint quoted in conversation are not it.
    #[test]
    fn the_typed_answer_row_is_seen_by_its_edit_hint() {
        let typed = rows(&[
            "  │ What is your favourite colour?",
            "    1. Red",
            "  ❯ 2. Type something.",
            "",
            "  enter to submit · ctrl+g to edit in Notepad · esc to",
            "  cancel",
        ]);
        assert!(question_typed_row(&typed));
        let option = rows(&[
            "  │ What is your favourite colour?",
            "  ❯ 1. Red",
            "    2. Type something.",
            "",
            "  enter to select · ↑/↓ to navigate · esc to cancel",
        ]);
        assert!(looks_like_question(&option));
        assert!(!question_typed_row(&option));
        assert!(!question_typed_row(&a_box()));
        assert!(!question_typed_row(&rows(&[
            "● Press ctrl+g to edit in Notepad."
        ])));
        // A permission box under conversation that quotes the hint is still a permission box.
        let mut quoted = rows(&["● The footer says ctrl+g to edit in Notepad · esc to cancel"]);
        quoted.extend(a_box());
        assert!(looks_like_question(&quoted));
        assert!(!question_typed_row(&quoted));
        // An old typed-row footer higher up, a permission box at the bottom now.
        let mut old = typed.clone();
        old.extend(a_box());
        assert!(!question_typed_row(&old));
    }

    #[test]
    fn the_permission_box_is_seen_main_agents_and_a_subagents() {
        assert!(looks_like_question(&a_box()));
        assert!(looks_like_question(&g2_box()));
    }

    #[test]
    fn the_repaint_after_yes_is_not_a_question() {
        assert!(!looks_like_question(&a_after_yes()));
        assert!(!looks_like_question(&g2_after_yes()));
    }

    #[test]
    fn the_box_fits_the_16_rows() {
        assert!(a_box().len() <= 16);
        assert!(g2_box().len() <= 16);
    }

    /// Rule 1441: a permission prompt keeps its "Do you want to ...?" line; the question box, a finished turn and the
    /// repaint after the answer have none.
    #[test]
    fn the_permission_line_is_kept_only_while_the_prompt_shows() {
        assert_eq!(
            permission_line(&permission()).as_deref(),
            Some("Do you want to proceed?")
        );
        assert_eq!(
            permission_line(&a_box()).as_deref(),
            Some("Do you want to proceed?")
        );
        assert_eq!(permission_line(&question_box()), None);
        assert_eq!(permission_line(&finished()), None);
        assert_eq!(permission_line(&a_after_yes()), None);
    }

    /// Rule 1441: the rows reach into scrollback, so an older "Do you want to ...?" in the conversation never wins over
    /// the live prompt's own line; with the prompt box up nothing is asked at all.
    #[test]
    fn the_permission_line_is_the_last_one_and_never_with_the_prompt_box_up() {
        let mut quoted = rows(&["● The tool asked: Do you want to delete the cache?", ""]);
        quoted.extend(permission());
        assert_eq!(
            permission_line(&quoted).as_deref(),
            Some("Do you want to proceed?")
        );
        let mut talk = rows(&["● Do you want to try it? 1. Yes it works"]);
        talk.extend(finished());
        assert_eq!(permission_line(&talk), None);
    }

    /// Rule 1441: a prompt that asks in other words never borrows an older "Do you want to ...?" from the
    /// conversation, and a long line wrapped over two rows is read whole.
    #[test]
    fn the_permission_line_is_never_borrowed_and_a_wrapped_one_is_joined() {
        let mut other = rows(&[
            "● Earlier I asked: Do you want to delete the cache?",
            "",
            " Ready to code?",
            "",
            " Here is Claude's plan:",
            " Step one",
            " Step two",
            " Step three",
            "",
            " Would you like to proceed?",
        ]);
        other.extend(rows(&[
            " ❯ 1. Yes, and auto-accept edits",
            "   2. No, keep planning",
        ]));
        assert_eq!(permission_line(&other), None);
        let wrapped = rows(&[
            " Edit file",
            "",
            " Do you want to make this edit to",
            " C:\\Users\\me\\a\\very\\long\\path\\main.rs?",
            " ❯ 1. Yes",
            "   2. No",
        ]);
        assert_eq!(
            permission_line(&wrapped).as_deref(),
            Some("Do you want to make this edit to C:\\Users\\me\\a\\very\\long\\path\\main.rs?")
        );
        // The phrase inside the command is not the line.
        let in_command = rows(&[
            " Bash command",
            "",
            "   echo \"Do you want to deploy?\"",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
        ]);
        assert_eq!(
            permission_line(&in_command).as_deref(),
            Some("Do you want to proceed?")
        );
        let quote_over_other_words = rows(&[
            "   echo \"Do you want to deploy?\"",
            " Would you like to proceed?",
            " ❯ 1. Yes",
        ]);
        assert_eq!(permission_line(&quote_over_other_words), None);
    }

    #[test]
    fn the_account_mismatch_dialog_is_seen_without_a_prompt_box() {
        let api_key_dialog = rows(&[
            "  This session belongs to another account",
            "",
            "  Started as    another account",
            "  Using         API key (ANTHROPIC_API_KEY)",
            "",
            "  To go back, exit, turn the API key on or off (shell, settings, or /config in a new session), then resume.",
            "",
            "  ❯ Exit Claude Code",
            "    Copy to API key (ANTHROPIC_API_KEY) and continue",
            "",
            "  enter to confirm · n to exit",
        ]);
        assert!(account_mismatch_dialog(&api_key_dialog));
        let oauth_dialog = rows(&[
            "  This session belongs to another account",
            "  Started as    old@example.com",
            "  Using         new@example.com",
            "  ❯ Exit Claude Code",
            "    Continue this session as new@example.com",
            "    Continue, and don't ask again for old@example.com",
            "  enter to confirm · n to exit",
        ]);
        assert!(account_mismatch_dialog(&oauth_dialog));
        // Quoted inside a conversation above an open prompt box: not a live dialog.
        let mut quoted = api_key_dialog.clone();
        quoted.extend(rows(&[
            "────────────────────────────────────",
            "❯ ",
            "────────────────────────────────────",
        ]));
        assert!(!account_mismatch_dialog(&quoted));
        assert!(!account_mismatch_dialog(&finished()));
    }

    /// Rule 1623: the dialog is the last thing on the screen. Its words quoted above something else that has no prompt
    /// box (the transcript view, a picker) are conversation, and an old prompt box above a live dialog hides nothing.
    #[test]
    fn the_account_mismatch_dialog_is_the_bottom_of_the_screen() {
        let dialog = rows(&[
            "  This session belongs to another account",
            "  Started as    old@example.com",
            "    Exit Claude Code",
            "  ❯ Continue this session as new@example.com",
            "  enter to confirm · n to exit",
            "",
        ]);
        assert!(account_mismatch_dialog(&dialog));
        let with = |above: &[&str], below: &[&str]| {
            let mut r = rows(above);
            r.extend(dialog.clone());
            r.extend(rows(below));
            r
        };
        let rule = "────────────────────────────────────";
        assert!(account_mismatch_dialog(&with(&[rule, "❯ ", rule], &[])));
        for below in [
            &["  Showing detailed transcript · ctrl+o to toggle"][..],
            &[
                "  Select model",
                "  ❯ 1. Opus",
                "  enter to confirm · esc to cancel",
            ][..],
        ] {
            assert!(!account_mismatch_dialog(&with(&[], below)), "{below:?}");
        }
        // Words in a sentence are no dialog, even on the last row.
        assert!(!account_mismatch_dialog(&rows(&[
            "● It says This session belongs to another account, with Exit Claude Code",
            "  as a choice and the footer: enter to confirm · n to exit",
        ])));
    }
}
