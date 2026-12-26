//! Claude Code's question widget, read off the screen (Task 6). Ported from Prism Terminal's
//! `questionWidget.ts` and `shared/questionShown.ts` (Sonara #323).
//!
//! Claude Code shows the questions of one AskUserQuestion one at a time and tells plugins nothing until
//! all are answered. The screen can: under the tab row stands the full text of the question showing, a long one
//! wrapped over lines that start with `│`. Two layouts, both measured:
//! - Claude Code 2.1.301 (`question_widget_screens.json`): the tab row `←  ☐ Colour  ☒ Size  ✔ Submit  →`, the hint
//!   "Enter to select ...", and after the last question "Review your answers".
//! - Claude Code 2.1.351 (`question_screens_measured.json`, measured 2026-12-17 with tools/question-probe): the tab row
//!   `  Ask  Fruits ✔   Colour   Days   Submit` straight under a full-width rule (an answered tab ends in `✔`), or
//!   `  Ask · Fruits` for a form of one question; a hint that changes with the cursor's row ("↑/↓ to navigate · ←/→ to
//!   switch · space to toggle · esc to cancel"); and a review with no heading: `Fruits:  Apple, Cherry` rows, then
//!   "1. Submit answers" and "2. Cancel".

use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

/// What the question widget shows: a question's text, or the review of the answers. Codex's form has a number too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShownQuestion {
    /// The question's text, trimmed.
    Text(String),
    /// Question `index` (0-based) of the `size` of its form. `text` is its words, the start of them, or empty when none on
    /// the screen are sure to be its start (rule 1980).
    Numbered {
        index: usize,
        size: usize,
        text: String,
    },
    /// The review of the answers after the last question.
    Review,
}

/// The longest question text accepted, in UTF-16 units (the same cap as the TS bridge).
const MAX_TEXT_UNITS: usize = 2000;

impl ShownQuestion {
    /// A question text checked the way the bridge checks it: the raw text at most 2000 UTF-16 units and
    /// non-blank once trimmed. Returns the trimmed text.
    pub fn checked_text(raw: &str) -> Option<ShownQuestion> {
        if raw.encode_utf16().count() > MAX_TEXT_UNITS {
            return None;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(ShownQuestion::Text(trimmed.to_string()))
        }
    }
}

/// The tab row of 2.1.301: the arrows around the tabs, the last one Submit.
static TAB_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*←.*✔\s*Submit\s*→\s*$").expect("TAB_ROW"));
/// The tab row of 2.1.351: "Ask", the tabs two or more spaces apart, Submit last.
static ASK_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,4}Ask {2,}\S.*\S {2,}Submit(?: ✔)?$").expect("ASK_ROW"));
/// The tab row of 2.1.351 for a form of one question: "Ask · Fruits".
static ASK_LONE_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,4}Ask · \S.*$").expect("ASK_LONE_ROW"));
/// The full-width rule straight above a 2.1.351 tab row.
static WIDGET_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^─{20,}$").expect("WIDGET_RULE"));
/// The rule Claude Code 2.1.353 draws with a named session's name at its right end (`──── my-session ─`): the top border
/// of the prompt box, and under a question's hint or a permission box's, where it is the last row. A long name leaves no
/// dashes before it (measured 2026-12-19).
static NAME_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^─* \S.* ─$").expect("NAME_RULE"));
/// The first row between the widget's rule and its tab row in plan mode: "Planning: <the plan's file>" (2.1.353).
static PLAN_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {1,4}Planning: \S").expect("PLAN_ROW"));
/// The most rows the plan's file wraps onto under its first.
const PLAN_WRAP_ROWS: usize = 4;
/// The first row of a 2.1.351 tab row that a narrow tab wraps (no "Submit" at its end), and a row it goes on with.
static ASK_ROW_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,4}Ask {2,}\S").expect("ASK_ROW_START"));
static ASK_ROW_MORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {3}\S").expect("ASK_ROW_MORE"));
/// The most rows a tab row wraps onto under its first (four tabs and Submit).
const TAB_WRAP_ROWS: usize = 4;
/// The row that stands for options a short tab leaves out: "↑ 3 more", "↓ 1 more".
pub(crate) static MORE_OPTIONS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*[↑↓] [0-9]+ more$").expect("MORE_OPTIONS"));
/// Two or more spaces: what parts the tabs of a 2.1.351 tab row.
static TAB_GAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" {2,}").expect("TAB_GAP"));
/// A review row of 2.1.351: `Fruits:  Apple, Cherry` (the tab's label, a colon, two or more spaces, the answer).
static REVIEW_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,4}(\S[^:]*?):( {2,})(\S.*?)\s*$").expect("REVIEW_ROW"));
/// The first option ends the question: `❯ 1. Red`, `  2. [ ] Linux`.
static OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:❯\s*)?[0-9]+\.\s").expect("OPTION"));
/// The widget's hint, its first row: "Enter to select ..." (2.1.301), or one of the openings 2.1.351 shows for the
/// cursor's row ("↑/↓ to navigate", "enter to confirm", "enter to submit", ...). It starts within four columns: an
/// option's description ("Enter to confirm a dialog."), indented deeper, is no hint.
static HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^ {0,4}(?:Enter to (?:select|confirm|submit)|↑/↓ to navigate|←/→ to switch|space to toggle)\b")
        .expect("HINT")
});
/// The review screen's heading.
static REVIEW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*Review your answers\s*$").expect("REVIEW"));

/// The hint's words, whitespace left out: from one of its openings to "esc to cancel", wrapped over rows or not.
static HINT_WHOLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:Entertoselect|Entertoconfirm|Entertosubmit|↑/↓tonavigate|←/→toswitch|spacetotoggle)\S*Esctocancel$")
        .expect("HINT_WHOLE")
});
/// The most rows the hint wraps onto under its first.
const HINT_WRAP_ROWS: usize = 2;

/// Which layout a tab row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabStyle {
    /// 2.1.301: `←  ☐ Colour  ☒ Size  ✔ Submit  →`.
    Arrows,
    /// 2.1.351: `  Ask  Fruits ✔   Colour   Submit`.
    Ask,
    /// 2.1.351, a form of one question: `  Ask · Fruits` (no Submit tab, no review).
    AskLone,
}

/// True when `row` is a rule of `width` columns with a session's name in it ([`NAME_RULE`]). The row holds one character
/// a cell, but for a wide character (two cells) and a joining one (none), so only a name with those may differ from
/// `width`, and by no more than it has of them.
pub(crate) fn is_name_rule(row: &str, width: usize) -> bool {
    let odd = row
        .chars()
        .filter(|c| !c.is_ascii() && !matches!(c, '─' | '…'))
        .count();
    NAME_RULE.is_match(row) && row.chars().count().abs_diff(width) <= odd
}

/// The full-width rule the widget at tab row `i` hangs under: the row above it, or in plan mode the one above the plan's
/// own rows ("Planning: <file>", wrapped, and a blank row).
fn widget_rule(rows: &[String], i: usize) -> Option<usize> {
    let above = i.checked_sub(1)?;
    if WIDGET_RULE.is_match(&rows[above]) {
        return Some(above);
    }
    if !rows[above].trim().is_empty() {
        return None;
    }
    let rule = (above.saturating_sub(PLAN_WRAP_ROWS + 2)..above)
        .rev()
        .find(|r| WIDGET_RULE.is_match(&rows[*r]))?;
    let plan = &rows[rule + 1..above];
    (PLAN_ROW.is_match(plan.first()?)
        && plan
            .iter()
            .all(|r| r.starts_with(' ') && !r.trim().is_empty()))
    .then_some(rule)
}

/// The rows with the live widget's tab row in one piece: a narrow tab wraps a 2.1.351 tab row between its tabs, onto
/// rows that start with the gap. Joined only when it is the last tab row, under the widget's rule, ends with "Submit"
/// and has a blank row under it; otherwise the rows come back as they are.
pub(crate) fn with_whole_tab_row(rows: &[String]) -> Cow<'_, [String]> {
    let whole = || -> Option<Vec<String>> {
        let at = rows.iter().rposition(|r| ASK_ROW_START.is_match(r))?;
        if tab_row(rows).is_some_and(|(t, _)| t >= at) {
            return None;
        }
        widget_rule(rows, at)?;
        let more = rows[at + 1..]
            .iter()
            .take_while(|r| ASK_ROW_MORE.is_match(r))
            .count();
        let end = at + more;
        if more == 0 || more > TAB_WRAP_ROWS || !rows.get(end + 1)?.trim().is_empty() {
            return None;
        }
        let row = rows[at..=end].concat();
        if !ASK_ROW.is_match(&row) {
            return None;
        }
        let mut out = rows[..at].to_vec();
        out.push(row);
        out.extend_from_slice(&rows[end + 1..]);
        Some(out)
    };
    whole().map_or(Cow::Borrowed(rows), Cow::Owned)
}

/// The style of the tab row at `i`, or None when row `i` is not one. A 2.1.351 tab row counts only under the full-width
/// rule the widget draws ([`widget_rule`]).
fn tab_style(rows: &[String], i: usize) -> Option<TabStyle> {
    let r = rows.get(i)?;
    if TAB_ROW.is_match(r) {
        return Some(TabStyle::Arrows);
    }
    if widget_rule(rows, i).is_none() {
        None
    } else if ASK_ROW.is_match(r) {
        Some(TabStyle::Ask)
    } else if ASK_LONE_ROW.is_match(r) {
        Some(TabStyle::AskLone)
    } else {
        None
    }
}

/// The LAST tab row on these rows (the live widget: a resize can leave a stale frame above) and its style.
pub(crate) fn tab_row(rows: &[String]) -> Option<(usize, TabStyle)> {
    (0..rows.len())
        .rev()
        .find_map(|i| tab_style(rows, i).map(|s| (i, s)))
}

/// The tabs of a tab row, Submit left out: each label and whether its question has an answer (`☒` in 2.1.301, a
/// trailing `✔` in 2.1.351). None when the row has no tab, or a tab without words.
pub(crate) fn tab_labels(row: &str, style: TabStyle) -> Option<Vec<(String, bool)>> {
    let tidy = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let out: Vec<(String, bool)> = match style {
        TabStyle::Arrows => {
            let inner = row.trim().trim_start_matches('←').trim_end_matches('→');
            let mut tabs: Vec<(char, String)> = Vec::new();
            for c in inner.chars() {
                if matches!(c, '☐' | '☒' | '✔' | '☑') {
                    tabs.push((c, String::new()));
                } else if let Some((_, l)) = tabs.last_mut() {
                    l.push(c);
                }
            }
            let (last, rest) = tabs.split_last()?;
            if last.0 != '✔' || tidy(&last.1).to_lowercase() != "submit" {
                return None;
            }
            rest.iter()
                .map(|(m, l)| (tidy(l), *m == '☒' || *m == '☑'))
                .collect()
        }
        TabStyle::Ask | TabStyle::AskLone => {
            let rest = row.trim().strip_prefix("Ask")?;
            let parts: Vec<&str> = if style == TabStyle::AskLone {
                vec![rest.strip_prefix(" · ")?]
            } else {
                let mut p: Vec<&str> = TAB_GAP.split(rest.trim()).collect();
                let last = p.pop()?;
                if last.trim_end_matches(" ✔").trim() != "Submit" {
                    return None;
                }
                p
            };
            parts
                .iter()
                .map(|p| match p.trim().strip_suffix('✔') {
                    Some(l) => (tidy(l), true),
                    None => (tidy(p), false),
                })
                .collect()
        }
    };
    (!out.is_empty() && out.iter().all(|(l, _)| !l.is_empty())).then_some(out)
}

/// The rows of a 2.1.351 review under the tab row `tab`: each tab's label and its answer (a long answer wrapped onto the
/// rows under it is joined), read only when the rows are exactly that: label rows for the tab row's labels, in order,
/// then the numbered "Submit answers" and "Cancel" and the hint, the widget the lowest thing on the rows. None
/// otherwise.
pub(crate) fn ask_review(rows: &[String], tab: usize) -> Option<Vec<(String, String)>> {
    let (_, style) = tab_row(rows).filter(|(t, _)| *t == tab)?;
    if style != TabStyle::Ask {
        return None;
    }
    let labels = tab_labels(&rows[tab], style)?;
    let hint = lowest_hint(rows, tab)?;
    let block = &rows[tab + 1..hint];
    let first = block.iter().position(|r| OPTION.is_match(r))?;
    let options: Vec<String> = block[first..]
        .iter()
        .filter(|r| !r.trim().is_empty())
        .map(|r| r.trim().trim_start_matches('❯').trim().to_string())
        .collect();
    if options != ["1. Submit answers", "2. Cancel"] {
        return None;
    }
    let mut answers: Vec<(String, String)> = Vec::new();
    let mut indent = 0;
    for r in block[..first].iter().filter(|r| !r.trim().is_empty()) {
        if let Some(c) = REVIEW_ROW.captures(r)
            && labels.iter().any(|(l, _)| *l == c[1])
        {
            indent = c.get(3).map_or(0, |m| r[..m.start()].chars().count());
            answers.push((c[1].to_string(), c[3].to_string()));
        } else if let Some((_, a)) = answers.last_mut()
            && r.len() - r.trim_start().len() == indent
        {
            a.push(' ');
            a.push_str(r.trim());
        } else {
            return None;
        }
    }
    let in_order =
        answers.len() == labels.len() && answers.iter().zip(&labels).all(|((a, _), (l, _))| a == l);
    in_order.then_some(answers)
}

/// The row of the question widget's hint ("Enter to select ...") under the tab row `tab`, only when the widget is the
/// lowest thing on the rows (rule 1507): under the hint stand only the rest of its own words, wrapped (at most
/// [`HINT_WRAP_ROWS`] rows, ending "Esc to cancel"), and blank rows. Anything else under it (a permission box Claude
/// asks after printing rows that look like a form, any other output) and there is no question to answer here. The one
/// exception is the last row of a named session (rule 1795): the rule with its name ([`is_name_rule`]), exactly as wide
/// as the widget's own.
pub(crate) fn lowest_hint(rows: &[String], tab: usize) -> Option<usize> {
    let hint = tab + rows.get(tab..)?.iter().position(|r| HINT.is_match(r))?;
    let mut last = rows.iter().rposition(|r| !r.trim().is_empty())?;
    if let Some((t, TabStyle::Ask | TabStyle::AskLone)) = tab_row(rows)
        && t == tab
        && let Some(rule) = widget_rule(rows, tab)
        && is_name_rule(&rows[last], rows[rule].chars().count())
    {
        last = rows[..last].iter().rposition(|r| !r.trim().is_empty())?;
    }
    if last < hint || last - hint > HINT_WRAP_ROWS {
        return None;
    }
    let tail = &rows[hint..=last];
    if tail.iter().any(|r| {
        r.trim().is_empty()
            || OPTION.is_match(r)
            || TAB_ROW.is_match(r)
            || ASK_ROW.is_match(r)
            || ASK_LONE_ROW.is_match(r)
    }) {
        return None;
    }
    let words: String = tail
        .iter()
        .flat_map(|r| r.chars())
        .filter(|c| !c.is_whitespace())
        .collect();
    HINT_WHOLE.is_match(&words).then_some(hint)
}

/// The question the widget shows on these screen rows (top to bottom), or None when no question widget
/// is on them. The LAST tab row is the live widget: a resize can leave a stale frame of it above. A question counts
/// only while the widget is the lowest thing on the rows ([`lowest_hint`]).
pub fn extract_question(rows: &[String]) -> Option<ShownQuestion> {
    let rows = &*with_whole_tab_row(rows);
    let (tab, style) = tab_row(rows)?;
    let rest = &rows[tab + 1..];
    if style == TabStyle::Arrows && rest.iter().any(|r| REVIEW.is_match(r)) {
        return Some(ShownQuestion::Review);
    }
    if ask_review(rows, tab).is_some() {
        return Some(ShownQuestion::Review);
    }
    lowest_hint(rows, tab)?;
    let mut lines: Vec<String> = Vec::new();
    for row in rest {
        // "↑ 3 more" stands in for the options scrolled out above: it is no part of the question.
        if OPTION.is_match(row) || MORE_OPTIONS.is_match(row) {
            break;
        }
        let stripped = strip_frame(row);
        if !stripped.is_empty() {
            lines.push(stripped);
        }
    }
    let text = lines
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        None
    } else {
        Some(ShownQuestion::Text(text))
    }
}

/// The longest row shape written to the diagnostics log (characters).
const SHAPE_MAX: usize = 60;
/// The most row shapes one diagnostics line holds.
const SHAPE_ROWS: usize = 6;

/// The characters a row's shape keeps: the ones Claude Code draws its screens with, and plain punctuation of a sentence.
fn kept_in_shape(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{257f}' | '←'..='↓' | ' ' | '.' | ',' | ':' | '?' | '(' | ')' | '[' | ']' | '-' | '+' | '/')
        || "❯☐☒☑✔●○·…⏵⏸▎⎿".contains(c)
}

/// A row's shape for the diagnostics log: a run of letters becomes `a`, a run of digits `9`, a run of more than three
/// of one other character `c(n)` (a full-width rule is `─(150)`, so a stray glyph at its end still shows). Of the other
/// characters only the ones of Claude's own screen and plain punctuation stay ([`kept_in_shape`]); any other (an emoji
/// of a session's name, the signs of a password) is `*`. Trimmed and cut to [`SHAPE_MAX`] characters.
pub fn row_shape(row: &str) -> String {
    let mut runs: Vec<(char, usize)> = Vec::new();
    for c in row.trim().chars() {
        let m = if c.is_alphabetic() {
            'a'
        } else if c.is_numeric() {
            '9'
        } else if kept_in_shape(c) {
            c
        } else {
            '*'
        };
        match runs.last_mut() {
            Some((p, n)) if *p == m => *n += 1,
            _ => runs.push((m, 1)),
        }
    }
    let mut out = String::new();
    for (c, n) in runs {
        if matches!(c, 'a' | '9') || n == 1 {
            out.push(c);
        } else if n <= 3 {
            out.extend(std::iter::repeat_n(c, n));
        } else {
            out.push_str(&format!("{c}({n})"));
        }
    }
    out.chars().take(SHAPE_MAX).collect()
}

/// Why [`extract_question`] reads no question on these rows, for the diagnostics log: where the tab row, the hint and
/// the last non-blank row are, and the shapes ([`row_shape`]) of the rows under the hint (or the last rows when there
/// is no tab row or no hint). Row shapes only, never words.
pub fn unread_shape(rows: &[String]) -> (String, Vec<String>) {
    let rows = &*with_whole_tab_row(rows);
    let Some(last) = rows.iter().rposition(|r| !r.trim().is_empty()) else {
        return (format!("{} rows, all blank", rows.len()), Vec::new());
    };
    let shapes = |from: usize| -> Vec<String> {
        let mut v: Vec<String> = rows[from.min(last + 1)..=last]
            .iter()
            .filter(|r| !r.trim().is_empty())
            .map(|r| row_shape(r))
            .collect();
        let cut = v.len().saturating_sub(SHAPE_ROWS);
        v.drain(..cut);
        v
    };
    let Some((tab, style)) = tab_row(rows) else {
        // A row that would be a tab row but for the rule above it: where it is, and the row above's shape.
        let unruled = rows
            .iter()
            .rposition(|r| TAB_ROW.is_match(r) || ASK_ROW.is_match(r) || ASK_LONE_ROW.is_match(r));
        let why = match unruled {
            Some(i) => format!(
                "no tab row; a tab row's words at {i} under [{}]; {} rows, last non-blank {last}",
                i.checked_sub(1)
                    .map_or(String::new(), |p| row_shape(&rows[p])),
                rows.len()
            ),
            None => format!("no tab row; {} rows, last non-blank {last}", rows.len()),
        };
        return (why, shapes(0));
    };
    match rows[tab..].iter().position(|r| HINT.is_match(r)) {
        None => (
            format!(
                "tab row {tab} ({style:?}), no hint under it; {} rows, last non-blank {last}",
                rows.len()
            ),
            shapes(tab),
        ),
        Some(h) => (
            format!(
                "tab row {tab} ({style:?}), hint {}; {} rows, last non-blank {last}",
                tab + h,
                rows.len()
            ),
            shapes(tab + h + 1),
        ),
    }
}

/// A row with its leading `│` frame (and one space after it) removed, and trimmed.
fn strip_frame(row: &str) -> String {
    let trimmed_start = row.trim_start();
    let inner = match trimmed_start.strip_prefix('│') {
        Some(after) => after.strip_prefix(char::is_whitespace).unwrap_or(after),
        None => row,
    };
    inner.trim().to_string()
}

fn letters(s: &str) -> String {
    s.split_whitespace().collect()
}

/// The same words, wherever a long one was broken.
pub fn same_but_blanks(a: &str, b: &str) -> bool {
    letters(a) == letters(b)
}

/// Two extracts, `a` read after `b`, are the same question, or both the review. Both absent counts as the same. Blanks do not count: an agent
/// breaks a long word where the row ends, so a tab of another width reads with a blank at another place (rule 1980). Of a
/// numbered one a part is the same question: no words (a later page), or one the start of the other.
pub fn same_question(a: Option<&ShownQuestion>, b: Option<&ShownQuestion>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(ShownQuestion::Review), Some(ShownQuestion::Review)) => true,
        (Some(ShownQuestion::Text(x)), Some(ShownQuestion::Text(y))) => same_but_blanks(x, y),
        (
            Some(ShownQuestion::Numbered { index, size, text }),
            Some(ShownQuestion::Numbered {
                index: i,
                size: n,
                text: before,
            }),
        ) => {
            let (now, before) = (letters(text), letters(before));
            (index, size) == (i, n)
                && (now.is_empty()
                    || (!before.is_empty()
                        && (now.starts_with(&before) || before.starts_with(&now))))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A named screen from the fixture the PT source measured (`question_widget_screens.json`).
    fn at(name: &str) -> Vec<String> {
        let all: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/question_widget_screens.json"
        ))
        .expect("fixture parses");
        all[name]
            .as_array()
            .expect("fixture key is an array")
            .iter()
            .map(|v| v.as_str().expect("row is a string").to_string())
            .collect()
    }

    fn text(s: &str) -> Option<ShownQuestion> {
        Some(ShownQuestion::Text(s.to_string()))
    }

    #[test]
    fn reads_the_question_under_the_tab_row() {
        assert_eq!(
            extract_question(&at("run2-01-question-1")),
            text("Pick a colour?")
        );
        assert_eq!(extract_question(&at("run2-02-right")), text("Pick a size?"));
    }

    #[test]
    fn moves_on_when_an_answer_moves_the_widget_on() {
        assert_eq!(
            extract_question(&at("run2-07-enter-answer")),
            text("Pick a shape?")
        );
    }

    #[test]
    fn joins_a_wrapped_question_with_single_spaces() {
        assert_eq!(
            extract_question(&at("run3-01-question-1")),
            text(
                "When the installer finds the search service already running from an earlier version, should it stop the service, replace its files and start it again, or leave the running copy alone until the next reboot?"
            )
        );
    }

    #[test]
    fn reads_a_multi_select_question_ticked_or_not() {
        assert_eq!(
            extract_question(&at("run3-02-right")),
            text("Which platforms should the build cover?")
        );
        assert_eq!(
            extract_question(&at("run3-03-space-on-windows")),
            text("Which platforms should the build cover?")
        );
    }

    #[test]
    fn keeps_the_question_while_an_answer_is_typed() {
        assert_eq!(
            extract_question(&at("run3-07-type")),
            text("Name the release?")
        );
    }

    #[test]
    fn reports_the_review_of_the_answers() {
        assert_eq!(
            extract_question(&at("run2-08-enter-answer")),
            Some(ShownQuestion::Review)
        );
    }

    #[test]
    fn reads_the_last_widget_frame_when_a_stale_one_stands_above_it() {
        let mut both = at("run2-01-question-1");
        both.extend(at("run2-02-right"));
        assert_eq!(extract_question(&both), text("Pick a size?"));
    }

    #[test]
    fn is_none_without_the_widget() {
        let plain = vec![
            "PS C:\\> claude".to_string(),
            String::new(),
            "Some reply text.".to_string(),
        ];
        assert_eq!(extract_question(&plain), None);
        assert_eq!(extract_question(&[]), None);
    }

    #[test]
    fn a_shown_question_is_checked() {
        assert_eq!(ShownQuestion::checked_text("  hi  "), text("hi"));
        assert_eq!(ShownQuestion::checked_text("   "), None);
        assert_eq!(ShownQuestion::checked_text(&"a".repeat(2001)), None);
        assert_eq!(
            ShownQuestion::checked_text(&"a".repeat(2000)),
            text(&"a".repeat(2000))
        );
    }

    #[test]
    fn a_row_shape_keeps_no_words() {
        assert_eq!(
            row_shape("  ⏵⏵ auto mode on (shift+tab to cycle) 12 · x"),
            "⏵⏵ a a a (a+a a a) 9 · a"
        );
        assert_eq!(row_shape(&format!("{}┐", "─".repeat(150))), "─(150)┐");
        assert_eq!(row_shape("a -- b ...."), "a -- a .(4)");
        // Signs and emoji are content too (a password, a session's name): they leave no trace but a star.
        assert_eq!(row_shape("token: P@ss!w0rd#$% 🚀✨"), "a: a*a*a9a*** **");
        assert_eq!(row_shape("e\u{301}"), "a*");
    }

    #[test]
    fn unread_shape_says_where_the_widget_stops_and_what_is_under_it() {
        let mut rows = at("run2-01-question-1");
        assert_eq!(extract_question(&rows), text("Pick a colour?"));
        rows.push("Secret words of a status line 42".to_string());
        assert_eq!(extract_question(&rows), None);
        let (why, under) = unread_shape(&rows);
        assert!(why.contains("tab row") && why.contains("hint"), "{why}");
        assert_eq!(under, vec!["a a a a a a 9".to_string()]);
        let (why, _) = unread_shape(&["plain".to_string()]);
        assert_eq!(why, "no tab row; 1 rows, last non-blank 0");
        let unruled = vec![
            format!("{}x", "─".repeat(30)),
            "  Ask  Fruits   Colour   Submit".to_string(),
        ];
        let (why, _) = unread_shape(&unruled);
        assert!(why.contains("tab row's words at 1 under [─(30)a]"), "{why}");
        assert!(unread_shape(&[]).0.contains("all blank"));
    }

    /// Rule 1795: the named rule is as wide as the widget's; only wide or joining characters may make it differ.
    #[test]
    fn a_name_rule_is_as_wide_as_the_widget() {
        let named = |dashes: usize, name: &str| format!("{} {name} ─", "─".repeat(dashes));
        assert!(is_name_rule(&named(77, "my-session"), 90));
        assert!(!is_name_rule(&named(76, "my-session"), 90));
        // Measured at 60 columns: two wide characters and an emoji.
        let wide = named(42, "名前 🚀 (x) ─ y");
        assert!(is_name_rule(&wide, 60));
        assert!(!is_name_rule(&wide, 70));
        assert!(!is_name_rule(&"─".repeat(90), 90));
        assert!(!is_name_rule("plain words", 11));
    }

    #[test]
    fn same_question_compares_texts_and_reviews() {
        let a = ShownQuestion::Text("x".into());
        let b = ShownQuestion::Text("x".into());
        assert!(same_question(None, None));
        assert!(!same_question(Some(&a), None));
        assert!(same_question(Some(&a), Some(&b)));
        assert!(same_question(
            Some(&ShownQuestion::Review),
            Some(&ShownQuestion::Review)
        ));
        assert!(!same_question(Some(&ShownQuestion::Review), Some(&a)));
    }

    /// Rule 1980: a page of a question, or its start, is the same question; the number alone does not make it one.
    #[test]
    fn a_numbered_question_is_the_same_by_its_number_and_the_start_of_its_words() {
        let same = |now: (usize, &str), before: (usize, &str)| {
            let q = |(index, text): (usize, &str)| ShownQuestion::Numbered {
                index,
                size: 3,
                text: text.into(),
            };
            same_question(Some(&q(now)), Some(&q(before)))
        };
        assert!(same((0, "Which soup, and why?"), (0, "Which so up,")));
        assert!(same((0, "Which soup,"), (0, "Which soup, and why?")));
        assert!(same((0, ""), (0, "Which soup?")), "a later page");
        assert!(same((0, ""), (0, "")));
        assert!(!same((0, "Which soup?"), (0, "")), "its words are news");
        assert!(!same((1, "Which soup?"), (0, "Which soup?")));
        assert!(!same((1, ""), (0, "")));
        assert!(!same((0, "Which bowl?"), (0, "Which soup?")), "a new form");
    }
}
