//! The blocking-call scan of rule 34, shared by every crate's `tests/sync_calls.rs` through `#[path]`: a blocking
//! call in `src` (outside test code) must say why it is allowed. Each wrapper gives its own patterns and the folders
//! and files it leaves out. This file is built under both editions, so it holds no `let` chain.

use std::path::{Path, PathBuf};

/// Calls that open a file, start a process or sleep.
#[allow(dead_code)] // flare-shells and flare-term do not scan for these
pub const OPENS: &[&str] = &["File::open", "read_to_string", "sleep(", "Command::new"];

/// The file system by its path, and every wait.
pub const WAITS: &[&str] = &[
    "std::fs::",
    "fs::read",
    "fs::write",
    "fs::metadata",
    ".output()",
    ".status()",
    ".wait(",
    ".recv()",
    ".recv_timeout(",
    "thread::sleep",
    ".join()",
    ".wait_timeout(",
    ".wait_while(",
];

pub const MARK: &str = "// sync-ok:";

pub struct Scan {
    /// Lists of call patterns; a line that holds any of them is a blocking call.
    pub calls: &'static [&'static [&'static str]],
    /// The folders and single files the scan covers.
    pub roots: Vec<PathBuf>,
    pub skip_dirs: &'static [&'static str],
    pub skip_files: &'static [&'static str],
}

impl Scan {
    pub fn files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for root in &self.roots {
            if root.is_dir() {
                self.walk(root, &mut out);
            } else {
                out.push(root.clone());
            }
        }
        out.sort();
        assert!(!out.is_empty(), "the scan found no source file");
        out
    }

    fn walk(&self, dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for p in rd.flatten().map(|e| e.path()) {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if p.is_dir() {
                if !self.skip_dirs.contains(&name.as_str()) {
                    self.walk(&p, out);
                }
            } else if name.ends_with(".rs") && !self.skip_files.contains(&name.as_str()) {
                out.push(p);
            }
        }
    }

    /// Fails on every blocking call that carries no marker.
    pub fn no_unmarked_calls(&self) {
        let mut bad = Vec::new();
        for f in self.files() {
            let text = read(&f);
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in unmarked(&lines, self.calls) {
                bad.push(format!("{}:{}: {line}", rel(&f), i + 1));
            }
        }
        assert!(
            bad.is_empty(),
            "blocking calls without a `// sync-ok: <reason>` comment:\n{}",
            bad.join("\n")
        );
    }

    /// Fails on every marker whose reason is missing or too short to say anything.
    pub fn every_mark_has_a_reason(&self) {
        let mut bad = Vec::new();
        for f in self.files() {
            for (i, line) in read(&f).lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//!") || t.starts_with("///") {
                    continue; // docs may mention the marker
                }
                if let Some((_, reason)) = line.split_once("sync-ok:") {
                    let reason = reason.trim();
                    if reason.chars().count() < 8 {
                        bad.push(format!("{}:{}: {}", rel(&f), i + 1, line.trim()));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "sync-ok without a reason:\n{}",
            bad.join("\n")
        );
    }
}

/// The `src` folder of the crate whose test this is.
pub fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("a crate sits two levels under the repository root")
        .to_path_buf()
}

/// `p` from the repository root, with forward slashes.
pub fn rel(p: &Path) -> String {
    p.strip_prefix(repo_root())
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).expect("a source file can be read")
}

/// The line without its `//` comment.
fn code(line: &str) -> &str {
    line.split("//").next().unwrap_or("").trim_end()
}

/// True when the marker sits on the call's line, on the comment line right above it, or within
/// the next three lines of the same statement (rustfmt splits a method chain, so the trailing
/// marker can land there). A `;` ends the statement: the next one's marker is not this call's.
fn marked(lines: &[&str], i: usize) -> bool {
    if i > 0 && lines[i - 1].trim_start().starts_with("//") && lines[i - 1].contains(MARK) {
        return true;
    }
    for line in lines.iter().skip(i).take(4) {
        if line.contains(MARK) {
            return true;
        }
        if code(line).ends_with(';') {
            return false;
        }
    }
    false
}

/// A signature line (`fn sleep(&self, ms: u64) -> bool;`) is a declaration, not a call, so it is not scanned. A
/// function with its body on the same line is.
fn is_declaration(line: &str) -> bool {
    let t = code(line).trim_start();
    let t = t
        .strip_prefix("pub(crate) ")
        .or_else(|| t.strip_prefix("pub "))
        .unwrap_or(t);
    t.starts_with("fn ") && (t.ends_with(';') || t.ends_with('{'))
}

/// For each line, whether it is test code: everything from the first `#[cfg(test)]` at the left margin.
pub fn test_lines(lines: &[&str]) -> Vec<bool> {
    let first = lines
        .iter()
        .position(|l| l.starts_with("#[cfg(test)]"))
        .unwrap_or(lines.len());
    (0..lines.len()).map(|i| i >= first).collect()
}

/// The unmarked blocking-call lines of one file, outside its test code: (zero-based index, text).
fn unmarked(lines: &[&str], calls: &[&[&str]]) -> Vec<(usize, String)> {
    let in_test = test_lines(lines);
    let mut hits = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if in_test[i] || line.trim_start().starts_with("//") || is_declaration(line) {
            continue;
        }
        if calls.iter().any(|c| c.iter().any(|p| line.contains(p))) && !marked(lines, i) {
            hits.push((i, line.trim().to_string()));
        }
    }
    hits
}

/// The indexes `unmarked` reports for `lines`.
fn hits(lines: &[&str]) -> Vec<usize> {
    let hits = unmarked(lines, &[WAITS]);
    hits.into_iter().map(|(i, _)| i).collect()
}

#[test]
fn the_scan_flags_an_unmarked_call_and_passes_a_marked_one() {
    let bad = ["fn f() {", "    let s = std::fs::read(p);", "}"];
    assert_eq!(hits(&bad), [1]);
    let ok = [
        "fn f() {",
        "    let s = std::fs::read(p); // sync-ok: one small file at start",
        "}",
    ];
    assert!(hits(&ok).is_empty());
    let above = [
        "fn f() {",
        "    // sync-ok: a user click, one small file",
        "    let s = std::fs::read(p);",
        "}",
    ];
    assert!(hits(&above).is_empty());
    let in_a_test = [
        "#[cfg(test)]",
        "mod t {",
        "    fn g() { std::fs::read(p); }",
        "}",
    ];
    assert!(hits(&in_a_test).is_empty());
    // A trait method's signature is a declaration, not a call; a body on the same line is scanned.
    assert!(hits(&["    fn wait(&self, f: &std::fs::File) -> bool;"]).is_empty());
    assert_eq!(hits(&["fn g() { std::fs::read(p); }"]), [0]);
}

/// Audit 475-38: the marker of the next call passed the call above it.
#[test]
fn a_marker_counts_for_its_own_statement_only() {
    let next = ["a.join();", "b.join(); // sync-ok: the thread has ended"];
    assert_eq!(hits(&next), [0]);
    let chain = [
        "let r = a",
        "    .join()",
        "    .unwrap_or(0); // sync-ok: the thread has ended",
    ];
    assert!(hits(&chain).is_empty());
}
