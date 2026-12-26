//! Scan: a blocking call in `src` (outside test code) must say why it is allowed (rule 34). The web host runs on the UI thread; its slow question, the runtime check, runs on a worker. The two calls that cannot leave the UI thread (WebView2 objects are thread-affine to its STA) are listed below and marked, so a new one cannot slip in unseen.

#[path = "../../sync_scan.rs"]
mod sync_scan;

/// The browser's own calls: registry reads, a library load, the data folder and the browser launch happen inside
/// them, on the UI thread's apartment.
const WEBVIEW2: &[&str] = &[
    "CreateCoreWebView2EnvironmentWithOptions(",
    "CreateCoreWebView2Controller(",
];

// `bin` holds the binaries' mains; `probe` is the macOS web host tests' own browser process (it runs in a dev bundle
// for the tests, never in the window, and waits on purpose).
fn scan() -> sync_scan::Scan {
    sync_scan::Scan {
        calls: &[sync_scan::OPENS, sync_scan::WAITS, WEBVIEW2],
        roots: vec![sync_scan::src()],
        skip_dirs: &["bin", "probe"],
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
