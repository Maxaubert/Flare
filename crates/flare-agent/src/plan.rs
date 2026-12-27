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

/// The most steps kept, and the longest one (characters).
pub const STEPS_MAX: usize = 60;
pub const STEP_MAX: usize = 2000;

static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").expect("HEADING"));
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^( {0,3})[0-9]{1,3}[.)]\s+(\S.*)$").expect("ITEM"));
/// A heading that is a step itself: `### 1. Read the rows`, `### Step 2: Draw`.
static STEP_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:step\s+)?[0-9]{1,3}\s*[.):\-–]\s*(\S.*)$").expect("STEP_HEADING")
});
static STEPS_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(steps?|plan|changes|implementation|approach|tasks?)\b").expect("STEPS_WORD")
});
static ASKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*Would you like to proceed\?\s*$").expect("ASKS"));
static CHOICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(❯\s*)?([0-9])\.\s+(\S.*?)\s*$").expect("CHOICE"));

/// A plan as Flare lists it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    /// The first heading, without its mark; empty when it has none.
    pub title: String,
    /// The steps in order, each on one line with the Markdown marks taken off. Empty when the plan has no list of steps.
    pub steps: Vec<String>,
}

impl Plan {
    /// The same plan with each text as `clean` gives it. Texts with nothing left go.
    pub fn map(self, clean: impl Fn(&str) -> String) -> Plan {
        Plan {
            title: clean(&self.title),
            steps: self
                .steps
                .iter()
                .map(|s| clean(s))
                .filter(|s| !s.is_empty())
                .collect(),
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

fn capped(s: &str) -> String {
    match s.char_indices().nth(STEP_MAX) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_string(),
    }
}

/// One run of steps found in the text: under which heading, and the steps.
struct Run {
    under_steps: bool,
    steps: Vec<String>,
}

/// Reads a plan's text. The steps are the numbered list under a heading that says so ("Steps"), else the longest
/// numbered list, else the numbered headings.
pub fn read_plan(text: &str) -> Plan {
    let mut title = String::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut headings: Vec<String> = Vec::new();
    let mut under_steps = false;
    // A list goes on over blank lines and its own indented lines, and ends at the next text at the margin.
    let mut open = false;
    let mut fence = false;
    let mut blank = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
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
            if let Some(s) = STEP_HEADING.captures(&words) {
                headings.push(capped(&s[1]));
            }
            under_steps = STEPS_WORD.is_match(&words);
            open = false;
        } else if let Some(c) = ITEM.captures(line) {
            if !open {
                runs.push(Run {
                    under_steps,
                    steps: Vec::new(),
                });
                open = true;
            }
            if let Some(run) = runs.last_mut() {
                run.steps.push(plain(&c[2]));
            }
        } else if open {
            let own = line.starts_with(char::is_whitespace);
            let bullet = line.trim_start().starts_with(['-', '*', '+']);
            if !own && blank {
                open = false;
            } else if !bullet
                && !blank
                && let Some(step) = runs.last_mut().and_then(|r| r.steps.last_mut())
            {
                // A step's words go on on the next line. What stands under it (points, a paragraph) is its detail.
                step.push(' ');
                step.push_str(&plain(line));
            }
        }
        blank = false;
    }
    let mut best: Option<Run> = None;
    for r in runs {
        let better = best
            .as_ref()
            .is_none_or(|b| (r.under_steps, r.steps.len()) > (b.under_steps, b.steps.len()));
        if better {
            best = Some(r);
        }
    }
    let mut steps = match best {
        Some(b) if b.under_steps || headings.len() < 2 => b.steps,
        _ => headings,
    };
    steps.truncate(STEPS_MAX);
    Plan {
        title,
        steps: steps.iter().map(|s| capped(s)).collect(),
    }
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
    for r in &rows[ask + 1..] {
        let words = r.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            continue;
        }
        if hint {
            // Only the footer: "ctrl+g to edit in ... · file · esc to cancel", which a narrow window wraps.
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
            "# P\n\n1. a finding\n2. another\n3. a third\n\n## Steps\n\n1. First\n   - a detail\n\n   more about it\n\n2. Second\n\n```\n1. code\n```\n\nThe end.\n\n1. not a step\n",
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
    fn a_huge_plan_is_cut() {
        let many: String = (1..=500)
            .map(|i| format!("{i}. {}\n", "x".repeat(5000)))
            .collect();
        let p = read_plan(&many);
        assert_eq!(p.steps.len(), STEPS_MAX);
        assert!(p.steps[0].chars().count() <= STEP_MAX + 3);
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
