//! M9 Task 35: a blocking call in the update, diagnostics and shell-verb code says why it may block
//! (rule 34; the M2 scan, widened to M9's modules). The modules are the pure update code, the whole
//! diagnostics crate, and the four flare-win modules that touch the registry, the verb, the verb switch
//! and the packaged check.

#[path = "../../sync_scan.rs"]
mod sync_scan;

/// The files Task 35 covers.
fn scan() -> sync_scan::Scan {
    let crates = sync_scan::repo_root().join("crates");
    let mut roots = vec![sync_scan::src(), crates.join("flare-diag/src")];
    for f in ["registry", "verb", "verb_switch", "packaged"] {
        roots.push(crates.join(format!("flare-win/src/{f}.rs")));
    }
    sync_scan::Scan {
        calls: &[sync_scan::OPENS, sync_scan::WAITS],
        roots,
        skip_dirs: &[],
        skip_files: &[],
    }
}

#[test]
fn no_blocking_call_in_flare_update_without_a_reason() {
    scan().no_unmarked_calls();
}

#[test]
fn every_sync_ok_has_a_reason() {
    scan().every_mark_has_a_reason();
}
