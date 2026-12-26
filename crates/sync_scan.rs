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
                if name != "tests" && !self.skip_dirs.contains(&name.as_str()) {
                    self.walk(&p, out);
                }
            } else if name.ends_with(".rs")
                && !is_test_file(&name)
                && !self.skip_files.contains(&name.as_str())
            {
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

/// A unit test module in its own file (`tests.rs`, `pairing_tests.rs`); its `#[cfg(test)]` is in the parent file.
fn is_test_file(name: &str) -> bool {
    name == "tests.rs" || name.ends_with("_tests.rs")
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

/// The line without its `//` comment. A `//` right after a `:` is a web address in a string, not a comment: cutting
/// there would lose the `;` that ends the item or the statement, and hide what follows.
fn code(line: &str) -> &str {
    let end = line
        .match_indices("//")
        .map(|(i, _)| i)
        .find(|&i| !line[..i].ends_with(':'))
        .unwrap_or(line.len());
    line[..end].trim_end()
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

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// For each line, whether it is test code: a `#[cfg(test)]` (or `#[cfg(all(test, ...))]`) and the item under it. The
/// code after that item is scanned again.
pub fn test_lines(lines: &[&str]) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if t.starts_with("#[cfg(test)]") || t.starts_with("#[cfg(all(test,") {
            let end = item_end(lines, i);
            out[i..end].fill(true);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// The index after the item that the attribute on line `at` covers. It reads the layout rustfmt gives: an item ends at
/// a `;`, at a `,` or `}` at the attribute's indent, or where the block it opened closes at that indent.
fn item_end(lines: &[&str], at: usize) -> usize {
    let own = indent(lines[at]);
    let mut i = at + 1;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if !(t.is_empty() || t.starts_with("//") || t.starts_with("#[")) {
            break;
        }
        i += 1;
    }
    // The indent of the line whose bracket is still open.
    let mut open: Option<usize> = None;
    while i < lines.len() {
        let depth = indent(lines[i]);
        let mut t = code(lines[i]).trim_start();
        // The lines of a raw string can hold any bracket at any indent: only what follows its end counts.
        let raw = lines[i].split_once("r#\"").map(|(_, rest)| rest);
        if raw.is_some_and(|rest| !rest.contains("\"#")) {
            i += 1;
            while i < lines.len() && !lines[i].contains("\"#") {
                i += 1;
            }
            let last = lines.get(i).and_then(|l| l.split_once("\"#"));
            t = last.map_or("", |(_, rest)| rest.trim());
        }
        i += 1;
        if t.is_empty() {
            continue;
        }
        if let Some(o) = open {
            if depth > o || !t.starts_with(['}', ')', ']']) {
                continue;
            }
            open = None;
        }
        if t.ends_with(['{', '(', '[']) {
            open = Some(depth);
        } else if t.ends_with(';') || (depth == own && t.ends_with([',', '}'])) {
            return i;
        } else if depth < own {
            return i - 1;
        }
    }
    lines.len()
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

/// Audit 475-66: the scan stopped at the file's first `#[cfg(test)]`, so a test-only `use` at the top hid every call
/// below it.
#[test]
fn the_scan_goes_on_after_a_test_only_item() {
    let after_a_use = [
        "#[cfg(test)]",
        "use std::rc::Rc;",
        "fn f() {",
        "    let s = std::fs::read(p);",
        "}",
    ];
    assert_eq!(hits(&after_a_use), [3]);
    let wrapped = [
        "#[cfg(test)]",
        "use a::{",
        "    B,",
        "};",
        "#[cfg(test)]",
        "static S: Mutex<u8> =",
        "    Mutex::new(0);",
        "std::fs::read(p);",
    ];
    assert_eq!(hits(&wrapped), [7]);
    let field = [
        "struct S {",
        "    #[cfg(test)]",
        "    a: u8,",
        "    b: std::fs::File,",
        "}",
    ];
    assert_eq!(hits(&field), [3]);
    let address = [
        "#[cfg(test)]",
        "const U: &str = \"https://x.test\";",
        "fn f() {",
        "    std::fs::read(p);",
        "}",
    ];
    assert_eq!(hits(&address), [3]);
    // The test module itself is left out to its last line, whatever its raw strings hold.
    let module = [
        "#[cfg(test)]",
        "#[path = \"x_tests.rs\"]",
        "mod tests;",
        "#[cfg(all(test, windows))]",
        "mod more {",
        "    const J: &str = r#\"{",
        "}\"#;",
        "    fn g(",
        "        p: &Path,",
        "    ) {",
        "        std::fs::read(p);",
        "    }",
        "}",
        "std::fs::read(p);",
    ];
    assert_eq!(hits(&module), [13]);
}

/// Audit 475-38: the marker of the next call passed the call above it.
#[test]
fn a_marker_counts_for_its_own_statement_only() {
    let next = ["a.join();", "b.join(); // sync-ok: the thread has ended"];
    assert_eq!(hits(&next), [0]);
    let address = [
        "std::fs::write(p, \"https://x.test\");",
        "b.join(); // sync-ok: the thread has ended",
    ];
    assert_eq!(hits(&address), [0]);
    let chain = [
        "let r = a",
        "    .join()",
        "    .unwrap_or(0); // sync-ok: the thread has ended",
    ];
    assert!(hits(&chain).is_empty());
}
