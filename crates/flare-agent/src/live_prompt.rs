//! The question a tab shows, read off its live rows at the moment a plugin answers it (session bridge, phase 3).
//!
//! A plugin that answers a question (`tabs.answer`) names what it saw in `tabs.list`: the question's id and a digest of
//! the prompt's rows. Flare reads the rows again just before it presses a key, and presses nothing unless the same
//! prompt still shows: the digest covers the prompt's words, the command or file it is about, and its numbered
//! choices. So an answer can never land in the next prompt, even one with the same "Do you want to proceed?" line and
//! the same tool.
//!
//! What may be pressed is decided here, from the words of the choices on screen, never from a number the caller gives:
//! - A permission prompt: "allow once" is the one choice whose words are exactly "Yes"; "deny" is the one that starts
//!   with "No". Any choice that would allow more ("Yes, and don't ask again ...", "Yes, allow all edits during this
//!   session", "Yes, and auto-accept edits") is never picked, whatever its number.
//! - An AskUserQuestion: one of the options its hooks reported, and only when the options on screen start with exactly
//!   those words. Claude Code's own extra rows ("Type something.", "Chat about this") are never picked, and a question
//!   that takes several answers (its options have check boxes) is refused.

use regex::Regex;
use std::sync::LazyLock;

use crate::question::{PERMISSION_YES, RULE, input_box_up, permission_line};
use crate::question_widget::{ShownQuestion, extract_question};

/// A numbered choice row: `❯ 1. Yes`, `  2. [ ] Linux`.
static OPTION_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:❯\s*)?([0-9]{1,2})\.\s+(.*?)\s*$").expect("OPTION_ROW"));
/// The widget's tab row, as `question_widget` reads it.
static TAB_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*←.*✔\s*Submit\s*→\s*$").expect("TAB_ROW"));
/// The widget's last line.
static HINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*Enter to select").expect("HINT"));
/// A check box in front of an option: the question takes several answers.
static CHECKBOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[.\]").expect("CHECKBOX"));

/// How many rows above its "1. Yes" a permission prompt's digest covers at most: the whole box from its top border (the
/// tool, the command, the reason) up to this, so a long command is held whole; the cap only stops a box with no top
/// border on screen from hashing the scrollback.
const PERMISSION_ROWS_ABOVE: usize = 60;
/// The highest choice a single key can press.
pub const MAX_KEY: u8 = 9;

/// What kind of prompt shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// A permission prompt ("Do you want to ...?" over "1. Yes").
    Permission,
    /// An AskUserQuestion's question widget.
    Choice,
}

impl PromptKind {
    pub fn name(self) -> &'static str {
        match self {
            PromptKind::Permission => "permission",
            PromptKind::Choice => "choice",
        }
    }
}

/// One numbered choice on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveOption {
    /// Its number, the key that picks it.
    pub number: u8,
    /// Its words, trimmed, a wrapped label joined (a check box stays in front).
    pub label: String,
}

/// The prompt on screen now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LivePrompt {
    pub kind: PromptKind,
    /// The permission line, or the widget's question.
    pub text: String,
    /// The numbered choices, in order, numbered 1, 2, 3 ...
    pub options: Vec<LiveOption>,
    /// `d` and 16 hex: a hash of the prompt's rows (its words, what it is about, its choices), the cursor mark and
    /// spacing left out, so moving the cursor or a repaint does not change it.
    pub digest: String,
}

/// What a plugin may answer a permission prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionAnswer {
    AllowOnce,
    Deny,
}

impl PermissionAnswer {
    pub fn parse(s: &str) -> Option<PermissionAnswer> {
        match s {
            "allow_once" => Some(PermissionAnswer::AllowOnce),
            "deny" => Some(PermissionAnswer::Deny),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PermissionAnswer::AllowOnce => "allow_once",
            PermissionAnswer::Deny => "deny",
        }
    }
}

/// Which option of an AskUserQuestion a plugin picks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoicePick {
    /// 1-based, among the options the hooks reported.
    Index(u8),
    /// The words of one reported option.
    Label(String),
}

/// Words compared: one space between words, case ignored, a trailing full stop dropped.
fn norm(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches('.').trim().to_lowercase()
}

/// A row as the digest reads it: the cursor mark and spacing left out.
fn digest_row(r: &str) -> String {
    r.replace('❯', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn digest_of(kind: PromptKind, rows: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(kind.name().as_bytes());
    for r in rows {
        let r = digest_row(r);
        if !r.is_empty() {
            feed(b"\n");
            feed(r.as_bytes());
        }
    }
    format!("d{hash:016x}")
}

/// The options numbered 1, 2, 3 ... with no gap, or None.
fn numbered(options: Vec<LiveOption>) -> Option<Vec<LiveOption>> {
    let in_order = options
        .iter()
        .enumerate()
        .all(|(i, o)| usize::from(o.number) == i + 1);
    (in_order && !options.is_empty()).then_some(options)
}

fn option_of(row: &str) -> Option<LiveOption> {
    let c = OPTION_ROW.captures(row)?;
    Some(LiveOption {
        number: c.get(1)?.as_str().parse().ok()?,
        label: c.get(2)?.as_str().to_string(),
    })
}

/// The prompt these live rows show, or None when they show no prompt a plugin may answer (the review of the answers,
/// a prompt box, a question in other words than "Do you want to ...?", rows that do not parse).
pub fn live_prompt(rows: &[String]) -> Option<LivePrompt> {
    if input_box_up(rows) {
        return None;
    }
    if let Some(ShownQuestion::Text(text)) = extract_question(rows) {
        let tab = rows.iter().rposition(|r| TAB_ROW.is_match(r))?;
        let hint = tab + rows[tab..].iter().position(|r| HINT.is_match(r))?;
        let block = &rows[tab..=hint];
        let options = numbered(block.iter().filter_map(|r| option_of(r)).collect())?;
        return Some(LivePrompt {
            kind: PromptKind::Choice,
            text,
            options,
            digest: digest_of(PromptKind::Choice, block),
        });
    }
    let line = permission_line(rows)?;
    let yes = rows.iter().rposition(|r| PERMISSION_YES.is_match(r))?;
    let floor = rows[..yes]
        .iter()
        .rposition(|r| RULE.is_match(r))
        .map_or(0, |i| i + 1);
    let start = yes.saturating_sub(PERMISSION_ROWS_ABOVE).max(floor);
    let mut options: Vec<LiveOption> = Vec::new();
    let mut end = yes;
    for (i, r) in rows.iter().enumerate().skip(yes) {
        if let Some(o) = option_of(r) {
            options.push(o);
        } else if r.trim().is_empty() {
            break;
        } else if r.starts_with(char::is_whitespace)
            && let Some(last) = options.last_mut()
        {
            // A long choice wraps onto an indented row.
            last.label = format!("{} {}", last.label, r.trim());
        } else {
            break;
        }
        end = i;
    }
    let options = numbered(options)?;
    Some(LivePrompt {
        kind: PromptKind::Permission,
        text: line,
        options,
        digest: digest_of(PromptKind::Permission, &rows[start..=end]),
    })
}

/// Words that mean a choice allows more than this once. A choice with any of them is never pressed, even should its
/// words otherwise pass.
const STANDING: [&str; 6] = [
    "don't ask",
    "do not ask",
    "always",
    "auto-accept",
    "this session",
    "all edits",
];

/// The key that gives `answer` to a permission prompt with these choices, or why none may be pressed.
pub fn permission_key(options: &[LiveOption], answer: PermissionAnswer) -> Result<u8, String> {
    let fits = |label: &str| {
        let l = norm(label);
        match answer {
            PermissionAnswer::AllowOnce => l == "yes",
            PermissionAnswer::Deny => {
                l == "no" || l.starts_with("no,") || l.starts_with("no ") || l.starts_with("no(")
            }
        }
    };
    let mut hits = options.iter().filter(|o| fits(&o.label));
    let (Some(hit), None) = (hits.next(), hits.next()) else {
        return Err(match answer {
            PermissionAnswer::AllowOnce => {
                "the prompt shows no single plain \"Yes\" choice (allow once), so nothing was pressed".into()
            }
            PermissionAnswer::Deny => {
                "the prompt shows no single \"No\" choice, so nothing was pressed".into()
            }
        });
    };
    let l = norm(&hit.label);
    if STANDING.iter().any(|w| l.contains(w)) || hit.number == 0 || hit.number > MAX_KEY {
        return Err("that choice is not one a plugin may press".into());
    }
    Ok(hit.number)
}

/// The key that picks `pick` in an AskUserQuestion whose hooks reported `reported` (the options' words, in order), with
/// these choices on screen, or why none may be pressed.
pub fn choice_key(
    options: &[LiveOption],
    reported: &[String],
    pick: &ChoicePick,
) -> Result<u8, String> {
    if reported.is_empty() {
        return Err(
            "Flare has no reported options for this question, so nothing was pressed".into(),
        );
    }
    if options.iter().any(|o| CHECKBOX.is_match(o.label.trim())) {
        return Err(
            "this question takes several answers; only a single choice may be answered".into(),
        );
    }
    let same = options.len() >= reported.len()
        && reported
            .iter()
            .zip(options)
            .all(|(r, o)| norm(r) == norm(&o.label));
    if !same {
        return Err(
            "the options on screen differ from the reported ones, so nothing was pressed".into(),
        );
    }
    let index = match pick {
        ChoicePick::Index(i) => usize::from(*i),
        ChoicePick::Label(label) => {
            let want = norm(label);
            let mut hits = reported.iter().enumerate().filter(|(_, r)| norm(r) == want);
            match (hits.next(), hits.next()) {
                (Some((i, _)), None) => i + 1,
                _ => return Err("no single reported option has those words".into()),
            }
        }
    };
    if index == 0 || index > reported.len() {
        return Err(format!(
            "pick an option from 1 to {} (one the question offers)",
            reported.len()
        ));
    }
    let key = options[index - 1].number;
    if key == 0 || key > MAX_KEY {
        return Err("that option has no single key".into());
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| (*s).to_string()).collect()
    }

    fn bash_prompt(command: &str) -> Vec<String> {
        let dashes = "─".repeat(40);
        rows(&[
            "● Running it.",
            "",
            &dashes,
            " Bash command",
            "",
            &format!("   {command}"),
            "   Print a test string",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and don't ask again for echo commands in this folder",
            "   3. No, and tell Claude what to do differently (esc)",
            "",
            " Esc to cancel · Tab to amend",
        ])
    }

    fn widget() -> Vec<String> {
        let dashes = "─".repeat(40);
        rows(&[
            "❯ Ask me three things.",
            &dashes,
            "←  ☐ Colour  ☐ Size  ✔ Submit  →",
            "",
            "Pick a colour?",
            "",
            "❯ 1. Red",
            "     Warm",
            "  2. Blue",
            "     Cool",
            "  3. Type something.",
            &dashes,
            "  4. Chat about this",
            "",
            "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
        ])
    }

    fn reported(labels: &[&str]) -> Vec<String> {
        labels.iter().map(|s| (*s).to_string()).collect()
    }

    /// Rule 1445: a permission prompt is read whole: its line, its choices in order and a digest of its rows.
    #[test]
    fn a_permission_prompt_is_read_with_its_choices() {
        let p = live_prompt(&bash_prompt("echo hi")).expect("a prompt");
        assert_eq!(p.kind, PromptKind::Permission);
        assert_eq!(p.text, "Do you want to proceed?");
        let labels: Vec<&str> = p.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Yes",
                "Yes, and don't ask again for echo commands in this folder",
                "No, and tell Claude what to do differently (esc)"
            ]
        );
        assert!(p.digest.starts_with('d') && p.digest.len() == 17);
    }

    /// Rule 1445: two prompts with the same line and tool but another command have different digests; moving the
    /// cursor does not change one.
    #[test]
    fn the_digest_tells_two_prompts_with_the_same_line_apart() {
        let a = live_prompt(&bash_prompt("echo hi")).unwrap();
        let b = live_prompt(&bash_prompt("rm -rf build")).unwrap();
        assert_eq!(a.text, b.text);
        assert_ne!(a.digest, b.digest);
        let mut moved = bash_prompt("echo hi");
        moved[9] = "   1. Yes".into();
        moved[10] = " ❯ 2. Yes, and don't ask again for echo commands in this folder".into();
        assert_eq!(live_prompt(&moved).unwrap().digest, a.digest);
    }

    /// A box as Claude Code draws it: a solid top border, the command between two dashed rules, the reason.
    fn ruled_box(body: &[&str]) -> Vec<String> {
        let dashes = "─".repeat(40);
        let dashed = "╌".repeat(40);
        let mut lines = vec![
            "  ⎿  Waiting…",
            "",
            &dashes,
            " Bash command",
            " Run it",
            &dashed,
        ];
        lines.extend_from_slice(body);
        lines.extend_from_slice(&[
            &dashed,
            " Permission rule Bash(powershell *) requires confirmation for this command.",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        rows(&lines)
    }

    /// Rule 1445: in the box Claude Code draws (the command between dashed rules) the digest holds the command, and
    /// a long command is held from its first row.
    #[test]
    fn the_digest_holds_the_command_of_a_ruled_box_and_all_of_a_long_one() {
        let a = live_prompt(&ruled_box(&[" powershell -Command Start-Sleep 25"])).unwrap();
        let b = live_prompt(&ruled_box(&[
            " powershell -Command Remove-Item -Recurse C:\\x",
        ]))
        .unwrap();
        assert_eq!(a.text, b.text);
        assert_ne!(a.digest, b.digest);
        let tail: Vec<String> = (0..20).map(|i| format!("   step {i}")).collect();
        let long = |top: &str| {
            let mut body = vec![top];
            body.extend(tail.iter().map(String::as_str));
            live_prompt(&ruled_box(&body)).unwrap().digest
        };
        assert_ne!(long(" rm -rf build &&"), long(" echo hi &&"));
    }

    /// Rule 1446: "allow once" is only the plain "Yes", wherever it stands; a standing allow is never pressed.
    #[test]
    fn allow_once_is_only_the_plain_yes_and_never_a_standing_allow() {
        let p = live_prompt(&bash_prompt("echo hi")).unwrap();
        assert_eq!(
            permission_key(&p.options, PermissionAnswer::AllowOnce),
            Ok(1)
        );
        assert_eq!(permission_key(&p.options, PermissionAnswer::Deny), Ok(3));
        // Reordered: the standing allow first.
        let reordered = vec![
            LiveOption {
                number: 1,
                label: "Yes, and don't ask again for this command".into(),
            },
            LiveOption {
                number: 2,
                label: "Yes".into(),
            },
            LiveOption {
                number: 3,
                label: "No".into(),
            },
        ];
        assert_eq!(
            permission_key(&reordered, PermissionAnswer::AllowOnce),
            Ok(2)
        );
        // No plain Yes at all: nothing is pressed.
        for only_standing in [
            vec!["Yes, allow all edits during this session", "No"],
            vec!["Yes, and auto-accept edits", "No, keep planning"],
            vec![
                "Yes, and always allow access to C:\\ from this project",
                "No",
            ],
            vec!["Yes, and don't ask again", "No"],
        ] {
            let opts: Vec<LiveOption> = only_standing
                .iter()
                .enumerate()
                .map(|(i, l)| LiveOption {
                    number: i as u8 + 1,
                    label: (*l).into(),
                })
                .collect();
            assert!(
                permission_key(&opts, PermissionAnswer::AllowOnce).is_err(),
                "{only_standing:?}"
            );
        }
        // Two plain Yes choices cannot be told apart.
        let twice = vec![
            LiveOption {
                number: 1,
                label: "Yes".into(),
            },
            LiveOption {
                number: 2,
                label: "Yes".into(),
            },
        ];
        assert!(permission_key(&twice, PermissionAnswer::AllowOnce).is_err());
    }

    /// Rule 1445: no prompt, the prompt box up or a question in other words gives nothing to answer.
    #[test]
    fn nothing_is_answerable_without_a_prompt_on_screen() {
        let dashes = "─".repeat(40);
        assert_eq!(
            live_prompt(&rows(&["● Done.", "", &dashes, "❯ ", &dashes])),
            None
        );
        assert_eq!(
            live_prompt(&rows(&[
                " Would you like to proceed?",
                " ❯ 1. Yes",
                "   2. No"
            ])),
            None
        );
        // A gap in the numbers is not a prompt read whole.
        assert_eq!(
            live_prompt(&rows(&[
                " Do you want to proceed?",
                " ❯ 1. Yes",
                "   3. No"
            ])),
            None
        );
    }

    /// Rule 1447: an AskUserQuestion is answered only with a reported option, and only while the screen shows exactly
    /// those options first; Claude Code's own rows are never picked.
    #[test]
    fn a_choice_is_one_of_the_reported_options_on_screen() {
        let p = live_prompt(&widget()).expect("a widget");
        assert_eq!(p.kind, PromptKind::Choice);
        assert_eq!(p.text, "Pick a colour?");
        assert_eq!(p.options.len(), 4);
        let rep = reported(&["Red", "Blue"]);
        assert_eq!(choice_key(&p.options, &rep, &ChoicePick::Index(2)), Ok(2));
        assert_eq!(
            choice_key(&p.options, &rep, &ChoicePick::Label("red".into())),
            Ok(1)
        );
        // "Type something." and "Chat about this" are on screen but never reported.
        assert!(choice_key(&p.options, &rep, &ChoicePick::Index(3)).is_err());
        assert!(
            choice_key(
                &p.options,
                &rep,
                &ChoicePick::Label("Type something.".into())
            )
            .is_err()
        );
        assert!(choice_key(&p.options, &rep, &ChoicePick::Index(0)).is_err());
        // Other options on screen than reported: refused.
        assert!(
            choice_key(
                &p.options,
                &reported(&["Red", "Green"]),
                &ChoicePick::Index(1)
            )
            .is_err()
        );
        assert!(
            choice_key(
                &p.options,
                &reported(&["Blue", "Red"]),
                &ChoicePick::Index(1)
            )
            .is_err()
        );
        assert!(choice_key(&p.options, &[], &ChoicePick::Index(1)).is_err());
    }

    /// Rule 1447: a question that takes several answers is refused.
    #[test]
    fn a_question_with_check_boxes_is_refused() {
        let opts = vec![
            LiveOption {
                number: 1,
                label: "[✔] Windows".into(),
            },
            LiveOption {
                number: 2,
                label: "[ ] Linux".into(),
            },
        ];
        assert!(
            choice_key(
                &opts,
                &reported(&["[✔] Windows", "[ ] Linux"]),
                &ChoicePick::Index(1)
            )
            .is_err()
        );
    }

    /// A named screen from the measured widget fixture.
    fn at(name: &str) -> Vec<String> {
        let all: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/question_widget_screens.json"
        ))
        .expect("fixture parses");
        all[name]
            .as_array()
            .expect("fixture key is an array")
            .iter()
            .map(|v| v.as_str().expect("row").to_string())
            .collect()
    }

    /// Rules 1445 and 1447, on measured screens: a single-answer widget reads its options; a multi-answer one is
    /// refused.
    #[test]
    fn measured_widgets_read_as_expected() {
        let p = live_prompt(&at("run2-01-question-1")).expect("the widget");
        assert_eq!(p.text, "Pick a colour?");
        let rep = reported(&["Red", "Blue"]);
        assert_eq!(choice_key(&p.options, &rep, &ChoicePick::Index(1)), Ok(1));
        let multi = live_prompt(&at("run3-03-space-on-windows")).expect("the multi widget");
        let rep = reported(&["Windows", "Linux", "macOS"]);
        assert!(choice_key(&multi.options, &rep, &ChoicePick::Index(1)).is_err());
    }

    /// Rule 1445: the widget's digest changes with its options and not with the cursor.
    #[test]
    fn the_widget_digest_holds_its_options() {
        let a = live_prompt(&widget()).unwrap();
        let mut other = widget();
        other[8] = "  2. Green".into();
        assert_ne!(live_prompt(&other).unwrap().digest, a.digest);
        let mut moved = widget();
        moved[6] = "  1. Red".into();
        moved[8] = "❯ 2. Blue".into();
        assert_eq!(live_prompt(&moved).unwrap().digest, a.digest);
    }
}
