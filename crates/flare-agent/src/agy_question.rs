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
/// The last option of every form, which agy adds.
static WRITE_IN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[> ] ([0-9]+)\. Write-in\.\.\.$").expect("WRITE_IN"));
/// The hint's opening: a narrow tab cuts off the rest. The second is the page where an own answer is typed.
static HINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^  (?:↑/↓ Navigate|enter Submit)\b").expect("HINT"));
/// Over the field for an own answer, which stands between the options and the hint.
const OWN_ANSWER: &str = "  Your answer:";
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
    let write_in = rows[..hint].iter().rposition(|r| WRITE_IN.is_match(r))?;
    if rows[write_in + 1..hint]
        .iter()
        .find(|r| !r.trim().is_empty())
        .is_some_and(|r| r != OWN_ANSWER)
    {
        return None;
    }
    // Up over the options, each number one less than the one under it, to the first.
    let mut first = write_in;
    let mut number: usize = WRITE_IN.captures(&rows[write_in])?[1].parse().ok()?;
    while number > 1 {
        first = first.checked_sub(1)?;
        if rows[first].trim().is_empty() {
            return None;
        }
        if let Some(c) = OPTION.captures(&rows[first]) {
            number -= 1;
            if c[1].parse() != Ok(number) {
                return None;
            }
        }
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
