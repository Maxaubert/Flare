//! The device hosts' logs go to the profile's diagnostics log folder (rule 1312), where `cargo diag -- --device` reads
//! the end of `sim-host.log`. On a Mac the default profile's is `~/Library/Logs/Flare`, not `<profile>/logs`
//! (`startup::logs_dir_of`, tested there), so a folder joined by hand is never found.

use std::path::Path;

#[test]
fn the_device_hosts_log_where_the_reader_looks() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/appctl/device_glue.rs");
    let text = std::fs::read_to_string(file).expect("device_glue.rs can be read");
    assert!(text.contains("logs.join(\"sim-host.log\")"));
    assert!(text.contains("logs.join(\"emu-host.log\")"));
    assert!(text.contains("let logs = crate::startup::logs_dir_of(profile);"));
    assert!(!text.contains("profile.join(\"logs\")"));
}
