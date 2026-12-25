//! Codex's `request_user_input` form, read off the screen (rule 1980).
//!
//! Codex shows the questions of one form one at a time, in the place of its prompt box, and its reports (OSC 7501) say
//! that it asks, never what. Recorded from codex-cli 0.180.0 (`flare-term/tests/fixtures/codex_box/question-*.raw`):
//!
//! ```text
//!   Question 2/3 (2 unanswered)
//!   When the installer finds the search service already running, which of these
//!   steps should it take?
//!
//!   › 1. Stop the service   It is started again after.
//!     2. None of the above  Optionally, add details in notes (tab)
//!
//!   › my own words
//!
//!   tab or esc to clear notes | enter to submit answer
//! ```
//!
//! The notes field shows only while it is open. The question may hold blank rows and a numbered list of its own, two
//! columns to the left of the options, so it is read from the bottom up: the hint, the notes, the options, then all rows
//! up to the header. A long list of options scrolls ("option 3/61" in the hint). A short tab has no room for the blank
//! rows, and one too short for the question shows it in pages ("· page 1/6" in the header).
//!
//! Sonara reads only the questions it is told of once it was told of one, and knows a question by its first 20 letters or
//! more. So a question of which only the start is sure (page 1, or rows of its own that look like options) reads as that
//! start, when it is long enough. A later page reads as nothing: its words are not the question's start.
//! The same goes for the page after the last question ("Submit with unanswered questions?"), an approval, the plan box, the rows
//! `request_user_input_async` leaves in the history, and anything else that does not fit: silence, never other words.

use crate::question_widget::ShownQuestion;
use regex::Regex;
use std::sync::LazyLock;

/// "  Question 2/3 (2 unanswered)". The count is gone once every question has an answer, and a narrow tab cuts it off.
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^  Question ([0-9]+)/([0-9]+)( .*)?$").expect("HEADER"));
/// What a header starts with, the one of a page of a question too ("page 1/4 · Q2/3" in a narrow tab).
static ANY_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^  (?:Question [0-9]+/[0-9]+|page [0-9]+/[0-9]+ · Q)").expect("ANY_HEADER")
});
/// The header of page 1 of a question: "  Question 2/3 (2 unanswered) · page 1/6 (alt+pgup/alt+pgdn)".
static FIRST_PAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(  Question .*?) · page 1/[0-9]+(?: \(.*)?$").expect("FIRST_PAGE")
});
/// The same in a narrow tab.
static FIRST_PAGE_NARROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^  page 1/[0-9]+ · Q([0-9]+/[0-9]+)$").expect("FIRST_PAGE_NARROW")
});
/// An option's first row, the mark on it or not.
static OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^  [› ] ([0-9]+)\. ").expect("OPTION"));
/// One part of the hint. The keys are the person's own to change, so only the words after them are known.
static TIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:option [0-9]+/[0-9]+|\S.* to (?:page|add notes|clear notes|submit answer|submit all|navigate questions|change question|interrupt))$",
    )
    .expect("TIP")
});
/// The mark on the chosen option, and at the start of the notes.
const MARK: &str = "  › ";
/// The rows an option wraps onto start further in than its number.
const OPTION_MORE: &str = "     ";

/// The fewest letters and digits of a question's start that Sonara knows it by (`match_text` in its rules.rs). Fewer
/// could only be taken for another question that has just these words.
const START_MIN: usize = 20;

/// The question Codex's form shows on these screen rows (top to bottom), or its start when only that is sure. None when
/// no form of it is the lowest thing on them.
pub fn extract_codex_question(rows: &[String]) -> Option<ShownQuestion> {
    let last = rows.iter().rposition(|r| !r.trim().is_empty())?;
    let hint = last + 1
        - rows[..=last]
            .iter()
            .rev()
            .take_while(|r| is_hint(r))
            .count();
    let tips: Vec<&str> = rows[hint..=last].iter().flat_map(|r| tips(r)).collect();
    if tips.is_empty() {
        return None;
    }
    // The notes, when their field has room to be drawn: typed words may look like an option. The chosen option above has
    // the same mark: with no other mark over it, the lowest one is the option's.
    let mut end = hint;
    if tips.iter().any(|t| t.ends_with(" to clear notes")) {
        let mark = rows[..hint].iter().rposition(|r| r.starts_with(MARK))?;
        let form = rows[..mark].iter().rev();
        let chosen = form
            .take_while(|r| !ANY_HEADER.is_match(r))
            .any(|r| r.starts_with(MARK) && OPTION.is_match(r));
        if chosen && rows[mark - 1].trim().is_empty() {
            end = mark;
        }
    }
    let scrolled = tips.iter().any(|t| t.starts_with("option "));
    let first = first_option(&rows[..end], scrolled)?;
    let header = rows[..first].iter().rposition(|r| ANY_HEADER.is_match(r))?;
    let words = &rows[header + 1..first];
    let paged = is_first_page(&rows[header]);
    let known = (paged || is_header(&rows[header]))
        && header.checked_sub(1).is_none_or(|a| rows[a].trim().is_empty())
        // Another header: the question's own words may be the lower one, or it is an older frame's.
        && !rows[..header].iter().any(|r| ANY_HEADER.is_match(r))
        && words
            .iter()
            .all(|r| r.trim().is_empty() || r.starts_with("  "));
    if !known {
        return None;
    }
    // From a row like an option on, the question's words and the form's own cannot be told apart.
    let sure = words
        .iter()
        .position(|r| OPTION.is_match(r) || is_hint(r))
        .unwrap_or(words.len());
    let text: Vec<&str> = words[..sure]
        .iter()
        .flat_map(|r| r.split_whitespace())
        .collect();
    let text = text.join(" ");
    let whole = !paged && sure == words.len();
    if !whole && text.chars().filter(|c| c.is_alphanumeric()).count() < START_MIN {
        return None;
    }
    ShownQuestion::checked_text(&text)
}

/// The parts of a row of the hint.
fn tips(row: &str) -> impl Iterator<Item = &str> {
    row.trim().split(" | ")
}

fn is_hint(row: &str) -> bool {
    row.starts_with("  ") && !row.starts_with("   ") && tips(row).all(|t| TIP.is_match(t))
}

/// The header of a whole question: nothing after the count, and numbers that fit.
fn is_header(row: &str) -> bool {
    let Some(c) = HEADER.captures(row) else {
        return false;
    };
    let (Ok(at), Ok(of)) = (c[1].parse::<usize>(), c[2].parse::<usize>()) else {
        return false;
    };
    at >= 1 && at <= of && c.get(3).is_none_or(|m| is_count(m.as_str(), of))
}

/// The header of the first page of a question.
fn is_first_page(row: &str) -> bool {
    FIRST_PAGE.captures(row).is_some_and(|c| is_header(&c[1]))
        || FIRST_PAGE_NARROW
            .captures(row)
            .is_some_and(|c| is_header(&format!("  Question {}", &c[1])))
}

/// " (2 unanswered)" or the start of it, with a number up to `of`.
fn is_count(count: &str, of: usize) -> bool {
    let Some(rest) = count.strip_prefix(" (") else {
        return false;
    };
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, words) = rest.split_at(digits);
    " unanswered)".starts_with(words) && number.parse().is_ok_and(|n: usize| n >= 1 && n <= of)
}

/// The row of the topmost option on `rows`, which end under the options: up from the lowest one, each number one less
/// than the one under it, to 1. A list that `scrolled` may start at a higher number, right under a blank row or, in a tab
/// too short for one, under the question.
fn first_option(rows: &[String], scrolled: bool) -> Option<usize> {
    let mut under: Option<usize> = None;
    for (i, row) in rows.iter().enumerate().rev() {
        if let Some(c) = OPTION.captures(row) {
            let number: usize = c[1].parse().ok()?;
            if number == 0 || under.is_some_and(|u| number != u - 1) {
                return None;
            }
            let above = rows.get(i.wrapping_sub(1)).map_or("", String::as_str);
            let top = !above.starts_with(OPTION_MORE) && !OPTION.is_match(above);
            if number == 1 || (scrolled && top) {
                return Some(i);
            }
            under = Some(number);
        } else if !row.trim().is_empty() && !row.starts_with(OPTION_MORE) {
            return None;
        }
    }
    None
}
