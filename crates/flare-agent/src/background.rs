//! Background work on the Claude screen (Task 6). Ported from Prism Terminal's `agentBackground.ts`.
//!
//! IS THE AGENT STILL WORKING IN THE BACKGROUND? Claude Code ends its turn (the Stop hook) while a shell
//! it started with run_in_background, or a workflow, keeps running, and nothing it sends the terminal says
//! so. Its SCREEN does (MEASURED, Claude Code 2.1.301 fullscreen):
//! - the turn's summary line ends "· 1 shell still running", and is rewritten without it when the shell ends;
//! - the footer under the prompt's box says "· 1 shell" after the mode line, gone with it (NOT work since
//!   the owner's 2026-10-23 decision: a run_in_background dev server sits there for hours, so a footer
//!   count alone ends the turn as Finished);
//! - a running workflow draws its progress row in the footer ("○ name ▬▬▬ 7/8 · 11m03s").
//!
//! Only these LIVE marks count. The "✻ Waiting for 1 dynamic workflow to finish" line stays in the
//! conversation after the wait is over, so it is not read.

use regex::Regex;
use std::sync::LazyLock;

use crate::question::{is_rule, is_top_rule};

/// The turn's summary line, kept current by Claude: "· 1 shell still running".
static STILL_RUNNING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)·\s*[0-9]+\s+(?:background\s+)?(?:shells?|tasks?|commands?)\s+still running\b")
        .expect("STILL_RUNNING")
});
/// A running workflow's progress row: "7/8 · 11m03s", and "101/105 · 23h08m" after the first hour (rule 2044).
static FOOTER_WORKFLOW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[0-9]+/[0-9]+\s+·\s+(?:[0-9]+[dhm]\s?)*[0-9]+[dhms]\b").expect("FOOTER_WORKFLOW")
});

/// The same row in parts: a workflow's name, its bar, and how far it is.
static WORKFLOW_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*\S\s+(?P<name>.*?)\s*[▬▭━─█░]*\s*\b(?P<done>[0-9]+)/(?P<total>[0-9]+)\s+·\s+(?P<time>(?:[0-9]+h)?\s*(?:[0-9]+m)?\s*[0-9]+s)\b",
    )
    .expect("WORKFLOW_ROW")
});

/// A workflow that runs now, as Claude's footer shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub name: String,
    /// Agents that finished, of those started or planned so far.
    pub done: u32,
    pub total: u32,
    /// How long it has run, in Claude's words ("11m03s").
    pub time: String,
}

/// The name without the progress bar Claude draws after it ("bridge-test ▰▰▱▱"; blocks and geometric shapes).
fn without_bar(name: &str) -> &str {
    name.trim()
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '\u{2580}'..='\u{25ff}'))
}

/// The workflows running under this Claude screen, from the footer's progress rows (under the prompt box only, so a
/// quoted row in the conversation is none).
pub fn workflows(rows: &[String]) -> Vec<Workflow> {
    let Some(last) = rows.iter().rposition(|r| is_rule(r)) else {
        return Vec::new();
    };
    rows[last + 1..]
        .iter()
        .filter_map(|r| {
            let c = WORKFLOW_ROW.captures(r)?;
            Some(Workflow {
                name: without_bar(&c["name"]).to_string(),
                done: c["done"].parse().ok()?,
                total: c["total"].parse().ok()?,
                time: c["time"].to_string(),
            })
        })
        .collect()
}

/// True when a shell or workflow is still running under this Claude screen.
pub fn looks_like_background_work(rows: &[String]) -> bool {
    // The footer: the rows under the prompt box's lower rule.
    let Some(last) = rows.iter().rposition(|r| is_rule(r)) else {
        return false;
    };
    // The turn's summary line lives in one place: the last text row above the prompt box's top rule.
    // The same words anywhere else are conversation (a quote, a log) and say nothing about now.
    if let Some(top) = rows[..last].iter().rposition(|r| is_top_rule(r))
        && rows[..top]
            .iter()
            .rev()
            .find(|r| !r.trim().is_empty())
            .is_some_and(|r| STILL_RUNNING.is_match(r))
    {
        return true;
    }
    // The footer's own count of shells ("auto mode on · 1 shell") is no sign of work: only a workflow's
    // progress row is.
    rows[last + 1..].iter().any(|r| FOOTER_WORKFLOW.is_match(r))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A named screen from the fixture the PT source measured (`background_screens.json`).
    fn screen(name: &str) -> Vec<String> {
        let all: Value =
            serde_json::from_str(include_str!("../tests/fixtures/background_screens.json"))
                .expect("fixture parses");
        all[name]
            .as_array()
            .expect("fixture key is an array")
            .iter()
            .map(|v| v.as_str().expect("row is a string").to_string())
            .collect()
    }

    /// Rule 2044: Claude leaves the seconds out after the first hour.
    #[test]
    fn a_workflow_is_seen_however_long_it_runs() {
        let rule = "\u{2500}".repeat(40);
        let with = |time: &str| {
            looks_like_background_work(&[
                "  \u{273b} Waiting for 1 dynamic workflow to finish".to_string(),
                rule.clone(),
                "\u{276f}".to_string(),
                rule.clone(),
                "  \u{23f5}\u{23f5} auto mode on \u{b7} 3 background tasks".to_string(),
                format!("  \u{25cb} improve-mockups \u{25b0}\u{25b1}  101/105 \u{b7} {time}"),
            ])
        };
        for time in [
            "9s",
            "11m03s",
            "11m 03s",
            "1h02m",
            "2h",
            "1d 3h",
            "1h02m03s",
            "23h08m \u{b7} \u{2193} 19.6m tokens \u{b7} \u{26a0} Large workflow",
        ] {
            assert!(with(time), "{time}");
        }
        for no in ["", "main", "19.6m tokens", "5 days"] {
            assert!(!with(no), "{no}");
        }
    }

    #[test]
    fn a_shell_started_in_the_background_while_claude_says_it_still_runs() {
        // Claude's own summary line ("· 1 shell still running") is it waiting: that is work.
        assert!(looks_like_background_work(&screen("shellRunning")));
    }

    /// Rule 1582: the same screen in a named session (its name in the box's top rule) says the same.
    #[test]
    fn a_named_sessions_background_shell_is_seen_too() {
        let mut named = screen("shellRunning");
        let low = named.iter().rposition(|r| is_rule(r)).expect("the bottom");
        let top = named[..low].iter().rposition(|r| is_rule(r)).expect("top");
        named[top] = format!("{} fix the login page \u{2500}", "\u{2500}".repeat(40));
        assert!(looks_like_background_work(&named));
        let at = named
            .iter()
            .position(|r| r.contains("1 shell still running"))
            .expect("the summary row");
        named[at] = "\u{273b} Churned for 8s \u{b7} done 7:49".to_string();
        assert!(!looks_like_background_work(&named));
    }

    #[test]
    fn a_dev_server_in_the_footer_alone_is_not_work() {
        // The same screen with only the footer's "· 1 shell" left (the summary line has no count).
        let mut dev = screen("shellRunning");
        let at = dev
            .iter()
            .position(|r| r.contains("1 shell still running"))
            .expect("the summary row");
        dev[at] = "\u{273b} Churned for 8s \u{b7} done 7:49".to_string();
        assert!(
            dev.iter()
                .any(|r| r.contains("auto mode on \u{b7} 1 shell"))
        );
        assert!(!looks_like_background_work(&dev));
    }

    #[test]
    fn the_same_session_once_the_shell_has_ended() {
        assert!(!looks_like_background_work(&screen("shellDone")));
    }

    /// Rule 2042: a running workflow's name and how far it is; none once it ended, and none from the conversation.
    #[test]
    fn a_running_workflow_says_its_name_and_progress() {
        let running = screen("workflowRunning");
        assert_eq!(
            workflows(&running),
            [Workflow {
                name: "source-sweep".into(),
                done: 7,
                total: 8,
                time: "11m03s".into()
            }]
        );
        // Claude Code 2.1.358 draws its bar with other marks: they are no part of the name (seen live, 2026-12-27).
        for bar in ["▱▱▱▱", "▰▰▱▱", "▰▰▰▰", "▬▬──", "██░░"]
        {
            let mut rows = running.clone();
            *rows.last_mut().expect("the row") = format!("  ◯ bridge-test {bar}  2/4 · 15s");
            let got = workflows(&rows);
            assert_eq!(got.len(), 1, "{bar}");
            assert_eq!(got[0].name, "bridge-test", "{bar}");
            assert_eq!((got[0].done, got[0].total), (2, 4), "{bar}");
        }
        assert!(workflows(&screen("workflowDone")).is_empty());
        assert!(workflows(&screen("shellRunning")).is_empty());
        let row = running.last().expect("the row").clone();
        let mut quoted = vec![row];
        quoted.extend(screen("workflowDone"));
        assert!(workflows(&quoted).is_empty());
    }

    #[test]
    fn a_workflow_running_though_the_old_waiting_for_lines_stay_above() {
        assert!(looks_like_background_work(&screen("workflowRunning")));
    }

    #[test]
    fn the_workflow_finished_its_stale_waiting_for_line_alone_is_not_work() {
        assert!(!looks_like_background_work(&screen("workflowDone")));
    }

    #[test]
    fn the_phrase_in_conversation_text_is_not_a_live_summary_line() {
        let mut quoted = screen("shellDone");
        // Claude's answer quotes the summary line; the live one (above the box) has no count.
        let at = quoted
            .iter()
            .position(|r| r.contains("Nothing else is pending"))
            .expect("the answer row");
        quoted[at] =
            "● It printed \"✻ Churned for 8s · 1 shell still running\" earlier.".to_string();
        assert!(!looks_like_background_work(&quoted));
    }

    #[test]
    fn a_plain_prompt_or_an_empty_screen_is_not() {
        assert!(!looks_like_background_work(&[]));
        let plain = vec![
            "PS C:\\work> npm test".to_string(),
            "  12/40 passed · 3s".to_string(),
        ];
        assert!(!looks_like_background_work(&plain));
    }
}
