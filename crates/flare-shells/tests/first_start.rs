//! Rule 1827 against the real shells of this PC: the start line of `flare open <folder> --claude` hands a stand-in named
//! `claude` exactly the message it was given, runs nothing in it, and leaves no variable behind. The stand-in is a small
//! program of its own (a batch file would read the message as commands itself, which is the thing under test). The macOS
//! shells have the same test beside their scripts (`macos/integration.rs`).
#![cfg(windows)]

use flare_shells::first::{FirstStart, with_first};
use flare_shells::list::ShellDef;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Writes one line per argument, in hex, then one per Flare variable it still sees.
const STAND_IN: &str = r#"
use std::fmt::Write;
fn main() {
    let mut out = String::new();
    for a in std::env::args().skip(1) {
        out.push_str("arg ");
        for b in a.bytes() { let _ = write!(out, "{b:02x}"); }
        out.push('\n');
    }
    for (k, _) in std::env::vars() {
        if k.starts_with("FLARE_FIRST") || k == "FLARE_RESUME_ID" { let _ = writeln!(out, "leak {k}"); }
    }
    std::fs::write(std::env::var("STAND_IN_OUT").unwrap(), out).unwrap();
}
"#;

/// Text a shell, a batch file or a command-line reader could take for more than text.
const HARD: [&str; 22] = [
    "fix the tests",
    "say \"hi there\" and \"\" twice",
    "it's a 'quoted' word",
    "$(New-Item pwned) $env:PATH ${x} $x",
    "`touch pwned` `n `\" done",
    "a; New-Item pwned; b",
    "a & echo x>pwned & b",
    "a && echo x>pwned || c | more",
    "\" & echo x>pwned & \"",
    "100% %PATH% %CD:~0,1% !PATH! ^ ^^",
    "line one\nline two\n\n- four",
    "crlf one\r\ntwo\tthree",
    "- a dash first",
    "--print a flag first",
    "-p x",
    "@args @{a=1} #not a comment <in >out",
    r"ends with a backslash C:\dir\",
    r#"C:\a b\\" \\\" mixed \"#,
    "\"quoted whole\"",
    "  spaces around  ",
    "\u{65e5}\u{672c}\u{8a9e} \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442} \u{e6}\u{f8}\u{e5} \u{1f600}",
    "curly \u{201c}quotes\u{201d} \u{2018}and\u{2019} \u{2013} a\u{a0}b",
];

struct Rig {
    tmp: tempfile::TempDir,
    exe: PathBuf,
}

impl Rig {
    fn new() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("stand_in.rs");
        let exe = tmp.path().join("stand_in.exe");
        std::fs::write(&src, STAND_IN).unwrap(); // sync-ok: test
        let ok = Command::new("rustc") // sync-ok: test
            .args(["--edition", "2021", "-o"])
            .args([&exe, &src])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .expect("rustc");
        assert!(ok.success());
        Rig { tmp, exe }
    }

    /// An empty folder for a `claude` of some kind, and one to run in.
    fn dir(&self, name: &str) -> PathBuf {
        let d = self.tmp.path().join(name);
        std::fs::create_dir_all(&d).unwrap(); // sync-ok: test
        d
    }

    /// Runs `shell`'s start line for `first` with `bin` first on the PATH. The stand-in's lines and what the shell said.
    fn run(
        &self,
        shell: &(&str, PathBuf),
        bin: &Path,
        first: &FirstStart,
    ) -> (Option<Vec<String>>, String) {
        let def = ShellDef {
            id: shell.0.into(),
            name: shell.0.into(),
            exe: shell.1.to_string_lossy().into_owned(),
            args: [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$null = 1",
            ]
            .map(String::from)
            .to_vec(),
        };
        let l = with_first(&def, first).expect("a supported shell");
        let work = self.dir("work");
        let out = self.tmp.path().join("out.txt");
        let _ = std::fs::remove_file(&out); // sync-ok: test
        let sys = std::env::var("SystemRoot").unwrap();
        let said = Command::new(&def.exe) // sync-ok: test
            .args(&l.args)
            .envs(l.env)
            .env("PATH", format!("{};{sys}\\System32", bin.display()))
            .env("PSExecutionPolicyPreference", "Bypass")
            .env("STAND_IN_OUT", &out)
            .current_dir(&work)
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        let left: Vec<_> = std::fs::read_dir(&work).unwrap().collect(); // sync-ok: test
        assert!(left.is_empty(), "{}: the message ran: {left:?}", shell.0);
        let said = String::from_utf8_lossy(&said.stdout).into_owned()
            + &String::from_utf8_lossy(&said.stderr);
        let lines = std::fs::read_to_string(&out) // sync-ok: test
            .ok()
            .map(|t| t.lines().map(str::to_string).collect());
        (lines, said)
    }
}

fn shells() -> Vec<(&'static str, PathBuf)> {
    let sys = std::env::var("SystemRoot").unwrap();
    let pf = std::env::var("ProgramFiles").unwrap();
    [
        ("pwsh", PathBuf::from(pf).join("PowerShell/7/pwsh.exe")),
        (
            "powershell",
            PathBuf::from(sys).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
        ),
    ]
    .into_iter()
    .filter(|(id, p)| {
        let there = p.is_file();
        if !there {
            eprintln!("{id} is not on this machine; skipped");
        }
        there
    })
    .collect()
}

fn args(v: &[&str]) -> Option<Vec<String>> {
    Some(
        v.iter()
            .map(|a| {
                let hex: String = a.bytes().map(|b| format!("{b:02x}")).collect();
                format!("arg {hex}")
            })
            .collect(),
    )
}

/// Every message arrives as one unchanged argument after the name and `--`, through an exe and through npm's `.ps1`.
#[test]
fn every_message_arrives_unchanged_and_runs_nothing() {
    let rig = Rig::new();
    let exe_bin = rig.dir("exe bin");
    std::fs::copy(&rig.exe, exe_bin.join("claude.exe")).unwrap(); // sync-ok: test
    let ps1_bin = rig.dir("ps1 bin");
    std::fs::copy(&rig.exe, ps1_bin.join("node.exe")).unwrap(); // sync-ok: test
    // The shape of npm's shim, with the batch one beside it as npm writes both.
    std::fs::write(
        ps1_bin.join("claude.ps1"),
        "#!/usr/bin/env pwsh\r\n$basedir=Split-Path $MyInvocation.MyCommand.Definition -Parent\r\n& \"$basedir/node$('.exe')\" $args\r\nexit $LASTEXITCODE\r\n",
    )
    .unwrap(); // sync-ok: test
    std::fs::write(ps1_bin.join("claude.cmd"), "@echo ran>wrong\r\n").unwrap(); // sync-ok: test
    let folder = r"C:\w\a & b $(c) 100% it's";
    for sh in shells() {
        for bin in [&exe_bin, &ps1_bin] {
            for m in HARD {
                let first = FirstStart::new(folder, true, Some(m)).unwrap();
                let (got, said) = rig.run(&sh, bin, &first);
                let mut want = args(&["--remote-control=a & b $(c) 100% it's", "--", m]);
                // Windows PowerShell cannot hand a script an argument with a quote in it: the tab says so.
                if sh.0 == "powershell" && *bin == ps1_bin && m.contains('"') {
                    want = None;
                    assert!(said.contains("did not start Claude"), "{said}");
                }
                assert_eq!(got, want, "{} {} {m:?}: {said}", sh.0, bin.display());
            }
        }
        let first = FirstStart::new(folder, false, Some("no remote")).unwrap();
        assert_eq!(rig.run(&sh, &exe_bin, &first).0, args(&["--", "no remote"]));
        let first = FirstStart::new(folder, false, None).unwrap();
        assert_eq!(rig.run(&sh, &exe_bin, &first).0, args(&[]));
    }
}

#[test]
fn the_longest_message_fits_a_command_line() {
    let rig = Rig::new();
    let bin = rig.dir("bin");
    std::fs::copy(&rig.exe, bin.join("claude.exe")).unwrap(); // sync-ok: test
    let m = "\" ".repeat(flare_shells::first::MESSAGE_MAX / 2);
    for sh in shells() {
        let first = FirstStart::new("C:\\w", true, Some(&m)).unwrap();
        assert_eq!(
            rig.run(&sh, &bin, &first).0,
            args(&["--remote-control=w", "--", &m])
        );
    }
}

/// A batch file (alone, or behind a script) reads its arguments as commands: it never gets the message, and the tab says
/// why. With no message it starts, without the folder's name. With no claude at all the tab says so.
#[test]
fn a_batch_file_never_gets_the_message() {
    let rig = Rig::new();
    let batch = rig.dir("batch");
    std::fs::write(
        batch.join("claude.cmd"),
        "@echo ran %*>\"%STAND_IN_OUT%\"\r\n",
    )
    .unwrap(); // sync-ok: test
    let script = rig.dir("script");
    std::fs::copy(batch.join("claude.cmd"), script.join("real.cmd")).unwrap(); // sync-ok: test
    std::fs::write(
        script.join("claude.ps1"),
        "& \"$PSScriptRoot\\real.cmd\" $args\r\n",
    )
    .unwrap(); // sync-ok: test
    let none = rig.dir("none");
    for sh in shells() {
        let first = FirstStart::new("C:\\a & b", true, Some("\" & echo x>pwned & \"")).unwrap();
        for bin in [&batch, &script] {
            let (got, said) = rig.run(&sh, bin, &first);
            assert_eq!(got, None, "{}", sh.0);
            assert!(said.contains("did not start Claude"), "{said}");
        }
        let quiet = FirstStart::new("C:\\a & b", true, None).unwrap();
        let (got, said) = rig.run(&sh, &batch, &quiet);
        assert_eq!(got, Some(vec!["ran --remote-control".into()]), "{said}");
        let (got, said) = rig.run(&sh, &none, &first);
        assert_eq!(got, None);
        assert!(said.contains("found no claude program"), "{said}");
    }
}
