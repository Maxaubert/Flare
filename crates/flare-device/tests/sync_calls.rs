//! Scan: a blocking call in `src` (outside test code) must say why it is allowed (rule 34). The sim host and Flare's side
//! of it block only on their own threads (the request workers, the supervisor, the readers); each such call is marked.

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
