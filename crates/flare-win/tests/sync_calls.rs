//! Scan: a blocking call in `src` (outside test code) must say why it is allowed (rule 34).

#[path = "../../sync_scan.rs"]
mod sync_scan;

fn scan() -> sync_scan::Scan {
    sync_scan::Scan {
        calls: &[sync_scan::OPENS, sync_scan::WAITS],
        roots: vec![sync_scan::src()],
        skip_dirs: &["bin"],
        skip_files: &["fake.rs"],
    }
}

#[test]
fn no_unmarked_blocking_calls_in_src() {
    scan().no_unmarked_calls();
}

#[test]
fn every_sync_ok_has_a_reason() {
    scan().every_mark_has_a_reason();
}

/// Every Win32 call Flare makes on the UI thread here (DWM and the ntdll version read) returns in
/// microseconds and says so: a `// sync-ok:` marker within five lines above it or three below
/// (Task 32; the calls are cosmetic, rule 74).
#[test]
fn every_dwm_and_version_call_says_it_returns_at_once() {
    const CALLS: &[&str] = &[
        "DwmSetWindowAttribute(",
        "DwmGetWindowAttribute(",
        "DwmExtendFrameIntoClientArea(",
        "RtlGetVersion(",
    ];
    let mut bad = Vec::new();
    for f in scan().files() {
        let text = sync_scan::read(&f);
        let lines: Vec<&str> = text.lines().collect();
        let in_test = sync_scan::test_lines(&lines);
        for (i, line) in lines.iter().enumerate() {
            if in_test[i] {
                continue;
            }
            let code = line.split("//").next().unwrap_or("");
            if !CALLS.iter().any(|c| code.contains(c)) {
                continue;
            }
            let before = &lines[i.saturating_sub(5)..i];
            let after = &lines[i + 1..(i + 4).min(lines.len())];
            let marked = line.contains(sync_scan::MARK)
                || before
                    .iter()
                    .chain(after.iter())
                    .any(|l| l.contains(sync_scan::MARK));
            if !marked {
                bad.push(format!("{}:{}: {}", sync_scan::rel(&f), i + 1, line.trim()));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "DWM or version calls without a `// sync-ok:` marker:\n{}",
        bad.join("\n")
    );
}
