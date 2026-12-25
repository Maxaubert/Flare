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
//! Sonara reads only the questions it is told of once it was told of one. It knows a question by its number in the header,
//! and before 0.40.0 by its first 20 letters or more. So a question of which only the start is sure (page 1, or rows of its
//! own that look like the form's) reads as its number and that start, and without a start that is long enough, or on a
//! later page, as its number and no words.
//! The page after the last question ("Submit with unanswered questions?"), an approval, the plan box, the rows
//! `request_user_input_async` leaves in the history, and anything else that does not fit read as nothing: silence, never
//! other words.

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
/// The header of a page of a question: "  Question 2/3 (2 unanswered) · page 1/6 (alt+pgup/alt+pgdn)".
static PAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(  Question .*?) · page ([0-9]+)/([0-9]+)(?: \(.*)?$").expect("PAGE")
});
/// The same in a narrow tab: "  page 1/6 · Q2/3".
static PAGE_NARROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^  page ([0-9]+)/([0-9]+) · Q([0-9]+/[0-9]+)$").expect("PAGE_NARROW")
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

/// The fewest letters and digits of a question's start that a Sonara older than 0.40.0 knows it by (`match_text` in its
/// rules.rs). It could only take fewer for another question that has just these words.
const START_MIN: usize = 20;

/// The question Codex's form shows on these screen rows (top to bottom): its number, and its words or what is sure of them.
/// None when no form of it is the lowest thing on them.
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
    // A blank row is over the header, always. A row like it right under it is the question's own.
    let header = (0..first).rfind(|&i| {
        ANY_HEADER.is_match(&rows[i]) && i.checked_sub(1).is_none_or(|a| rows[a].trim().is_empty())
    })?;
    let words = &rows[header + 1..first];
    let (index, size, page) = number(&rows[header])?;
    // Another header: the question's own words may be the lower one, or it is an older frame's.
    let known = !rows[..header].iter().any(|r| ANY_HEADER.is_match(r))
        && words
            .iter()
            .all(|r| r.trim().is_empty() || r.starts_with("  "));
    if !known {
        return None;
    }
    // From a row like one of the form's on, the question's words and the form's own cannot be told apart.
    let sure = words
        .iter()
        .position(|r| OPTION.is_match(r) || is_hint(r) || ANY_HEADER.is_match(r))
        .unwrap_or(words.len());
    let text: Vec<&str> = words[..sure]
        .iter()
        .flat_map(|r| r.split_whitespace())
        .collect();
    let text = text.join(" ");
    let whole = page.is_none() && sure == words.len();
    if whole && text.is_empty() {
        return None;
    }
    let start = page.is_none_or(|p| p == 1)
        && text.chars().filter(|c| c.is_alphanumeric()).count() >= START_MIN;
    let text = match ShownQuestion::checked_text(&text) {
        Some(ShownQuestion::Text(t)) if whole || start => t,
        _ => String::new(),
    };
    Some(ShownQuestion::Numbered { index, size, text })
}

/// The parts of a row of the hint.
fn tips(row: &str) -> impl Iterator<Item = &str> {
    row.trim().split(" | ")
}

fn is_hint(row: &str) -> bool {
    row.starts_with("  ") && !row.starts_with("   ") && tips(row).all(|t| TIP.is_match(t))
}

/// What a header says: the question's number (0-based), how many there are, and the page (from 1) when it is shown in
/// pages. None when anything else stands in it or its numbers do not fit.
fn number(header: &str) -> Option<(usize, usize, Option<usize>)> {
    if let Some(c) = PAGE.captures(header) {
        let (index, size) = whole_number(&c[1])?;
        return Some((index, size, Some(in_order(&c[2], &c[3])?)));
    }
    if let Some(c) = PAGE_NARROW.captures(header) {
        let (index, size) = whole_number(&format!("  Question {}", &c[3]))?;
        return Some((index, size, Some(in_order(&c[1], &c[2])?)));
    }
    let (index, size) = whole_number(header)?;
    Some((index, size, None))
}

/// The same of a header without a page.
fn whole_number(header: &str) -> Option<(usize, usize)> {
    let c = HEADER.captures(header)?;
    let at = in_order(&c[1], &c[2])?;
    let of = c[2].parse().ok()?;
    c.get(3)
        .is_none_or(|m| is_count(m.as_str(), of))
        .then_some((at - 1, of))
}

/// `at` of "at/of", from 1 to `of`.
fn in_order(at: &str, of: &str) -> Option<usize> {
    let (at, of) = (at.parse().ok()?, of.parse().ok()?);
    (1..=of).contains(&at).then_some(at)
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
