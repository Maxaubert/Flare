//! M9 Task 28: the release workflow and the release scripts (their shape, read as text).
//!
//! These tests read `.github/workflows/release.yml` and `tools/release/*.ps1` as text. They do not run
//! them: the workflow runs on a Windows runner, and the scripts need vpk.

use std::fs;
use std::path::PathBuf;

const WF: &str = ".github/workflows/release.yml";
const PACK: &str = "tools/release/pack.ps1";
const NOTES: &str = "tools/release/notes.ps1";
const VERIFY: &str = "tools/release/verify-pack.ps1";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn read(rel: &str) -> String {
    fs::read_to_string(root().join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
        // A Windows checkout may hold CRLF (core.autocrlf); the tests split on "\n".
        .replace("\r\n", "\n")
}

fn at(s: &str, needle: &str) -> usize {
    s.find(needle)
        .unwrap_or_else(|| panic!("missing in the file: {needle:?}"))
}

/// The text of the `jobs:` section.
fn jobs(wf: &str) -> &str {
    wf.split("\njobs:\n").nth(1).expect("a jobs: section")
}

/// The step blocks of the one job, each starting at its `      - ` line. Index 0 is the text before the first step.
fn step_blocks(wf: &str) -> Vec<String> {
    let body = jobs(wf).split("    steps:\n").nth(1).expect("steps:");
    format!("\n{body}")
        .split("\n      - ")
        .map(str::to_string)
        .collect()
}

#[test]
fn release_yml_runs_on_windows_latest_and_on_pushes_to_main() {
    let wf = read(WF);
    assert!(wf.contains("runs-on: windows-latest"));
    assert!(wf.contains("on:\n  push:\n    branches: [main]"));
    assert!(
        !wf.contains("pull_request"),
        "a release never runs on a pull request"
    );
}

#[test]
fn it_has_one_job_and_the_release_concurrency_group_without_cancel() {
    let wf = read(WF);
    let job_names: Vec<&str> = jobs(&wf)
        .lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   ") && l.trim_end().ends_with(':'))
        .collect();
    assert_eq!(
        job_names,
        vec!["  release:"],
        "exactly one job, named release"
    );
    assert!(wf.contains("group: release-main"));
    assert!(wf.contains("cancel-in-progress: false"));
    assert!(!wf.contains("cancel-in-progress: true"));
}

#[test]
fn every_step_after_the_version_check_is_guarded_by_fresh() {
    let wf = read(WF);
    let blocks = step_blocks(&wf);
    let ver = blocks
        .iter()
        .position(|b| b.contains("id: ver"))
        .expect("the version check step");
    assert_eq!(ver, 2, "only the checkout runs before the version check");
    for block in &blocks[ver + 1..] {
        let head = block.lines().next().unwrap_or("");
        assert!(
            block.contains("if: steps.ver.outputs.fresh == 'true'"),
            "step not guarded by fresh: {head}"
        );
    }
}

#[test]
fn the_gates_run_before_the_pack() {
    let wf = read(WF);
    let pack = at(&wf, "tools/release/pack.ps1");
    for gate in [
        "cargo fmt --check",
        "cargo clippy",
        "cargo nextest run",
        "cargo deny check",
    ] {
        assert!(at(&wf, gate) < pack, "{gate} must run before the pack");
    }
}

#[test]
fn the_pack_flags_are_the_d8_flags() {
    let pack = read(PACK);
    for flag in [
        "--packId Flare",
        "--packTitle Flare",
        "--packAuthors Max",
        "--mainExe Flare.exe",
        "--icon",
        "--shortcuts StartMenuRoot",
        "--aumid com.flare.terminal",
        "--runtime win-x64",
        "--channel win",
        "--delta BestSpeed",
        "--releaseNotes",
        "--packDir $Stage",
        "--outputDir $Out",
    ] {
        assert!(pack.contains(flag), "pack.ps1 lacks {flag}");
    }
    assert!(
        pack.contains("crates\\flare-agent\\claude-plugin"),
        "the plugin is staged from crates\\flare-agent\\claude-plugin"
    );
    assert!(
        pack.contains("'claude-plugin'"),
        "the plugin lands as claude-plugin"
    );
    // Rules 1580 and 1604: the whole folder is copied, and the package check needs the hooks modules hooks.json names.
    assert!(pack.contains("Copy-Item -Recurse -LiteralPath $plugin"));
    for module in ["flare.ts", "context.ts", "login.ts"] {
        assert!(
            read(VERIFY).contains(&format!("'current/claude-plugin/hooks/{module}'")),
            "verify-pack.ps1 requires {module}"
        );
    }
    assert!(pack.contains("crates\\flare-term\\bundled\\x64"));
    assert!(pack.contains("exit $LASTEXITCODE"));
}

#[test]
fn vpk_is_pinned_to_the_crate_version() {
    let cargo = read("Cargo.toml");
    let line = cargo
        .lines()
        .find(|l| l.starts_with("velopack = "))
        .expect("a velopack line in the workspace");
    let start = line.find("\"=").expect("an exact velopack pin") + 2;
    let end = line[start..].find('"').expect("the pin's closing quote") + start;
    let pin = &line[start..end];
    let wf = read(WF);
    assert!(
        wf.contains(&format!("VPK_VERSION: {pin}")),
        "the workflow pins vpk {pin}"
    );
    assert!(wf.contains("--version $env:VPK_VERSION"));
}

#[test]
fn live_updates_follow_the_repository_variable_and_nothing_else() {
    let wf = read(WF);
    assert_eq!(
        wf.matches("vars.").count(),
        1,
        "one repository variable only"
    );
    assert!(wf.contains("vars.FLARE_LIVE_UPDATES"));
    let build = at(&wf, "      - name: Build\n");
    let notes = at(&wf, "      - name: Release notes\n");
    for (i, _) in wf.match_indices("live-updates") {
        assert!(
            build < i && i < notes,
            "live-updates appears only in the Build step"
        );
    }
}

#[test]
fn live_updates_need_a_public_repository() {
    let wf = read(WF);
    let build = at(&wf, "      - name: Build\n");
    let notes = at(&wf, "      - name: Release notes\n");
    let step = &wf[build..notes];
    assert!(step.contains("gh repo view"));
    assert!(step.contains("--json visibility"));
    assert!(step.contains("$vis -ne 'PUBLIC'"));
    // Review fix: a line scan of `default = [...]` missed a multi-line list and a dependency line
    // that turns the feature on (`flare-update = { .., features = ["live-updates"] }`). The step
    // asks Cargo's own feature resolution instead.
    assert!(step.contains("cargo metadata --format-version 1"));
    assert!(step.contains("$_.features -contains 'live-updates'"));
    assert!(
        !step.contains("Select-String"),
        "no line scan of the manifests"
    );
    let throw = step
        .find("throw \"the updater is switched on")
        .expect("the refusal throws");
    let cargo_build = step.find("cargo build --release").expect("the build line");
    assert!(throw < cargo_build, "the refusal comes before cargo build");
}

#[test]
fn the_release_goes_to_this_repository_only() {
    let wf = read(WF);
    let prefix = "https://github.com/${{ github.repository }}";
    for (i, _) in wf.match_indices("--repoUrl ") {
        let after = wf[i + "--repoUrl ".len()..].trim_start_matches('"');
        assert!(
            after.starts_with(prefix),
            "--repoUrl must be this repository"
        );
    }
    for (i, _) in wf.match_indices("github.com/") {
        assert!(
            wf[i..].starts_with("github.com/${{ github.repository }}"),
            "every github.com link names this repository"
        );
    }
    for other in ["Maxaubert", "loftspace", "arkivert", "PrismTerminal"] {
        assert!(
            !wf.contains(other),
            "no other repository in the workflow: {other}"
        );
    }
    assert_eq!(wf.matches("vpk download github").count(), 1);
    assert_eq!(wf.matches("vpk upload github").count(), 1);
}

#[test]
fn no_secret_other_than_the_github_token() {
    let wf = read(WF);
    assert!(!wf.contains("secrets."), "no repository secret");
    let allowed = [
        "github.token",
        "github.repository",
        "github.sha",
        "steps.ver.outputs.version",
        "vars.FLARE_LIVE_UPDATES",
    ];
    for expr in wf.split("${{").skip(1) {
        let inner = expr.split("}}").next().unwrap_or("").trim();
        assert!(allowed.contains(&inner), "unexpected expression: {inner}");
    }
}

// ---- 2026-11-11: no side-by-side install with Prism Terminal (regression rule 1183) ----

/// Every workflow file, as (relative path, text).
fn workflows() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = fs::read_dir(root().join(".github/workflows"))
        .expect("the workflows folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
        .map(|p| {
            let rel = format!(
                ".github/workflows/{}",
                p.file_name().unwrap().to_string_lossy()
            );
            let text = read(&rel);
            (rel, text)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn no_workflow_downloads_the_reference_app_or_needs_a_token_for_it() {
    // The owner removed the side-by-side check (2026-11-11): no CI step installs the reference app, reads
    // its private repository or needs a token for it.
    let wfs = workflows();
    assert!(wfs.iter().any(|(p, _)| p == WF), "release.yml is read");
    assert!(
        !root().join(".github/workflows/installer-e2e.yml").exists(),
        "installer-e2e.yml only ran the side-by-side test"
    );
    let repo = ["arkivert/", "Prism", "Terminal"].concat();
    for (path, wf) in &wfs {
        for word in [
            repo.as_str(),
            "FLARE_RELEASE_TOKEN",
            "PRISM_RELEASE_TOKEN",
            "side_by_side",
        ] {
            assert!(!wf.contains(word), "{path} names {word}");
        }
    }
    assert!(
        !root().join("tools/e2e/tests/side_by_side.rs").exists(),
        "the side-by-side test is gone"
    );
}

#[test]
fn actions_are_pinned_to_major_tags_that_exist() {
    let wf = read(WF);
    let allowed = [
        "actions/checkout@v7",
        "actions/setup-dotnet@v6",
        "Swatinem/rust-cache@v2",
        "taiki-e/install-action@v2",
        "actions/upload-artifact@v7",
    ];
    let used: Vec<String> = wf
        .lines()
        .filter_map(|l| {
            let t = l.trim().trim_start_matches("- ");
            // `owner/name@<40-hex sha> # vN.N.N` (A4 L61, audit 2026-11-21 #16): the allow-list names the action and
            // its major, so a Dependabot bump inside the major keeps passing.
            let spec = t.strip_prefix("uses: ")?;
            let (action, rest) = spec.split_once('@')?;
            let major = rest.split_once("# ")?.1.trim().split('.').next()?;
            Some(format!("{action}@{major}"))
        })
        .collect();
    assert_eq!(used.len(), allowed.len(), "every action use is listed");
    for u in used {
        assert!(allowed.contains(&&*u), "unexpected action: {u}");
    }
}

#[test]
fn no_em_dash_in_any_release_file() {
    let dash = char::from_u32(0x2014).expect("the em dash");
    for rel in [WF, PACK, NOTES, VERIFY] {
        assert!(!read(rel).contains(dash), "em dash in {rel}");
    }
}

// M8 Task 33: the speech engine and the Parakeet host ship beside Flare.exe.

const FETCH: &str = "tools/fetch-whisper.ps1";
const LICENSE_WHISPER: &str = "LICENSE-whisper.cpp.txt";
const README: &str = "README.md";
const NOTICES: &str = "THIRD-PARTY-NOTICES.md";

/// The quoted items of a PowerShell array `$name = @( ... )`, in order. The arrays hold no parentheses.
fn ps_array(src: &str, name: &str) -> Vec<String> {
    let head = format!("${name} = @(");
    let start = src
        .find(&head)
        .unwrap_or_else(|| panic!("no ${name} array"))
        + head.len();
    let end = start
        + src[start..]
            .find(')')
            .expect("the array's closing parenthesis");
    src[start..end]
        .split([',', '\n'])
        .map(|s| s.trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn the_dictation_seam_ships_the_engine_folder_and_the_parakeet_host() {
    let pack = read(PACK);
    assert!(
        pack.contains("Source = 'vendor/whisper'; Name = 'whisper'"),
        "the engine folder is packed beside the app as whisper\\"
    );
    assert!(
        pack.contains("flare-parakeet-host.exe"),
        "the Parakeet host is packed beside Flare.exe"
    );
    assert!(!pack.contains("SEAM M8"), "the M8 seam is filled in");
}

#[test]
fn the_package_ships_the_mcp_server_beside_the_app_and_every_packing_workflow_builds_it() {
    // Surfaces stage 2: the app finds `flare-mcp.exe` next to itself and gives every shell its path
    // (`FLARE_MCP_EXE`); the bundled plugin names it. A package without it would give Claude a server
    // that cannot start.
    let pack = read(PACK);
    assert!(
        pack.contains("'flare-mcp.exe'"),
        "pack.ps1 copies flare-mcp.exe"
    );
    assert!(
        read(VERIFY).contains("current/flare-mcp.exe"),
        "verify-pack.ps1 requires it in the portable zip"
    );
    for wf in [WF, ".github/workflows/update-e2e.yml"] {
        assert!(
            read(wf).contains("cargo build --release -p flare-mcp"),
            "{wf} builds the MCP server before it packs"
        );
    }
}

/// Android plan PR A6: the emu host (`flare-emu-host.exe`) and the agent helper jar ship beside Flare.exe, where the app
/// (from PR A4) and the emu host look for them. Every packing workflow builds the emu host first, the stage script
/// copies both, and the release runs the packed emu host's self-test: a release build has no repository copy of the
/// jar, so only that run shows it finds the packed one with the hash it expects (rule 1369).
#[test]
fn the_package_ships_the_emu_host_and_the_agent_jar_beside_the_app() {
    let pack = read(PACK);
    assert!(
        pack.contains("'flare-emu-host.exe'"),
        "pack.ps1 copies flare-emu-host.exe"
    );
    assert!(
        pack.contains("crates\\flare-device\\assets\\flare-agent.jar"),
        "pack.ps1 copies the checked-in jar"
    );
    assert!(pack.contains("(Join-Path $Stage 'flare-agent.jar')"));
    let verify = read(VERIFY);
    for need in ["'current/flare-emu-host.exe'", "'current/flare-agent.jar'"] {
        assert!(verify.contains(need), "verify-pack.ps1 requires {need}");
    }
    for wf in [WF, ".github/workflows/update-e2e.yml"] {
        let text = read(wf);
        let build = at(&text, "cargo build --release -p flare-emu-host");
        assert!(
            build < at(&text, "./tools/release/pack.ps1"),
            "{wf} builds the emu host before it packs"
        );
    }
    let update = read(".github/workflows/update-e2e.yml");
    let line = update
        .lines()
        .find(|l| l.contains("-p flare-emu-host"))
        .expect("the update workflow builds the emu host");
    assert!(line.contains("--target-dir target-update"), "{line}");
    let stage = read("tools/stage-install.ps1");
    assert!(stage.contains("$files['flare-emu-host.exe'] = Join-Path $Bin 'flare-emu-host.exe'"));
    assert!(stage.contains(
        "$files['flare-agent.jar'] = Join-Path $Repo 'crates\\flare-device\\assets\\flare-agent.jar'"
    ));
    // The names the app and the emu host look for.
    let names = read("crates/flare-win/src/names.rs");
    assert!(names.contains("pub const EMU_HOST_EXE: &str = \"flare-emu-host.exe\";"));
    assert!(names.contains("pub const AGENT_JAR: &str = \"flare-agent.jar\";"));
    assert!(read("crates/flare-emu-host/src/agent.rs").contains("dir.join(\"flare-agent.jar\")"));
    // The packed emu host's self-test runs after the pack, from the folder the pack staged.
    let wf = read(WF);
    assert!(wf.contains("-Out Releases -Stage \"$env:RUNNER_TEMP\\flare-stage\""));
    let test = at(
        &wf,
        "& \"$env:RUNNER_TEMP\\flare-stage\\flare-emu-host.exe\" --self-test",
    );
    assert!(test > at(&wf, "./tools/release/pack.ps1"));
    assert!(test < at(&wf, "./tools/release/verify-pack.ps1"));
    assert!(wf[test..].contains("exit $rc"));
}

#[test]
fn no_fake_binary_is_packed() {
    let pack = read(PACK);
    for fake in [
        "fake-whisper-server",
        "fake-parakeet-cli",
        "fake-parakeet-host",
        "fake_",
    ] {
        assert!(!pack.contains(fake), "pack.ps1 names a stand-in: {fake}");
    }
}

#[test]
fn the_package_never_names_the_models_folder() {
    // O14: the models folder is %LOCALAPPDATA%\FlareDictation; the installer and the packer never touch it,
    // so an uninstall keeps the downloaded models (M8 Task 33).
    for rel in [PACK, VERIFY] {
        let text = read(rel);
        assert!(
            !text.contains("FlareDictation"),
            "{rel} names the models folder"
        );
        assert!(
            !text.contains("LOCALAPPDATA"),
            "{rel} reaches into LOCALAPPDATA"
        );
    }
}

#[test]
fn the_engine_folder_holds_the_fifteen_files_the_runtime_and_the_notice() {
    let fetch = read(FETCH);
    let files = ps_array(&fetch, "Files");
    let runtime = ps_array(&fetch, "Runtime");
    assert_eq!(files.len(), 15, "the fifteen engine files");
    assert_eq!(runtime.len(), 4, "the four Microsoft runtime DLLs");
    assert!(
        fetch.contains(&format!("'{LICENSE_WHISPER}'")),
        "the notice is written into the engine folder"
    );
    let notice = read(LICENSE_WHISPER);
    assert!(notice.contains("MIT License"), "whisper.cpp is MIT");
    assert!(
        notice.contains("ggml"),
        "the notice names its copyright holders"
    );
    assert!(!notice.contains(char::from_u32(0x2014).expect("the em dash")));
}

/// Rule 1485: the CPU temperature helper ships beside Flare.exe (Flare starts it elevated only when the person installs
/// the helper). Every packing workflow builds it before it packs, the stage script copies it, CI and the release run its
/// self-test (the release from the packed folder), and the notices name the PawnIO module it embeds and the PawnIO
/// installer it may download, with their pins.
#[test]
fn the_package_ships_the_cpu_temperature_helper_beside_the_app() {
    let pack = read(PACK);
    assert!(
        pack.contains("(Join-Path $Stage 'flare-temp-helper.exe')"),
        "pack.ps1 copies flare-temp-helper.exe"
    );
    assert!(read(VERIFY).contains("'current/flare-temp-helper.exe'"));
    for wf in [WF, ".github/workflows/update-e2e.yml"] {
        let text = read(wf);
        let build = at(&text, "cargo build --release -p flare-temp-helper");
        assert!(
            build < at(&text, "./tools/release/pack.ps1"),
            "{wf} builds the helper before it packs"
        );
    }
    let update = read(".github/workflows/update-e2e.yml");
    let line = update
        .lines()
        .find(|l| l.contains("-p flare-temp-helper"))
        .expect("the update workflow builds the helper");
    assert!(line.contains("--target-dir target-update"), "{line}");
    let stage = read("tools/stage-install.ps1");
    assert!(
        stage.contains("$files['flare-temp-helper.exe'] = Join-Path $Bin 'flare-temp-helper.exe'")
    );
    let wf = read(WF);
    let test = at(
        &wf,
        "& \"$env:RUNNER_TEMP\\flare-stage\\flare-temp-helper.exe\" --self-test",
    );
    assert!(test > at(&wf, "./tools/release/pack.ps1"));
    assert!(test < at(&wf, "./tools/release/verify-pack.ps1"));
    assert!(
        read(".github/workflows/ci.yml")
            .contains("cargo run --locked -p flare-temp-helper -- --self-test")
    );
    let pins = read("crates/flare-temp-helper/src/pins.rs");
    let module = read("crates/flare-temp-helper/src/pawnio.rs");
    for notices in [read(NOTICES), read("about.hbs")] {
        assert!(notices.contains("PawnIO.Modules 0.2.12"));
        assert!(notices.contains("LGPL-2.1"));
        assert!(notices.contains("https://github.com/namazso/PawnIO.Modules"));
        for hash in [
            "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91",
            "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032",
        ] {
            assert!(notices.contains(hash), "the notices name {hash}");
            assert!(
                pins.contains(hash) || module.contains(hash),
                "the code pins {hash}"
            );
        }
    }
    assert!(
        read("crates/flare-temp-helper/module/COPYING-LGPL-2.1.txt")
            .contains("LESSER GENERAL PUBLIC LICENSE")
    );
}

#[test]
fn the_notices_and_the_readme_name_every_new_dependency() {
    let readme = read(README);
    for line in [
        "`libloading` 0.8.9",
        "`ureq` 3.4.2",
        "`zip` 9.0.5",
        "whisper.cpp",
        "Mermaid 11.17.2",
    ] {
        assert!(readme.contains(line), "README.md lacks {line}");
    }
    let notices = read(NOTICES);
    for entry in [
        "libloading 0.8.9",
        "ureq 3.4.2",
        "zip 9.0.5",
        "whisper.cpp engine b5130",
        "Mermaid 11.17.2",
    ] {
        assert!(
            notices.contains(entry),
            "THIRD-PARTY-NOTICES.md lacks {entry}"
        );
    }
}

// ---- Audit 2026-10-20 (A4: H4, L60, L61) ----

const EMDASH_CHECK: &str = "tools/release/check-no-emdash.sh";
const ADVISORY_GATE: &str = "tools/release/check-advisory-gate.ps1";

#[test]
fn both_workflows_run_the_one_shared_em_dash_script() {
    // H4: release.yml's own copy lacked -I and tripped on three PNGs; one script, called by both.
    let script = read(EMDASH_CHECK);
    assert!(
        script.contains("git grep -I -n"),
        "the shared script must skip binary files (-I)"
    );
    for wf in [WF, ".github/workflows/ci.yml"] {
        let text = read(wf);
        assert!(
            text.contains("bash tools/release/check-no-emdash.sh"),
            "{wf} must call the shared script"
        );
        assert!(
            !text.contains("git grep"),
            "{wf} must not carry its own copy of the check"
        );
    }
}

#[test]
fn every_third_party_action_in_the_release_job_is_pinned_to_a_full_sha() {
    // L61: the job holds contents: write, so a moved tag must not be able to run in it.
    let wf = read(WF);
    let mut seen = 0;
    for line in wf.lines().filter(|l| l.contains("uses:")) {
        let spec = line.split("uses:").nth(1).unwrap().trim();
        let (action, rest) = spec.split_once('@').expect("uses: owner/name@ref");
        let sha = rest.split_whitespace().next().unwrap();
        assert!(
            sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "{action} is not pinned to a full commit SHA: {line}"
        );
        assert!(
            rest.contains("# v"),
            "{action} keeps its version in a comment: {line}"
        );
        seen += 1;
    }
    assert!(seen >= 5, "expected the five actions, saw {seen}");
}

#[test]
fn the_advisory_gate_runs_in_the_release_before_the_updater_can_be_built_in() {
    // L60: the zip 8.6 ignores in deny.toml may not survive into a build with live updates.
    let wf = read(WF);
    assert!(wf.contains("tools/release/check-advisory-gate.ps1"));
    let gate = at(&wf, "tools/release/check-advisory-gate.ps1");
    let build = at(&wf, "cargo build --release -p flare @features");
    assert!(gate < build, "the gate must run before the release build");
    let script = read(ADVISORY_GATE);
    for id in [
        "RUSTSEC-2026-0367",
        "RUSTSEC-2026-0368",
        "RUSTSEC-2026-0369",
        "RUSTSEC-2026-0429",
        "RUSTSEC-2026-0545",
        "RUSTSEC-2026-0546",
        "RUSTSEC-2026-0547",
        "RUSTSEC-2026-0548",
    ] {
        assert!(script.contains(id), "the gate must name {id}");
    }
}

/// Runs `run` until it ends with an exit code, three times at most. `code` is None when a signal killed the process:
/// .NET itself aborted at start on a Mac runner once (signal 6, before any script ran). An exit code is an answer and
/// is never asked for again.
fn until_exited<T>(mut run: impl FnMut() -> T, code: impl Fn(&T) -> Option<i32>) -> T {
    for _ in 0..2 {
        let got = run();
        if code(&got).is_some() {
            return got;
        }
        eprintln!("PowerShell was killed by a signal; once more");
    }
    let got = run();
    assert!(
        code(&got).is_some(),
        "PowerShell was killed by a signal three times"
    );
    got
}

/// The output of a PowerShell command, past a run a signal ended (`until_exited`).
fn ps_output(cmd: &mut std::process::Command) -> std::process::Output {
    let out = until_exited(|| cmd.output().unwrap(), |o| o.status.code());
    eprint!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn only_a_run_a_signal_ended_is_run_again() {
    let run = |codes: &[Option<i32>]| {
        let mut left = codes.iter();
        let got = until_exited(|| *left.next().expect("one run too many"), |c| *c);
        (got, left.len())
    };
    assert_eq!(run(&[None, None, Some(0)]), (Some(0), 0));
    assert_eq!(
        run(&[Some(1), Some(0)]),
        (Some(1), 1),
        "a real failure stays"
    );
    assert!(std::panic::catch_unwind(|| run(&[None, None, None, Some(0)])).is_err());
}

fn pwsh() -> Option<&'static str> {
    ["pwsh", "powershell"].into_iter().find(|p| {
        let mut cmd = std::process::Command::new(p);
        cmd.args(["-NoProfile", "-Command", "exit 0"]);
        // One that does not start (not installed) is an answer too.
        until_exited(
            || cmd.output(),
            |r| r.as_ref().map_or(Some(-1), |o| o.status.code()),
        )
        .is_ok_and(|o| o.status.success())
    })
}

/// Rule 1341: `gh` prints the generated notes as many lines, and PowerShell keeps them as an array. `notes.ps1`
/// joins them with line breaks, so the notes keep their headings and bullets (before, `WriteAllText` joined them with
/// spaces into one line). A fake `gh` stands in for the network.
#[test]
fn the_release_notes_keep_their_line_breaks() {
    let Some(ps) = pwsh() else {
        eprintln!("no PowerShell here");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("notes.md");
    let run = dir.path().join("run.ps1");
    let quote = |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
    fs::write(
        &run,
        format!(
            "function gh {{ $global:LASTEXITCODE = 0; '## What''s changed'; ''; '* one'; '* two' }}\n& {} -Tag v0.0.0 -Out {}\n",
            quote(&root().join(NOTES)),
            quote(&out)
        ),
    )
    .unwrap();
    let ok = ps_output(
        std::process::Command::new(ps)
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&run),
    );
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        "## What's changed\n\n* one\n* two"
    );
}

/// Rule 2031: a release's text is its own section of CHANGELOG.md, and GitHub is not asked for one.
#[test]
fn the_release_notes_are_the_versions_section_of_the_changelog() {
    let Some(ps) = pwsh() else {
        eprintln!("no PowerShell here");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (log, out, run) = (
        dir.path().join("CHANGELOG.md"),
        dir.path().join("notes.md"),
        dir.path().join("run.ps1"),
    );
    fs::write(
        &log,
        "# Changes\n\nIntro\n\n## 1.2.30\n\nOther\n\n## 1.2.3\n\nOne line\n\n- New: a\n- Fixed: b\n\n## 1.2.2\n\nOld\n",
    )
    .unwrap();
    let quote = |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
    fs::write(
        &run,
        format!(
            "function gh {{ throw 'not asked' }}\n& {} -Tag v1.2.3 -Out {} -Changelog {}\n",
            quote(&root().join(NOTES)),
            quote(&out),
            quote(&log)
        ),
    )
    .unwrap();
    let ok = ps_output(
        std::process::Command::new(ps)
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&run),
    );
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        "One line\n\n- New: a\n- Fixed: b"
    );
}

/// Rule 2031: the version in Cargo.toml has a section, so a version bump cannot release without words for the user. Every
/// section fits the update window: one line of its own, then at most 20 lines with their kind, each short enough to be
/// shown whole.
#[test]
fn the_changelog_has_words_for_this_version_and_fits_the_update_window() {
    let log = fs::read_to_string(root().join("CHANGELOG.md")).unwrap();
    let sections: Vec<(&str, &str)> = log
        .split("\n## ")
        .skip(1)
        .map(|s| s.split_once('\n').expect("a body"))
        .collect();
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        sections.iter().any(|(v, _)| v.trim() == version),
        "CHANGELOG.md has no section for {version}"
    );
    for (v, body) in sections {
        let mut lines = body.lines().filter(|l| !l.trim().is_empty());
        let first = lines.next().expect("the release's own line");
        assert!(
            !first.starts_with('-') && first.len() <= 100,
            "{v}: {first}"
        );
        let rest: Vec<&str> = lines.collect();
        assert!(rest.len() <= 20, "{v}: {} lines", rest.len());
        for l in rest {
            assert!(
                ["- New: ", "- Faster: ", "- Fixed: "]
                    .iter()
                    .any(|k| l.starts_with(k))
                    && l.len() <= 160,
                "{v}: {l}"
            );
        }
    }
}

fn run_gate(deny_toml: &str, live: bool) -> i32 {
    let dir = std::env::temp_dir().join(format!(
        "flare-gate-{}-{}",
        std::process::id(),
        deny_toml.len()
    ));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("deny.toml");
    fs::write(&file, deny_toml).unwrap();
    let mut cmd = std::process::Command::new(pwsh().expect("a PowerShell"));
    cmd.args(["-NoProfile", "-File"])
        .arg(root().join(ADVISORY_GATE))
        .arg("-Deny")
        .arg(&file);
    if live {
        cmd.arg("-Live");
    }
    let out = ps_output(&mut cmd);
    let _ = fs::remove_dir_all(&dir);
    out.status.code().expect("an exit code")
}

#[test]
fn the_advisory_gate_fails_only_for_a_live_build_that_still_ignores_zip_advisories() {
    if pwsh().is_none() {
        eprintln!("no PowerShell here; the text tests above still hold");
        return;
    }
    let with = "ignore = [ { id = \"RUSTSEC-2026-0367\", reason = \"x\" } ]\n";
    let without = "ignore = [ { id = \"RUSTSEC-2026-0192\", reason = \"x\" } ]\n";
    assert_ne!(run_gate(with, true), 0, "live + ignores present must fail");
    assert_eq!(
        run_gate(with, false),
        0,
        "updater off: the ignores are allowed"
    );
    assert_eq!(run_gate(without, true), 0, "live + ignores gone passes");
    // The real file: while the updater is off the release must still pass...
    assert_eq!(
        ps_output(
            std::process::Command::new(pwsh().unwrap())
                .args(["-NoProfile", "-File"])
                .arg(root().join(ADVISORY_GATE))
                .arg("-Deny")
                .arg(root().join("deny.toml"))
        )
        .status
        .code(),
        Some(0)
    );
}

/// Whether a manifest line sets `panic` to `abort`, with any spacing and either kind of TOML quotes.
fn sets_panic_abort(line: &str) -> bool {
    let flat: String = line
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .collect();
    flat.contains("panic=abort")
}

#[test]
fn the_panic_scan_sees_every_way_to_write_abort() {
    for line in [
        "panic = \"abort\"",
        "panic='abort'",
        "panic\t=\t'abort'",
        "\"panic\" = \"abort\"",
        "release = { panic = 'abort' }",
    ] {
        assert!(sets_panic_abort(line), "{line}");
    }
    for line in ["panic = \"unwind\"", "lto = \"thin\""] {
        assert!(!sets_panic_abort(line), "{line}");
    }
}

/// Audit 276-1. The two lines are the whole profile: a line added to it is a choice to make here too.
#[test]
fn the_release_profile_is_thin_lto_with_one_codegen_unit_and_panics_still_unwind() {
    let manifest = read("Cargo.toml");
    let lines: Vec<&str> = manifest
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let profile: Vec<&str> = lines
        .iter()
        .copied()
        .skip_while(|l| *l != "[profile.release]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .collect();
    assert_eq!(
        profile,
        ["lto = \"thin\"", "codegen-units = 1"],
        "[profile.release] holds thin LTO and one codegen unit, and nothing else"
    );
    // The whole file, so that another profile or a sub-table cannot bring it in.
    for line in lines {
        assert!(
            !sets_panic_abort(line),
            "Flare catches panics (catch_unwind), so a panic must unwind: {line}"
        );
    }
}
