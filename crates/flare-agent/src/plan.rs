//! Claude's plan at the end of plan mode (issue #498): its steps from the text its hook hands over, and the question
//! "Would you like to proceed?" on the live rows with the keys that answer it.
//!
//! Measured with Claude Code 2.1.358 (2026-12-27). The hook's `tool_input` of `ExitPlanMode` has the whole plan as
//! Markdown (`plan`). The question has three answers: "Yes, and use auto mode", "Yes, manually approve edits" and "Tell
//! Claude what to change". On the last one words can be typed, and Shift+Tab then approves the plan with those words:
//! Claude starts at once and follows them. Enter there sends them as a wish for another plan.
//!
//! What may be pressed is decided from the words on screen, never from a number alone. Rows that say anything else give
//! nothing, and nothing is pressed.

use regex::Regex;
use std::sync::LazyLock;

/// The most steps, and the longest one (characters). A plan with more is not shown: a cut one must not be approved.
pub const STEPS_MAX: usize = 60;
pub const STEP_MAX: usize = 2000;

static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").expect("HEADING"));
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)([0-9]{1,3})([.)]\s+)(\S.*)$").expect("ITEM"));
/// A heading that is a step itself: `### 1. Read the rows`, `### Step 2: Draw`.
static STEP_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:step\s+)?([0-9]{1,3})\s*[.):\-–]\s*(\S.*)$").expect("STEP_HEADING")
});
/// Any line that could be read as a numbered step, however it is written.
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\s>#*+_-]*(?:step\s*)?[0-9]+\s*[.):\-–]").expect("NUMBERED")
});
static STEPS_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(steps?|plan|changes|implementation|approach|tasks?)\b").expect("STEPS_WORD")
});
static ASKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*Would you like to proceed\?\s*$").expect("ASKS"));
/// The row under the question, its wrapped parts joined.
static FOOTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ctrl\+g to edit in [^❯?]* esc to cancel$").expect("FOOTER"));
/// The rows a narrow window may break it into.
const FOOTER_ROWS: usize = 6;
static CHOICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(❯\s*)?([0-9])\.\s+(\S.*?)\s*$").expect("CHOICE"));

/// A plan as Flare lists it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    /// The first heading, without its mark; empty when it has none.
    pub title: String,
    /// The steps in order, each on one line with the Markdown marks taken off. Empty when the plan has no list
    /// of steps, or one that cannot be named by number or shown whole.
    pub steps: Vec<String>,
}

impl Plan {
    /// The same plan with each text as `clean` gives it. A step with nothing left would shift the numbers after it, so
    /// then there are no steps.
    pub fn map(self, clean: impl Fn(&str) -> String) -> Plan {
        let mut steps: Vec<String> = self.steps.iter().map(|s| clean(s)).collect();
        if steps.iter().any(String::is_empty) {
            steps.clear();
        }
        Plan {
            title: clean(&self.title),
            steps,
        }
    }
}

/// A line's words without the marks of bold, code and links.
fn plain(s: &str) -> String {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\([^)]*\)").expect("LINK"));
    let s = LINK.replace_all(s, "$1");
    let s = s.replace("**", "").replace("__", "").replace('`', "");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One numbered list found in the text: under which heading, how far in, and its steps with their own numbers.
struct Run {
    under_steps: bool,
    indent: usize,
    /// Where the last step's words begin: a list that far in is that step's own.
    words_at: usize,
    steps: Vec<(usize, String)>,
}

/// A code fence as Markdown reads one: its character and how many, at the start of a line.
fn fence_mark(line: &str) -> Option<(char, usize, &str)> {
    let s = line.trim_start();
    let c = s.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = s.chars().take_while(|x| *x == c).count();
    (n >= 3).then(|| (c, n, s[n..].trim()))
}

/// Reads a plan's text. The steps are the one numbered list under a heading that says so ("Steps"), else the only
/// numbered list, else the numbered headings.
///
/// Flare names a step to Claude by its number, so there are no steps at all (the plan stays in the terminal) unless
/// that number is certain: one list that can be meant, numbered 1, 2, 3 by Claude itself, and shown whole.
pub fn read_plan(text: &str) -> Plan {
    let mut title = String::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut headings: Vec<(usize, String)> = Vec::new();
    let mut under_steps = false;
    // A list goes on over blank lines and its own indented lines, and ends at the next text at the margin.
    let mut open = false;
    let mut fence: Option<(char, usize)> = None;
    // Something here may read otherwise in Claude's eyes: no steps then.
    let mut unsure = text.contains("<!--");
    let mut blank = false;
    // The lines now belong to a point or a list under the step, not to its own words.
    let mut detail = false;
    // A numbered list under the step has begun.
    let mut nested = false;
    for line in text.lines() {
        let line = &line.replace('\t', "    ");
        let mark = fence_mark(line);
        if let Some((c, n)) = fence {
            // Only the same mark, as long or longer and alone on its line, ends it.
            if mark.is_some_and(|m| m.0 == c && m.1 >= n && m.2.is_empty()) {
                fence = None;
            }
            // Where a block ends depends on fine rules. A numbered line in it could be a step Flare would hide.
            unsure |= NUMBERED.is_match(line);
            continue;
        }
        if let Some((c, n, info)) = mark
            && !(c == '`' && info.contains('`'))
        {
            fence = Some((c, n));
            continue;
        }
        if line.trim().is_empty() {
            blank = true;
            continue;
        }
        if let Some(c) = HEADING.captures(line) {
            let words = plain(&c[2]);
            if title.is_empty() && headings.is_empty() && runs.is_empty() {
                title.clone_from(&words);
            }
            under_steps = STEPS_WORD.is_match(&words);
            if let Some(s) = STEP_HEADING.captures(&words) {
                headings.push((s[1].parse().unwrap_or(0), s[2].to_string()));
                // A list under it is that step's detail.
                under_steps = false;
            }
            open = false;
        } else if let Some(c) = ITEM.captures(line) {
            let indent = c[1].chars().count();
            let n: usize = c[2].parse().unwrap_or(0);
            if open && runs.last().is_some_and(|r| indent >= r.words_at) {
                // A list in a step starts at 1. Another number may be the next step, only written further in.
                unsure |= !nested && n != 1;
                nested = true;
                detail = true;
            } else if open || indent <= 3 {
                if !open {
                    runs.push(Run {
                        under_steps,
                        indent,
                        words_at: 0,
                        steps: Vec::new(),
                    });
                    open = true;
                }
                if let Some(run) = runs.last_mut() {
                    unsure |= indent < run.indent;
                    run.words_at = indent + c[2].len() + c[3].len();
                    run.steps.push((n, plain(&c[4])));
                }
                detail = false;
                nested = false;
            }
        } else if open {
            let own = line.starts_with(char::is_whitespace);
            if !own && blank {
                open = false;
            } else if blank || line.trim_start().starts_with(['-', '*', '+']) {
                detail = true;
            } else if !detail
                && let Some((_, step)) = runs.last_mut().and_then(|r| r.steps.last_mut())
            {
                // A step's words go on on the next line.
                step.push(' ');
                step.push_str(&plain(line));
            }
        }
        blank = false;
    }
    unsure |= fence.is_some();
    let named = runs.iter().filter(|r| r.under_steps).count();
    let steps = match (named, headings.len(), runs.len()) {
        (1, 0 | 1, _) => runs.into_iter().find(|r| r.under_steps).map(|r| r.steps),
        (0, 0 | 1, 1) => runs.pop().map(|r| r.steps),
        (0, 2.., 0) => Some(headings),
        _ => None,
    };
    Plan {
        title,
        steps: steps
            .filter(|_| !unsure)
            .and_then(certain)
            .unwrap_or_default(),
    }
}

/// The steps when they can be named by number and shown whole, else None.
fn certain(steps: Vec<(usize, String)>) -> Option<Vec<String>> {
    if steps.len() > STEPS_MAX {
        return None;
    }
    steps
        .into_iter()
        .enumerate()
        .map(|(i, (n, s))| (n == i + 1 && s.chars().count() <= STEP_MAX).then_some(s))
        .collect()
}

/// The question over a plan on screen, with the numbers of the answers Flare uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanAsk {
    /// "Yes, and use auto mode", else the first "Yes": what Claude puts first.
    pub start: u8,
    /// The words of that answer.
    pub start_words: String,
    /// "Tell Claude what to change".
    pub change: u8,
    /// The answer the cursor is on.
    pub at: Option<u8>,
    /// What is typed on the "change" row, when the cursor is there and something is.
    pub typed: Option<String>,
}

const CHANGE: &str = "Tell Claude what to change";
const WITH_WORDS: &str = "shift+tab to approve with this feedback";

/// The plan question on these live rows, or None when they show anything else. It must be the lowest thing there: under
/// its answers only its own two hints may stand.
pub fn plan_ask(rows: &[String]) -> Option<PlanAsk> {
    let ask = rows.iter().rposition(|r| ASKS.is_match(r))?;
    let mut answers: Vec<(u8, bool, String)> = Vec::new();
    let mut hint = false;
    let mut footer: Vec<String> = Vec::new();
    for r in &rows[ask + 1..] {
        let words = r.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            continue;
        }
        if hint {
            // A list of answers down here is a later question's: this one is over.
            if CHOICE.is_match(r) {
                return None;
            }
            footer.push(words);
            continue;
        }
        if words.eq_ignore_ascii_case(WITH_WORDS) {
            hint = true;
        } else if let Some(c) = CHOICE.captures(r) {
            answers.push((c[2].parse().ok()?, c.get(1).is_some(), c[3].to_string()));
        } else {
            // A long answer, or long typed words, on the next row.
            let last = answers.last_mut()?;
            last.2 = format!("{} {words}", last.2);
        }
    }
    // Only the footer stands below it: "ctrl+g to edit in ... · file · esc to cancel".
    if footer.len() > FOOTER_ROWS || !FOOTER.is_match(&footer.join(" ")) {
        return None;
    }
    // The hint belongs to the last answer: without it Shift+Tab may mean something else.
    if !hint
        || answers
            .iter()
            .enumerate()
            .any(|(i, a)| usize::from(a.0) != i + 1)
    {
        return None;
    }
    let (last, yes) = answers.split_last()?;
    if yes.is_empty() || yes.iter().any(|a| !a.2.starts_with("Yes")) {
        return None;
    }
    let same = last.2.eq_ignore_ascii_case(CHANGE);
    // Other words on the last row are typed ones, and only with the cursor there.
    if !same && !last.1 {
        return None;
    }
    Some(PlanAsk {
        start: yes[0].0,
        start_words: yes[0].2.clone(),
        change: last.0,
        at: answers.iter().find(|a| a.1).map(|a| a.0),
        typed: (!same).then(|| last.2.clone()),
    })
}

/// What Flare types to start with only some steps: `kept` says of each step whether it stays. None when all stay (the
/// plain "Yes" says it) or none does.
pub fn some_steps(steps: &[String], kept: &[bool]) -> Option<String> {
    if steps.len() != kept.len() {
        return None;
    }
    let of = |want: bool| -> Vec<usize> {
        (0..kept.len())
            .filter(|&i| kept[i] == want)
            .map(|i| i + 1)
            .collect()
    };
    let (yes, no) = (of(true), of(false));
    if yes.is_empty() || no.is_empty() {
        return None;
    }
    let list = |n: &[usize]| {
        let words: Vec<String> = n.iter().map(usize::to_string).collect();
        match words.split_last() {
            Some((last, rest)) if !rest.is_empty() => {
                format!("steps {} and {last}", rest.join(", "))
            }
            _ => format!("step {}", words.join("")),
        }
    };
    Some(format!("Do only {}. Leave out {}.", list(&yes), list(&no)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "# Greeting with a name from the command line\n\n## Context\n`a.py` only does `print('hi')`.\n\n## Steps\n1. In `a.py`, add `greet(name)` returning `f\"hi {name}\"`.\n   With no argument, print plain `hi`.\n2. Add `test_a.py` with **unittest**.\n3. Verify: `python -m unittest -v`.\n";

    #[test]
    fn a_plans_steps_are_its_numbered_list() {
        let p = read_plan(REAL);
        assert_eq!(p.title, "Greeting with a name from the command line");
        assert_eq!(
            p.steps,
            [
                "In a.py, add greet(name) returning f\"hi {name}\". With no argument, print plain hi.",
                "Add test_a.py with unittest.",
                "Verify: python -m unittest -v.",
            ]
        );
    }

    #[test]
    fn the_list_under_steps_wins_and_details_are_left_out() {
        let p = read_plan(
            "# P\n\n1. a finding\n2. another\n3. a third\n\n## Steps\n\n1. First\n   - a detail\n\n   more about it\n\n2. Second\n\n```\nlet code = 1;\n```\n\nThe end.\n\n## Notes\n1. not a step\n",
        );
        assert_eq!(p.steps, ["First", "Second"]);
    }

    #[test]
    fn numbered_headings_are_steps_and_a_plan_without_any_has_none() {
        let p = read_plan(
            "# Export\n\n### 1. Read the rows once\nText.\n\n### Step 2: Draw the pages\n- x\n",
        );
        assert_eq!(p.steps, ["Read the rows once", "Draw the pages"]);
        assert_eq!(p.title, "Export");
        assert!(read_plan("Just do it.\n- one\n- two\n").steps.is_empty());
        assert_eq!(read_plan(""), Plan::default());
    }

    #[test]
    fn a_plan_that_cannot_be_shown_whole_has_no_steps() {
        let list = |n: usize, words: &str| -> String {
            (1..=n).map(|i| format!("{i}. {words}\n")).collect()
        };
        assert_eq!(read_plan(&list(STEPS_MAX, "x")).steps.len(), STEPS_MAX);
        assert!(read_plan(&list(STEPS_MAX + 1, "x")).steps.is_empty());
        assert!(
            read_plan(&list(2, &"x".repeat(STEP_MAX + 1)))
                .steps
                .is_empty()
        );
        // Cleaning that empties a step would shift the numbers after it.
        let p = read_plan("1. a\n2. b\n3. c\n").map(|s| s.replace('b', ""));
        assert!(p.steps.is_empty());
    }

    #[test]
    fn steps_whose_number_is_not_certain_are_none() {
        for text in [
            "3. a\n4. b\n",
            "1. a\n1. b\n",
            "1. a\n3. b\n",
            // Two lists, and nothing says which one the steps are.
            "1. a\n2. b\n\nText.\n\n1. c\n2. d\n",
            "## Steps\n1. a\n2. b\n\n## Other steps\n1. c\n2. d\n",
            // Not far enough in to belong to the step above.
            "1. a\n  1. b\n2. c\n",
            // Further in, but it counts on.
            "1. a\n    2. b\n",
            // A code block that does not end, ends with another mark, or is only half shown.
            "1. a\n2. b\n```\n3. c\n",
            "1. a\n2. b\n````\n```\n3. c\n",
            "1. a\n2. b\n~~~\n```\n3. c\n",
            "1. a\n2. b\n   ```\n3. c\n   ```\n",
            "1. a\n2. b\n        ```\n3. c\n```\n",
            "### 1. a\n### 2. b\n```\n### 3. c\n```\n",
            "1. a\n2. b\n<!--\n3. c\n-->\n",
            // Numbered headings with a numbered list among them.
            "### 1. a\n1. x\n2. y\n### 2. b\n",
        ] {
            assert!(read_plan(text).steps.is_empty(), "{text}");
        }
    }

    #[test]
    fn code_is_no_step_and_inline_code_opens_no_block() {
        let p = read_plan("1. a\n   ````sh\n   ```\n   x = 2\n   ````\n2. b\n");
        assert_eq!(p.steps, ["a", "b"]);
        let p = read_plan("1. a\n2. b\n```x``` is code\n3. c\n");
        assert_eq!(p.steps.len(), 3);
        // A step written a little further in is still a step.
        assert_eq!(read_plan("1. a\n 2. b\n  3. c\n").steps, ["a", "b", "c"]);
    }

    #[test]
    fn a_list_in_a_step_is_its_detail_and_never_a_step() {
        let p = read_plan(
            "## Steps\n1. First\n   1. inner\n      goes on\n   2. inner two\n2. Second\n\n   1. inner\n3. Third\n",
        );
        assert_eq!(p.steps, ["First", "Second", "Third"]);
    }

    #[test]
    fn a_question_that_something_newer_stands_under_is_over() {
        let mut r = asked("  3. Tell Claude what to change", true);
        assert!(plan_ask(&r).is_some());
        let shown = r.clone();
        r.extend(rows(
            " Bash command\n   rm -rf build\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n esc to cancel\n",
        ));
        assert_eq!(plan_ask(&r), None);
        let mut r = shown.clone();
        r.push("● Working on it".into());
        assert_eq!(plan_ask(&r), None);
        // Half drawn: no footer yet.
        assert_eq!(plan_ask(&shown[..shown.len() - 1]), None);
        // A narrow window wraps the footer.
        let mut r = shown[..shown.len() - 1].to_vec();
        r.extend(rows(
            "   ctrl+g to edit in Notepad ·\n   …make.md · esc to\n   cancel\n",
        ));
        assert!(plan_ask(&r).is_some());
    }

    fn rows(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    const FOOT: &str = "        shift+tab to approve with this feedback\n\n   ctrl+g to edit in Notepad · …how-to-make.md · esc to cancel\n";

    fn asked(last: &str, first_marked: bool) -> Vec<String> {
        let m = if first_marked { "❯" } else { " " };
        rows(&format!(
            "   3. Verify\n  ╌╌╌╌\n\n   Would you like to proceed?\n\n   {m} 1. Yes, and use auto mode\n     2. Yes, manually approve edits\n   {last}\n{FOOT}"
        ))
    }

    #[test]
    fn the_question_is_read_with_its_answers() {
        let a = plan_ask(&asked("  3. Tell Claude what to change", true)).expect("the question");
        assert_eq!((a.start, a.change, a.at), (1, 3, Some(1)));
        assert_eq!(a.start_words, "Yes, and use auto mode");
        assert_eq!(a.typed, None);
        let a = plan_ask(&asked("❯ 3. Tell Claude what to change", false)).expect("the question");
        assert_eq!((a.at, a.typed), (Some(3), None));
        let a = plan_ask(&asked("❯ 3. Do only step 1.", false)).expect("the question");
        assert_eq!(a.typed.as_deref(), Some("Do only step 1."));
        // Words so long that they wrap.
        let a = plan_ask(&asked("❯ 3. Do only steps 1\n        and 2.", false)).expect("wrapped");
        assert_eq!(a.typed.as_deref(), Some("Do only steps 1 and 2."));
    }

    #[test]
    fn other_rows_are_no_plan_question() {
        // Another last answer than the known one, with the cursor elsewhere.
        assert_eq!(plan_ask(&asked("  3. No, keep planning", true)), None);
        // A permission prompt.
        assert_eq!(
            plan_ask(&rows(" Do you want to proceed?\n ❯ 1. Yes\n   2. No\n")),
            None
        );
        // Without the hint nothing says what Shift+Tab does.
        assert_eq!(
            plan_ask(&rows(
                "   Would you like to proceed?\n   ❯ 1. Yes, go\n     2. Tell Claude what to change\n"
            )),
            None
        );
        assert_eq!(plan_ask(&rows("Would you like to proceed?\n")), None);
        assert_eq!(plan_ask(&[]), None);
    }

    #[test]
    fn the_words_name_the_steps_by_number() {
        let steps: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let say = |k: [bool; 4]| some_steps(&steps, &k);
        assert_eq!(
            say([true, true, false, false]).as_deref(),
            Some("Do only steps 1 and 2. Leave out steps 3 and 4.")
        );
        assert_eq!(
            say([true, true, false, true]).as_deref(),
            Some("Do only steps 1, 2 and 4. Leave out step 3.")
        );
        assert_eq!(say([true; 4]), None);
        assert_eq!(say([false; 4]), None);
        assert_eq!(some_steps(&steps, &[true]), None);
    }
}
