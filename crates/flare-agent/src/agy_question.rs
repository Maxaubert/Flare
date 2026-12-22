//! Antigravity's (agy) `ask_question` form, read off the screen (rule 1823).
//!
//! agy shows the questions of one form one at a time and its reports (OSC 7501) name the first one only, so the screen is
//! what says which question shows. Recorded from agy 1.6.1 (`flare-term/tests/fixtures/agy_box/question-*.raw`):
//!
//! ```text
//! Question
//! ────────────────────────────────
//!
//! Question 2/3: When the installer finds the search service already running,
//! which of these steps should it take?
//!
//! > 1. Stop the service
//!   2. Back up the index
//!   3. Write-in...
//!
//!   ↑/↓ Navigate · ← Back · → Next · enter Select · esc Skip
//! esc to cancel                            Gemini 3.1 Pro · low · ⚑ 1 needs you
//! ```
//!
//! The question may hold blank rows and a numbered list of its own, so it is read from the bottom up: the hint, the
//! options down to 1, then all rows up to the header. There is no review page. agy draws only the end of a form taller than
//! the screen, so that one reads as nothing. Anything that does not fit reads as no question: silence, never other words.

use crate::question_widget::ShownQuestion;
use regex::Regex;
use std::sync::LazyLock;

/// "Question 2/3: the words"; a narrow tab may put all the words on the next rows.
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Question ([0-9]+)/([0-9]+):(?: (.*))?$").expect("HEADER"));
/// The full-width rule under the form's title, and around the prompt box.
static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^─{20,}$").expect("RULE"));
/// An option's first row, the cursor on it or not. The rows it wraps onto start at the edge.
static OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[> ] ([0-9]+)\. ").expect("OPTION"));
/// The last option of every form, which agy adds. Once an own answer was given it shows a tick and those words instead,
/// cut short, which a narrow tab wraps.
static WRITE_IN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[> ] [0-9]+\. (?:Write-in\.\.\.$|✓ )").expect("WRITE_IN"));
/// The hint's opening: a narrow tab cuts off the rest. The second is the page where an own answer is typed.
static HINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^  (?:↑/↓ Navigate|enter Submit)\b").expect("HINT"));
/// Over the field for an own answer, which stands between the options and the hint.
const OWN_ANSWER: &str = "  Your answer:";
/// The opening of the hint on that page.
const OWN_HINT: &str = "  enter Submit";
/// The most rows of a status line under the hint. The person's own `statusLine` command may print any words there, over
/// more than one row (two were recorded).
const STATUS_ROWS: usize = 4;

/// The question agy's form shows on these screen rows (top to bottom), or None when no form of it is the lowest thing on
/// them.
pub fn extract_agy_question(rows: &[String]) -> Option<ShownQuestion> {
    let hint = rows.iter().rposition(|r| HINT.is_match(r))?;
    // Under the hint stands the status line only: no blank row in it, and no prompt box, which has rules.
    let last = rows.iter().rposition(|r| !r.trim().is_empty())?;
    let status = &rows[hint + 1..=last];
    if status.len() > STATUS_ROWS
        || status
            .iter()
            .any(|r| r.trim().is_empty() || RULE.is_match(r))
    {
        return None;
    }
    let end = if rows[hint].starts_with(OWN_HINT) {
        rows[..hint].iter().rposition(|r| r == OWN_ANSWER)?
    } else {
        hint
    };
    // Up over the options, the write-in first, each number one less than the one under it, to 1.
    let mut first = rows[..end].iter().rposition(|r| !r.trim().is_empty())?;
    let mut under: Option<usize> = None;
    loop {
        let row = &rows[first];
        if row.trim().is_empty() {
            return None;
        }
        if let Some(c) = OPTION.captures(row) {
            let number: usize = c[1].parse().ok()?;
            let fits = under.map_or_else(|| WRITE_IN.is_match(row), |u| number == u - 1);
            if !fits {
                return None;
            }
            if number <= 1 {
                break;
            }
            under = Some(number);
        }
        first = first.checked_sub(1)?;
    }
    let header = rows[..first].iter().rposition(|r| HEADER.is_match(r))?;
    let titled = header >= 3
        && rows[header - 1].trim().is_empty()
        && RULE.is_match(&rows[header - 2])
        && rows[header - 3] == "Question";
    let c = HEADER.captures(&rows[header])?;
    let (at, of): (usize, usize) = (c[1].parse().ok()?, c[2].parse().ok()?);
    let more = &rows[header + 1..first];
    // A hint in between: the header is an older frame's, and this form's own is out of reach.
    if !titled
        || at == 0
        || at > of
        || more.last().is_none_or(|r| !r.trim().is_empty())
        || more.iter().any(|r| HINT.is_match(r))
    {
        return None;
    }
    let words: Vec<&str> = c
        .get(3)
        .map_or("", |m| m.as_str())
        .split_whitespace()
        .chain(more.iter().flat_map(|r| r.split_whitespace()))
        .collect();
    ShownQuestion::checked_text(&words.join(" "))
}
