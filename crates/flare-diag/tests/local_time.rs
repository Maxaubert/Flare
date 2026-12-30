//! Issue 478: `diag` prints this computer's local time on a Mac too, not UTC named as if it were local.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

fn crumbs(more: &[&str]) -> String {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let out = Command::new(env!("CARGO_BIN_EXE_diag"))
        .current_dir(fixtures)
        // Half an hour off every whole-hour zone, so the runner's own zone never passes for it.
        .env("TZ", "Asia/Kolkata")
        .args(["--dir", "reader/quiet", "--all", "--kinds", "crumb"])
        .args(more)
        .output()
        .expect("the diag binary starts");
    assert!(out.status.success(), "{:?}", out.status);
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn the_times_are_local_and_utc_only_when_asked() {
    // The line is of 2026-10-17T09:00:01.200Z.
    let local = crumbs(&[]);
    assert!(local.contains("2026-10-17 14:30:01.200"), "{local}");
    let utc = crumbs(&["--utc"]);
    assert!(utc.contains("2026-10-17 09:00:01.200"), "{utc}");
}
