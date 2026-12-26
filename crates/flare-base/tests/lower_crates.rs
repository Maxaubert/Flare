//! Scan: the crates that need only these helpers take them from here, not through the window glue or the
//! settings (audit 312-2).

use std::path::Path;

/// The crate names on the dependency lines of a manifest (`name = ...` or `name.workspace = ...`).
fn dependencies(manifest: &str) -> Vec<&str> {
    let mut in_deps = false;
    let mut out = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_deps = line.ends_with("dependencies]");
        } else if in_deps && !line.starts_with('#') {
            out.extend(line.split(['.', '=', ' ']).next().filter(|n| !n.is_empty()));
        }
    }
    out
}

#[test]
fn the_lower_crates_take_the_shared_helpers_from_flare_base() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for (krate, old) in [
        ("flare-agent", "flare-win"),
        ("flare-diag", "flare-settings"),
        ("flare-mods", "flare-settings"),
        ("flare-surfaces", "flare-settings"),
    ] {
        let manifest = std::fs::read_to_string(crates.join(krate).join("Cargo.toml"))
            .expect("a crate's manifest can be read");
        let deps = dependencies(&manifest);
        assert!(deps.contains(&"flare-base"), "{krate}: {deps:?}");
        assert!(
            !deps.contains(&old),
            "{krate} depends on {old} again: {deps:?}"
        );
    }
}
