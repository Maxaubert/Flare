//! What a step is ([`Kind`]) and what an edit changes ([`Diff`]), read from what the tool was given. Pure.

use flare_convo::diff::{self, diff};
use serde_json::Value;

/// Most lines of one file's diff that are kept. Its counts are of all of them.
pub const LINES_MAX: usize = 400;
/// Most characters of one of those lines.
const LINE_MAX: usize = 1000;
/// Most files of one step.
const FILES_MAX: usize = 50;

/// What a step does, for its picture and for the line that sums several up ("Ran 2 commands").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    Read,
    Search,
    Run,
    Edit,
    Web,
    Agent,
    #[default]
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Read => "read",
            Kind::Search => "search",
            Kind::Run => "run",
            Kind::Edit => "edit",
            Kind::Web => "web",
            Kind::Agent => "agent",
            Kind::Other => "other",
        }
    }

    /// By the tool's own name.
    pub(crate) fn of(tool: &str) -> Kind {
        match tool {
            "Read" | "NotebookRead" => Kind::Read,
            "Glob" | "Grep" | "LS" => Kind::Search,
            "Bash" | "PowerShell" => Kind::Run,
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => Kind::Edit,
            "WebSearch" | "WebFetch" => Kind::Web,
            "Task" | "Agent" => Kind::Agent,
            _ => Kind::Other,
        }
    }
}

/// One line of a [`Diff`]. A number is `None` when the tool did not say where in the file the line stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// `+`, `-` or a space.
    pub sign: char,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// What an edit changes in one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub path: String,
    pub add: usize,
    pub del: usize,
    pub lines: Vec<Line>,
    /// There are more lines than these.
    pub more: bool,
}

impl Diff {
    fn push(&mut self, sign: char, old: Option<u32>, new: Option<u32>, text: &str) {
        match sign {
            '+' => self.add += 1,
            '-' => self.del += 1,
            _ => {}
        }
        if self.lines.len() < LINES_MAX {
            let text = text.trim_end_matches('\r').chars().take(LINE_MAX).collect();
            self.lines.push(Line {
                sign,
                old,
                new,
                text,
            });
        } else {
            self.more = true;
        }
    }

    /// A whole file that is written (`+`) or goes away (`-`).
    fn whole(path: &str, sign: char, text: &str) -> Diff {
        let mut d = Diff {
            path: path.into(),
            ..Diff::default()
        };
        for (n, l) in (1u32..).zip(text.lines()) {
            let n = Some(n);
            let (old, new) = if sign == '+' { (None, n) } else { (n, None) };
            d.push(sign, old, new, l);
        }
        d
    }

    /// One text for another, somewhere in the file.
    fn swap(&mut self, old: &str, new: &str) {
        let d = diff(old, new);
        self.more |= d.truncated;
        for l in d.hunks.iter().flat_map(|h| &h.lines) {
            let sign = match l.kind {
                diff::Kind::Added => '+',
                diff::Kind::Removed => '-',
                diff::Kind::Context => ' ',
            };
            self.push(sign, None, None, &l.text);
        }
    }

    /// Hunks as `diff -u` writes them.
    fn hunks(path: &str, text: &str) -> Diff {
        let mut d = Diff {
            path: path.into(),
            ..Diff::default()
        };
        let (mut old, mut new) = (0u32, 0u32);
        // How many lines of each side the hunk still has. What stands after them is no line of the file: Codex writes
        // "Moved to: path" under the last hunk.
        let (mut olds, mut news) = (0u32, 0u32);
        for l in text.lines() {
            if (olds, news) == (0, 0) {
                if let Some(at) = l.strip_prefix("@@ -").and_then(starts) {
                    ((old, olds), (new, news)) = at;
                }
                continue;
            }
            let mut c = l.chars();
            match c.next() {
                Some('+') => {
                    d.push('+', None, Some(new), c.as_str());
                    (new, news) = (new.saturating_add(1), news.saturating_sub(1));
                }
                Some('-') => {
                    d.push('-', Some(old), None, c.as_str());
                    (old, olds) = (old.saturating_add(1), olds.saturating_sub(1));
                }
                // "\ No newline at end of file"
                Some('\\') => {}
                _ => {
                    d.push(' ', Some(old), Some(new), c.as_str());
                    (old, olds) = (old.saturating_add(1), olds.saturating_sub(1));
                    (new, news) = (new.saturating_add(1), news.saturating_sub(1));
                }
            }
        }
        d
    }
}

/// Where each side of `12,3 +12,4 @@` starts, and how many lines it has (one when it does not say).
fn starts(s: &str) -> Option<((u32, u32), (u32, u32))> {
    let (old, rest) = s.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let side = |s: &str| match s.split_once(',') {
        Some((at, n)) => Some((at.parse().ok()?, n.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    };
    Some((side(old)?, side(new)?))
}

/// What one of Claude Code's own tools changes, by the input it was given.
pub(crate) fn of_claude(tool: &str, input: &Value) -> Vec<Diff> {
    let get = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let path = get(input, "file_path");
    let swapped = |all: &[Value]| {
        let mut d = Diff {
            path: path.clone(),
            ..Diff::default()
        };
        for e in all {
            d.swap(&get(e, "old_string"), &get(e, "new_string"));
        }
        d
    };
    let d = match tool {
        "Write" => Diff::whole(&path, '+', &get(input, "content")),
        "Edit" => swapped(std::slice::from_ref(input)),
        "MultiEdit" => swapped(input["edits"].as_array().map_or(&[], Vec::as_slice)),
        _ => return Vec::new(),
    };
    if path.is_empty() || d.lines.is_empty() {
        return Vec::new();
    }
    vec![d]
}

/// What a `fileChange` of Codex changes: the whole text of a new or deleted file, else hunks.
pub(crate) fn of_codex(changes: &Value) -> Vec<Diff> {
    let all = changes.as_array().into_iter().flatten().take(FILES_MAX);
    let mut moved = false;
    let read = |c: &Value| {
        let (path, text) = (c["path"].as_str()?, c["diff"].as_str()?);
        let mut d = match c["kind"]["type"].as_str() {
            Some("add") => Diff::whole(path, '+', text),
            Some("delete") => Diff::whole(path, '-', text),
            _ => Diff::hunks(path, text),
        };
        if let Some(to) = c["kind"]["move_path"].as_str() {
            moved = true;
            d.path = format!("{path} \u{2192} {to}");
        }
        Some(d)
    };
    // A new empty file or a moved one has no lines, and is named beside the others. With nothing to show at all, what the
    // tool was given says more.
    let all: Vec<Diff> = all.filter_map(read).collect();
    let some = moved || all.iter().any(|d| !d.lines.is_empty());
    if some { all } else { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type Row<'a> = (char, Option<u32>, Option<u32>, &'a str);

    fn rows(d: &Diff) -> Vec<Row<'_>> {
        let row = |l: &'_ Line| (l.sign, l.old, l.new);
        d.lines
            .iter()
            .map(|l| {
                let (s, o, n) = row(l);
                (s, o, n, l.text.as_str())
            })
            .collect()
    }

    #[test]
    fn an_edit_of_claude_has_no_line_numbers_it_was_not_told() {
        let i = json!({"file_path": "a.rs", "old_string": "one\ntwo", "new_string": "one\n2\n3"});
        let d = of_claude("Edit", &i);
        assert_eq!((d[0].add, d[0].del, d[0].more), (2, 1, false));
        assert_eq!(
            rows(&d[0]),
            [
                (' ', None, None, "one"),
                ('-', None, None, "two"),
                ('+', None, None, "2"),
                ('+', None, None, "3")
            ]
        );
        let i = json!({"file_path": "a.rs", "edits": [
            {"old_string": "a", "new_string": "b"}, {"old_string": "c", "new_string": ""}]});
        let d = of_claude("MultiEdit", &i);
        assert_eq!((d[0].add, d[0].del), (1, 2));
        assert_eq!(of_claude("Read", &json!({"file_path": "a.rs"})), []);
        assert_eq!(of_claude("Edit", &json!({"file_path": "a.rs"})), []);
    }

    #[test]
    fn a_written_file_counts_every_line_and_keeps_the_first() {
        let text = "x\r\n".repeat(LINES_MAX + 5);
        let d = of_claude("Write", &json!({"file_path": "a", "content": text}));
        assert_eq!((d[0].add, d[0].lines.len()), (LINES_MAX + 5, LINES_MAX));
        assert!(d[0].more);
        assert_eq!(rows(&d[0])[1], ('+', None, Some(2), "x"));
        let one = json!({"file_path": "a", "content": "\u{e6}".repeat(LINE_MAX * 2)});
        let d = of_claude("Write", &one);
        assert_eq!(d[0].lines[0].text.chars().count(), LINE_MAX);
    }

    #[test]
    fn codex_changes_several_files_in_one_step() {
        let d = of_codex(&json!([
            {"path": "new.txt", "kind": {"type": "add"}, "diff": "hi\n"},
            {"path": "old.txt", "kind": {"type": "delete"}, "diff": "a\nb\n"},
            {"path": "c.txt", "kind": {"type": "update"},
             "diff": "--- a/c.txt\n+++ b/c.txt\n@@ -7,2 +7,2 @@ fn x\n same\n-- was\n+is\n\\ No newline at end of file\n@@ -20 +20 @@\n-x\n+y\n\n\nMoved to: d.txt"},
            {"path": "a.txt", "kind": {"type": "update", "move_path": "b.txt"}, "diff": ""},
            {"path": "empty.txt", "kind": {"type": "add"}, "diff": ""}
        ]));
        assert_eq!(d.len(), 5);
        assert_eq!(
            (d[3].path.as_str(), d[3].lines.len()),
            ("a.txt \u{2192} b.txt", 0)
        );
        assert_eq!(d[4].path, "empty.txt");
        assert_eq!(rows(&d[0]), [('+', None, Some(1), "hi")]);
        assert_eq!((d[1].add, d[1].del), (0, 2));
        assert_eq!(
            rows(&d[2]),
            [
                (' ', Some(7), Some(7), "same"),
                ('-', Some(8), None, "- was"),
                ('+', None, Some(8), "is"),
                ('-', Some(20), None, "x"),
                ('+', None, Some(20), "y")
            ],
            "the line about the move is no line of the file"
        );
        // Not what we know: no diff, and no harm.
        assert_eq!(of_codex(&json!(null)), []);
        assert_eq!(
            of_codex(&json!([{"path": 1}, {"path": "a", "diff": "@@ x"}])),
            []
        );
    }

    #[test]
    fn every_kind_has_its_own_word() {
        for (tool, name) in [
            ("Read", "read"),
            ("Grep", "search"),
            ("Bash", "run"),
            ("Write", "edit"),
            ("WebFetch", "web"),
            ("Task", "agent"),
            ("mcp__a__b", "other"),
        ] {
            assert_eq!(Kind::of(tool).name(), name);
        }
    }
}
