//! The process tree rules for finding an agent under a shell (Task 8; Prism Terminal's agentDetect.ts).
//!
//! Detection walks the process tree under each shell and matches command lines against the agents'
//! PACKAGE signatures and program names, not bare words: this machine's dev folder is literally named
//! "Claude", and a tool touching files there must not light a tab. A bare name counts only as the
//! program itself, the FIRST token (a native `claude.exe` started as `claude --resume`).
//!
//! macOS command lines differ (read off `KERN_PROCARGS2` and joined by `flare_win::procs`): the native
//! `~/.local/bin/claude` and Homebrew's `codex` are their own first token, but an npm or bun install
//! is a `#!/usr/bin/env node` script, and the kernel hands it on as `node /opt/homebrew/bin/claude`.
//! So off Windows the script an interpreter runs counts too (its first argument that is not an
//! option, by its exact lower-case file name), and an app bundle's own executable
//! (`/Applications/Claude.app/Contents/MacOS/Claude`, the desktop app) is never the CLI of that name.

use crate::kinds::DetectedAgent;
use regex::Regex;
use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::sync::LazyLock;

/// One process: its id, its parent's id and its command line (empty when it could not be read).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcRow {
    pub pid: u32,
    pub ppid: u32,
    pub cmd: String,
}

/// The package signatures: where the agents' own code lives, wherever the command line shows it
/// (`node ...\node_modules\@anthropic-ai\claude-code\cli.js`). A folder that merely has such a word
/// in its name never matches: the word must be a package scope, or a folder followed by the
/// agent's entry file.
const PACKAGE_PATTERN: &str = r#"(?i)@anthropic-ai[\\/]claude-code|@openai[\\/]codex|@google[\\/]gemini-cli|(?:^|[\\/"\s])(claude-code|gemini-cli)[\\/](?:cli\.[cm]?js|bin[\\/]|dist[\\/])"#;
const PREFILTER_PATTERN: &str = r"(?i)claude|codex|aider|gemini|agy";

static PACKAGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PACKAGE_PATTERN).expect("PACKAGE_RE"));
static PREFILTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PREFILTER_PATTERN).expect("PREFILTER_RE"));

/// The agent a command line starts or runs, by its program (the FIRST token, bare name or path) or
/// by a package signature. Never by a word somewhere in the arguments: a tool run in a folder named
/// `claude` or `gemini`, or `git -C C:\src\claude status`, is not an agent.
pub fn classify(cmd: &str) -> Option<DetectedAgent> {
    let argv = split_command_line(&without_cmd_quotes(cmd));
    let first = argv
        .first()
        .filter(|a| !(POSIX_RULES && is_bundle_app(a)))
        .map(|a| program_name(a));
    let by_program = first.and_then(agent_named);
    if by_program.is_some() {
        return by_program;
    }
    // macOS: an agent's launcher script under its interpreter (`node /opt/homebrew/bin/claude`).
    if POSIX_RULES && let Some(kind) = script_agent(&argv) {
        return Some(kind);
    }
    // A shim or exe in a later argument (`cmd /c C:\npm\claude.cmd`) counts only when it IS a
    // program file of that name; a folder, a plain word or an option's value never does.
    if let Some(kind) = argv
        .iter()
        .skip(1)
        .filter(|a| !is_option_value(a))
        .find_map(|a| program_file(a))
    {
        return Some(kind);
    }
    let m = PACKAGE_RE.captures(cmd)?;
    let text = m.get(0)?.as_str().to_ascii_lowercase();
    Some(if text.contains("claude-code") {
        DetectedAgent::Claude
    } else if text.contains("codex") {
        DetectedAgent::Codex
    } else {
        DetectedAgent::Other
    })
}

/// The macOS rules ([`script_agent`], [`is_bundle_app`]) apply off Windows only; Windows reads its command
/// lines as it always has.
const POSIX_RULES: bool = cfg!(not(windows));

/// The programs an agent's launcher script runs under on macOS: `#!/usr/bin/env node` (npm, Homebrew's
/// node, bun's global installs), `bun` and `deno` themselves, the shells a wrapper such as
/// `~/.claude/local/claude` is written for, and Python (aider under pipx or uv).
const SCRIPT_HOSTS: [&str; 10] = [
    "node", "nodejs", "bun", "deno", "sh", "bash", "zsh", "dash", "python3", "python",
];

/// Whether `name` (a program's lower-case file name) is one of [`SCRIPT_HOSTS`], or a versioned
/// Python (`python3.12`).
fn is_script_host(name: &str) -> bool {
    SCRIPT_HOSTS.contains(&name)
        || name
            .strip_prefix("python")
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// The agent whose launcher script `argv` runs under an interpreter: the interpreter's first argument
/// that is not an option, named EXACTLY as the agent's program (`/opt/homebrew/bin/claude`,
/// `~/.bun/bin/codex`; `-c claude` too, which runs it). The value of an interpreter option that takes
/// one (`node -r ts-node/register`, `--require x.js`) is not the script, and neither is the `run`
/// subcommand of `deno` and `bun` (`deno run -A /x/claude`). A folder or file with the word in another
/// case (`~/Documents/Claude`) or with an extension (`claude.txt`) never counts, and neither does a
/// later argument (`node build.js claude`). An `npm:` package spec (`deno run -A
/// npm:@anthropic-ai/claude-code`, a `deno install` wrapper) is read by its package signature in
/// [`classify`].
pub fn script_agent(argv: &[String]) -> Option<DetectedAgent> {
    let host = program_name(argv.first()?);
    if !is_script_host(&host) {
        return None;
    }
    let mut rest = argv.iter().skip(1);
    let mut subcommand_seen = false;
    let script = loop {
        let a = rest.next()?;
        if a.starts_with('-') {
            if !a.contains('=') && option_takes_value(&host, a) {
                rest.next();
            }
            continue;
        }
        if !subcommand_seen && (host == "deno" || host == "bun") && a == "run" {
            subcommand_seen = true;
            continue;
        }
        break a;
    };
    let base = script.rsplit('/').next().unwrap_or(script);
    agent_named(base)
}

/// Whether `opt` of interpreter `host` takes the next argument as its value (so that argument is not
/// the script). Only the options a launcher or a wrapper plausibly passes; a value glued on with `=`
/// is handled by the caller.
fn option_takes_value(host: &str, opt: &str) -> bool {
    let list: &[&str] = match host {
        "node" | "nodejs" => &[
            "-r",
            "--require",
            "--import",
            "--loader",
            "--experimental-loader",
            "--env-file",
            "--title",
            "--conditions",
            "-C",
            "--input-type",
            "--inspect-port",
            "--stack-size",
        ],
        "bun" => &["-r", "--preload", "--cwd", "--config", "--env-file"],
        "deno" => &[
            "-c",
            "--config",
            "--import-map",
            "--location",
            "--seed",
            "--cert",
            "--lock",
        ],
        h if h.starts_with("python") => &["-W", "-X", "--check-hash-based-pycs"],
        _ => &[],
    };
    list.contains(&opt)
}

/// An app bundle's own executable whose name is not all lower case (`.../Claude.app/Contents/MacOS/Claude`,
/// the desktop app): never the command-line agent of that name. A CLI shipped inside a bundle keeps its
/// lower-case name (`CodexCLI.app/Contents/MacOS/codex`) and still counts.
pub fn is_bundle_app(arg: &str) -> bool {
    let Some((_, name)) = arg.rsplit_once(".app/Contents/MacOS/") else {
        return false;
    };
    name.chars().any(|c| c.is_uppercase())
}

/// Whether a command line is an AI agent (Claude Code, codex and kin).
pub fn looks_like_agent(cmd: &str) -> bool {
    classify(cmd).is_some()
}

/// `cmd` without the pair of quotes cmd.exe takes off the line after `/c` (`cmd.exe /c ""C:\npm\claude.cmd" -c"`, as
/// PowerShell starts a `.cmd`). Left on, they turn the inner quotes inside out: the shim and its arguments read as one
/// word and the agent is missed. Any other line is returned as it is.
fn without_cmd_quotes(cmd: &str) -> Cow<'_, str> {
    let line = cmd.trim_end();
    if let Some(at) = line.find(" \"\"")
        && let Some(inner) = line[at + 2..].strip_suffix('"')
        && let before = split_command_line(&line[..at])
        && before.first().is_some_and(|p| program_name(p) == "cmd")
        && before
            .last()
            .is_some_and(|a| a.eq_ignore_ascii_case("/c") || a.eq_ignore_ascii_case("/k"))
    {
        return Cow::Owned(format!("{} {inner}", &line[..at]));
    }
    Cow::Borrowed(cmd)
}

/// The arguments of a Windows command line, quotes removed (a program path may hold spaces).
fn split_command_line(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in cmd.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The file name of a path, lower case, without the executable suffix a shell may add.
fn program_name(arg: &str) -> String {
    let base = arg
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(arg)
        .to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".ps1", ".bat"] {
        if let Some(stem) = base.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    base
}

fn agent_named(name: impl AsRef<str>) -> Option<DetectedAgent> {
    match name.as_ref() {
        "claude" => Some(DetectedAgent::Claude),
        "codex" => Some(DetectedAgent::Codex),
        "agy" => Some(DetectedAgent::Agy),
        "aider" | "gemini" => Some(DetectedAgent::Other),
        _ => None,
    }
}

/// An option, or a `name=value` setting (`core.editor=C:\Tools\codex.exe`): the path in it is not what runs. A `=`
/// inside a folder's name (`C:\a=b\claude.cmd`) is not one.
fn is_option_value(arg: &str) -> bool {
    let before_path = arg.split(['\\', '/']).next().unwrap_or(arg);
    arg.starts_with('-') || before_path.contains('=')
}

/// An argument that is an agent's program file: a path ending `.exe`, `.cmd` or `.ps1`.
fn program_file(arg: &str) -> Option<DetectedAgent> {
    let lower = arg.to_ascii_lowercase();
    if ![".exe", ".cmd", ".ps1"].iter().any(|e| lower.ends_with(e)) {
        return None;
    }
    agent_named(program_name(arg))
}

/// The broad word test the process query runs before the strict match above.
pub fn prefilter(cmd: &str) -> bool {
    PREFILTER_RE.is_match(cmd)
}

/// Which agent runs under `root_pid`, if any: Claude wins anywhere in the tree and returns at once;
/// else Codex; else agy; else Other (an agent with nothing to resume). A seen-set survives pid cycles.
pub fn tree_agent_kind(rows: &[ProcRow], root_pid: u32) -> Option<DetectedAgent> {
    let mut kind: Option<DetectedAgent> = None;
    for_each_descendant(rows, root_pid, |child| match classify(&child.cmd) {
        Some(DetectedAgent::Claude) => {
            kind = Some(DetectedAgent::Claude);
            true
        }
        Some(DetectedAgent::Codex) => {
            kind = Some(DetectedAgent::Codex);
            false
        }
        Some(DetectedAgent::Agy) => {
            if kind != Some(DetectedAgent::Codex) {
                kind = Some(DetectedAgent::Agy);
            }
            false
        }
        Some(other) => {
            if kind.is_none() {
                kind = Some(other);
            }
            false
        }
        None => false,
    });
    kind
}

/// Which agent the tab whose shell is `root_pid` runs: [`tree_agent_kind`], and the shell's own process
/// too, which IS the agent after `exec claude` (the pid stays the shell's). The higher of the two wins
/// (Claude, then Codex, then agy, then any other). On Windows the shell's own command line is never
/// read (`flare_win::procs`), so this is `tree_agent_kind` there.
pub fn tab_agent_kind(rows: &[ProcRow], root_pid: u32) -> Option<DetectedAgent> {
    let own = rows
        .iter()
        .find(|r| r.pid == root_pid)
        .and_then(|r| classify(&r.cmd));
    let tree = tree_agent_kind(rows, root_pid);
    match (own, tree) {
        (Some(a), Some(b)) => Some(if rank(a) >= rank(b) { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// The process of the agent `kind` in the tab whose shell is `root_pid`: the shell itself after `exec`, else the first
/// one found under it, nearest first. Dictation uses it as Codex's and agy's identity (2026-12-15 spec, 5.2): a restart
/// is a new process, so held words never go to another agent than the one they waited for.
pub fn tab_agent_pid(rows: &[ProcRow], root_pid: u32, kind: DetectedAgent) -> Option<u32> {
    let own = rows
        .iter()
        .find(|r| r.pid == root_pid)
        .and_then(|r| classify(&r.cmd));
    if own == Some(kind) {
        return Some(root_pid);
    }
    let mut found = None;
    for_each_descendant(rows, root_pid, |child| {
        let hit = classify(&child.cmd) == Some(kind);
        if hit {
            found = Some(child.pid);
        }
        hit
    });
    found
}

/// The order [`tree_agent_kind`] prefers the agents in.
fn rank(kind: DetectedAgent) -> u8 {
    match kind {
        DetectedAgent::Claude => 3,
        DetectedAgent::Codex => 2,
        DetectedAgent::Agy => 1,
        _ => 0,
    }
}

/// macOS: the job in a tab's terminal foreground (`tcgetpgrp`, `fg`) belongs to that tab even when its
/// parent has gone and it hangs off launchd: only a process of the tab's own session can be its
/// foreground job. Such a leader is given the shell as its parent, so the tree walk finds it. Nothing
/// changes when `fg` is the shell, is already in its tree, is 0 or is not in the rows.
pub fn adopt_foreground(rows: &mut [ProcRow], shell: u32, fg: u32) {
    if fg == 0 || shell == 0 || fg == shell {
        return;
    }
    let mut inside = false;
    for_each_descendant(rows, shell, |r| {
        inside = r.pid == fg;
        inside
    });
    if inside {
        return;
    }
    if let Some(row) = rows.iter_mut().find(|r| r.pid == fg) {
        row.ppid = shell;
    }
}

/// Whether any process under `root_pid` looks like an agent.
pub fn tree_has_agent(rows: &[ProcRow], root_pid: u32) -> bool {
    let mut found = false;
    for_each_descendant(rows, root_pid, |child| {
        found = looks_like_agent(&child.cmd);
        found
    });
    found
}

/// Breadth-first walk of the tree under `root`; `visit` returns true to stop the walk early.
fn for_each_descendant(rows: &[ProcRow], root: u32, mut visit: impl FnMut(&ProcRow) -> bool) {
    let mut queue = VecDeque::from([root]);
    let mut seen = HashSet::new();
    while let Some(pid) = queue.pop_front() {
        if !seen.insert(pid) {
            continue; // a reused pid can fake a cycle
        }
        for child in rows.iter().filter(|r| r.ppid == pid) {
            if visit(child) {
                return;
            }
            queue.push_back(child.pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinds::{AgentKind, RESUMABLE_AGENTS};

    const CLAUDE: &str = r#""C:\Program Files\nodejs\node.exe" "C:\Users\Admin\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\cli.js""#;
    const CODEX: &str =
        r#"node "C:\Users\Admin\AppData\Roaming\npm\node_modules\@openai\codex\bin\codex.js""#;

    fn row(pid: u32, ppid: u32, cmd: &str) -> ProcRow {
        ProcRow {
            pid,
            ppid,
            cmd: cmd.to_string(),
        }
    }

    #[test]
    fn matches_claude_code_and_codex_by_their_package_paths() {
        assert!(looks_like_agent(CLAUDE));
        assert!(looks_like_agent(CODEX));
        assert!(looks_like_agent(r#""C:\.local\bin\claude.exe" --resume"#));
        assert!(looks_like_agent(r"C:\npm\claude.cmd"));
    }

    #[test]
    fn does_not_match_a_dev_folder_named_claude() {
        assert!(!looks_like_agent(
            r"node C:\Users\Admin\Documents\Claude\Github\Other\out\main\index.js"
        ));
        assert!(!looks_like_agent(
            r"vitest run C:\Users\Admin\Documents\Claude\Github\Other"
        ));
    }

    #[test]
    fn matches_an_agent_started_by_bare_name_as_the_first_token_only() {
        assert!(looks_like_agent("claude"));
        assert!(looks_like_agent("claude  --resume"));
        assert!(looks_like_agent(r#""claude.exe" -c"#));
        assert!(looks_like_agent("codex resume --last"));
        assert!(!looks_like_agent("git commit -m claude"));
        assert!(!looks_like_agent("notepad claude.txt"));
        assert!(!looks_like_agent("claudette.exe"));
    }

    #[test]
    fn a_path_or_word_in_the_arguments_is_not_an_agent() {
        for cmd in [
            r"node C:\work\claude-code-ui\node_modules\.bin\vite.js dev",
            r#"node "C:\Users\me\Claude Projects\site\node_modules\vite\bin\vite.js""#,
            r"git -C C:\src\claude status",
            r"git -C C:\src\gemini log",
            r"node C:\src\codex\build.js",
            r"python C:\tools\aider\notes.py",
            r"npm run dev --prefix C:\work\claude-code-ui",
            r"git -c core.editor=C:\Tools\codex.exe commit",
            r"tool --editor=C:\x\claude.exe",
        ] {
            assert!(!looks_like_agent(cmd), "{cmd}");
            assert_eq!(classify(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn a_shim_or_exe_argument_is_still_an_agent() {
        assert_eq!(
            classify(r#"cmd.exe /c "C:\npm\claude.cmd" --resume"#),
            Some(DetectedAgent::Claude)
        );
        assert_eq!(
            classify(r"pwsh -File C:\npm\codex.ps1"),
            Some(DetectedAgent::Codex)
        );
        assert_eq!(
            classify(r"cmd.exe /c C:\a=b\claude.cmd"),
            Some(DetectedAgent::Claude)
        );
    }

    /// Rule 1801: PowerShell runs a shim as `cmd.exe /c ""<shim>" <args>"`, one pair of quotes around the whole line.
    #[test]
    fn a_shim_powershell_runs_with_arguments_is_still_an_agent() {
        for cmd in [
            r#"C:\WINDOWS\system32\cmd.exe /c ""C:\npm\claude.cmd" C""#,
            r#"C:\WINDOWS\system32\cmd.exe /c ""C:\npm\claude.cmd" --resume "a b"""#,
            r#""C:\WINDOWS\system32\cmd.exe" /d /s /c ""C:\My Tools\claude.cmd" -c""#,
            r#"C:\WINDOWS\system32\cmd.exe /c ""C:\npm\claude.cmd"""#,
        ] {
            assert_eq!(classify(cmd), Some(DetectedAgent::Claude), "{cmd}");
        }
        for cmd in [
            r#"cmd.exe /c ""C:\npm\vite.cmd" C:\src\claude""#,
            r#"cmd.exe /c ""C:\Claude Projects\build.cmd" claude""#,
            r#"cmd.exe /c """#,
            r#"cmd.exe /c """"#,
        ] {
            assert_eq!(classify(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn agy_is_found_by_its_program_and_never_by_a_word() {
        const AGY: &str = r#""C:\Users\Admin\AppData\Local\agy\bin\agy.exe""#;
        for cmd in [
            "agy",
            "agy.exe",
            "agy -c",
            r#""agy.exe" --conversation 1b2c"#,
            AGY,
            r"C:/tools/agy.exe --model x",
            r#"cmd.exe /c "C:\bin\agy.exe""#,
        ] {
            assert_eq!(classify(cmd), Some(DetectedAgent::Agy), "{cmd}");
        }
        for cmd in [
            "legacy.exe",
            "strategy",
            r"node C:\src\legacy\agy\main.js",
            r"git -C C:\src\agy status",
            "notepad agy.txt",
            "agyle.exe",
        ] {
            assert_eq!(classify(cmd), None, "{cmd}");
        }
        assert!(prefilter(AGY));
        assert_eq!(
            tree_agent_kind(&[row(70, 1, "pwsh.exe"), row(71, 70, AGY)], 70),
            Some(DetectedAgent::Agy)
        );
    }

    #[test]
    fn claude_then_codex_win_over_agy_under_one_shell() {
        let codex_first = [
            row(80, 1, "pwsh.exe"),
            row(81, 80, CODEX),
            row(82, 80, "agy.exe"),
        ];
        assert_eq!(
            tree_agent_kind(&codex_first, 80),
            Some(DetectedAgent::Codex)
        );
        let agy_first = [
            row(80, 1, "pwsh.exe"),
            row(81, 80, "agy.exe"),
            row(82, 80, CODEX),
        ];
        assert_eq!(tree_agent_kind(&agy_first, 80), Some(DetectedAgent::Codex));
        let under_agy = [
            row(80, 1, "pwsh.exe"),
            row(81, 80, "agy.exe"),
            row(82, 81, "claude"),
        ];
        assert_eq!(tree_agent_kind(&under_agy, 80), Some(DetectedAgent::Claude));
        let beside_aider = [
            row(80, 1, "pwsh.exe"),
            row(81, 80, "aider"),
            row(82, 80, "agy.exe"),
        ];
        assert_eq!(tree_agent_kind(&beside_aider, 80), Some(DetectedAgent::Agy));
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_launcher_script_under_its_interpreter_is_the_agent_it_is_named_for() {
        for (argv, want) in [
            (
                vec!["node", "/opt/homebrew/bin/claude"],
                Some(DetectedAgent::Claude),
            ),
            (
                vec![
                    "node",
                    "--no-warnings",
                    "/Users/me/.bun/bin/codex",
                    "resume",
                ],
                Some(DetectedAgent::Codex),
            ),
            (
                vec![
                    "/opt/homebrew/Cellar/node/24.1.0/bin/node",
                    "/usr/local/bin/gemini",
                ],
                Some(DetectedAgent::Other),
            ),
            (
                vec!["/bin/bash", "/Users/me/.claude/local/claude", "--resume"],
                Some(DetectedAgent::Claude),
            ),
            (
                vec![
                    "/Users/me/.local/share/uv/tools/aider-chat/bin/python3.12",
                    "/Users/me/.local/bin/aider",
                ],
                Some(DetectedAgent::Other),
            ),
            (
                vec!["bun", "/Users/me/.bun/bin/agy"],
                Some(DetectedAgent::Agy),
            ),
            (vec!["/bin/sh", "-c", "claude"], Some(DetectedAgent::Claude)),
            // An option's value is not the script; nor is the `run` of deno and bun.
            (
                vec!["node", "--require", "x.js", "/opt/homebrew/bin/claude"],
                Some(DetectedAgent::Claude),
            ),
            (
                vec!["node", "-r", "ts-node/register", "/opt/homebrew/bin/codex"],
                Some(DetectedAgent::Codex),
            ),
            (
                vec!["node", "--import=tsx", "/opt/homebrew/bin/claude"],
                Some(DetectedAgent::Claude),
            ),
            (
                vec!["deno", "run", "-A", "/Users/me/.deno/bin/claude"],
                Some(DetectedAgent::Claude),
            ),
            (
                vec!["bun", "run", "--cwd", "/x", "/Users/me/.bun/bin/codex"],
                Some(DetectedAgent::Codex),
            ),
            (vec!["node", "-r", "claude", "server.js"], None),
            (vec!["deno", "run", "-A", "main.ts", "claude"], None),
            (vec!["node", "run"], None),
            // Not the script: a folder in another case, a file with an extension, a later argument, a
            // program that is no interpreter, a script of another name.
            (vec!["node", "/Users/me/Documents/Claude"], None),
            (vec!["node", "/src/claude.txt"], None),
            (vec!["node", "build.js", "claude"], None),
            (vec!["vim", "/src/claude"], None),
            (vec!["node", "/src/claude-code-ui/vite.js"], None),
            (vec!["python3", "-m", "http.server"], None),
            (vec!["bash", "-c", "cd claude && make"], None),
            (vec!["pythonista", "/x/claude"], None),
        ] {
            assert_eq!(script_agent(&args(&argv)), want, "{argv:?}");
        }
        assert_eq!(script_agent(&[]), None);
    }

    #[test]
    fn an_app_bundles_own_executable_is_not_the_cli_of_its_name() {
        assert!(is_bundle_app(
            "/Applications/Claude.app/Contents/MacOS/Claude"
        ));
        assert!(!is_bundle_app(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"
        ));
        assert!(!is_bundle_app("/Users/me/.local/bin/claude"));
        assert!(!is_bundle_app(r"C:\Program Files\Claude\Claude.exe"));
    }

    #[cfg(not(windows))]
    #[test]
    fn macos_command_lines_are_read_for_the_agent_they_run() {
        // As `flare_win::procs::join_argv` writes them.
        for (cmd, want) in [
            ("claude --resume", Some(DetectedAgent::Claude)),
            ("/Users/me/.local/bin/claude", Some(DetectedAgent::Claude)),
            ("node /opt/homebrew/bin/claude", Some(DetectedAgent::Claude)),
            (
                "node /opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js",
                Some(DetectedAgent::Claude),
            ),
            (
                "/opt/homebrew/lib/node_modules/@openai/codex/node_modules/@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/codex/codex exec",
                Some(DetectedAgent::Codex),
            ),
            ("node /opt/homebrew/bin/codex", Some(DetectedAgent::Codex)),
            // A `deno install` wrapper runs the package spec; its signature names the agent.
            (
                "/opt/homebrew/bin/deno run --allow-all --no-config npm:@anthropic-ai/claude-code --resume",
                Some(DetectedAgent::Claude),
            ),
            (
                "deno run -A npm:@openai/codex@0.40.0",
                Some(DetectedAgent::Codex),
            ),
            (
                "node --require /x/hook.js /opt/homebrew/bin/claude",
                Some(DetectedAgent::Claude),
            ),
            (
                "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex app-server",
                Some(DetectedAgent::Codex),
            ),
            (
                "\"/Users/me/Library/Application Support/x/agy\" -c",
                Some(DetectedAgent::Agy),
            ),
            ("/Applications/Claude.app/Contents/MacOS/Claude", None),
            (
                "\"/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper\" --type=gpu",
                None,
            ),
            (
                "node /Users/me/Documents/Claude/Github/site/node_modules/.bin/vite",
                None,
            ),
            ("git -C /Users/me/Documents/Claude status", None),
            ("-zsh", None),
            ("/bin/zsh -l", None),
        ] {
            assert_eq!(classify(cmd), want, "{cmd}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_its_rules_for_scripts_and_bundles() {
        // Off Windows only: Windows reads a script argument by its extension, as it always has.
        assert_eq!(classify("node C:/npm/claude"), None);
        assert_eq!(
            classify("C:/x/Claude.app/Contents/MacOS/Claude"),
            Some(DetectedAgent::Claude)
        );
    }

    #[test]
    fn a_shell_that_became_the_agent_is_the_agent() {
        // `exec claude`: the shell's own pid now runs claude, with nothing below it.
        assert_eq!(
            tab_agent_kind(&[row(10, 1, "claude --resume")], 10),
            Some(DetectedAgent::Claude)
        );
        // The higher of the shell's own and its tree's.
        assert_eq!(
            tab_agent_kind(&[row(10, 1, "codex"), row(11, 10, CLAUDE)], 10),
            Some(DetectedAgent::Claude)
        );
        assert_eq!(
            tab_agent_kind(&[row(10, 1, "claude"), row(11, 10, CODEX)], 10),
            Some(DetectedAgent::Claude)
        );
        assert_eq!(
            tab_agent_kind(&[row(10, 1, "aider"), row(11, 10, "agy")], 10),
            Some(DetectedAgent::Agy)
        );
        // A shell whose command line was not read (Windows never reads it) is just its tree.
        assert_eq!(
            tab_agent_kind(&[row(10, 1, ""), row(11, 10, CODEX)], 10),
            Some(DetectedAgent::Codex)
        );
        assert_eq!(tab_agent_kind(&[row(10, 1, "")], 10), None);
        assert_eq!(tab_agent_kind(&[], 10), None);
    }

    #[test]
    fn the_foreground_job_of_a_tab_is_adopted_only_when_it_is_outside_the_tree() {
        // 30 is the tab's foreground job; its parent (20) is gone and it hangs off launchd.
        let mut rows = vec![
            row(10, 1, "zsh"),
            row(30, 1, "claude"),
            row(40, 1, "claude"),
        ];
        assert_eq!(tab_agent_kind(&rows, 10), None);
        adopt_foreground(&mut rows, 10, 30);
        assert_eq!(rows[1].ppid, 10);
        assert_eq!(tab_agent_kind(&rows, 10), Some(DetectedAgent::Claude));
        // Another tab's process is never touched by it.
        assert_eq!(rows[2].ppid, 1);
        // Already in the tree, the shell itself, 0 or missing: nothing moves.
        let mut tree = vec![row(10, 1, "zsh"), row(11, 10, "sh"), row(12, 11, "claude")];
        let before = tree.clone();
        for fg in [12, 10, 0, 99] {
            adopt_foreground(&mut tree, 10, fg);
        }
        assert_eq!(tree, before);
    }

    #[test]
    fn does_not_match_plain_shells_and_tools() {
        assert!(!looks_like_agent("pwsh.exe -NoLogo"));
        assert!(!looks_like_agent(
            r"C:\WINDOWS\system32\ping.exe -n 3 127.0.0.1"
        ));
    }

    #[test]
    fn finds_an_agent_anywhere_under_the_shell() {
        let rows = [
            row(10, 1, "pwsh.exe"),
            row(20, 10, "claude"),
            row(30, 20, "some-helper.exe"),
            row(40, 1, "pwsh.exe"),
        ];
        assert!(tree_has_agent(&rows, 10));
        assert!(!tree_has_agent(&rows, 40));
    }

    #[test]
    fn a_sibling_shell_stays_clean() {
        let rows = [
            row(10, 1, "pwsh.exe"),
            row(11, 1, "pwsh.exe"),
            row(12, 11, "claude"),
        ];
        assert!(!tree_has_agent(&rows, 10));
        assert!(tree_has_agent(&rows, 11));
    }

    #[test]
    fn survives_a_pid_cycle() {
        let rows = [row(5, 6, "pwsh.exe"), row(6, 5, "pwsh.exe")];
        assert!(!tree_has_agent(&rows, 5));
        assert_eq!(tree_agent_kind(&rows, 5), None);
    }

    #[test]
    fn names_the_agent_it_found() {
        assert_eq!(
            tree_agent_kind(&[row(10, 1, "pwsh.exe"), row(20, 10, CLAUDE)], 10),
            Some(DetectedAgent::Claude)
        );
        assert_eq!(
            tree_agent_kind(&[row(20, 1, "pwsh.exe"), row(21, 20, CODEX)], 20),
            Some(DetectedAgent::Codex)
        );
        assert_eq!(
            tree_agent_kind(
                &[row(30, 1, "pwsh.exe"), row(31, 30, r"C:\\bin\\codex.exe")],
                30
            ),
            Some(DetectedAgent::Codex)
        );
    }

    #[test]
    fn an_agent_with_nothing_to_resume_is_just_an_agent() {
        assert_eq!(
            tree_agent_kind(&[row(30, 1, "pwsh.exe"), row(31, 30, "C:/bin/aider")], 30),
            Some(DetectedAgent::Other)
        );
    }

    #[test]
    fn claude_wins_when_both_are_under_one_shell() {
        let rows = [
            row(50, 1, "pwsh.exe"),
            row(51, 50, CODEX),
            row(52, 50, CLAUDE),
        ];
        assert_eq!(tree_agent_kind(&rows, 50), Some(DetectedAgent::Claude));
        let rows = [
            row(50, 1, "pwsh.exe"),
            row(51, 50, CODEX),
            row(52, 51, CLAUDE),
        ];
        assert_eq!(tree_agent_kind(&rows, 50), Some(DetectedAgent::Claude));
    }

    #[test]
    fn a_plain_shell_hosts_nothing() {
        assert_eq!(tree_agent_kind(&[row(60, 1, "pwsh.exe")], 60), None);
    }

    #[test]
    fn a_four_deep_agent_is_found_and_a_foreign_root_is_none() {
        let rows = [
            row(100, 1, "pwsh.exe"),
            row(200, 100, "pwsh.exe"),
            row(300, 200, "pwsh.exe"),
            row(400, 300, "node claude-code/cli.js"),
        ];
        assert_eq!(tree_agent_kind(&rows, 100), Some(DetectedAgent::Claude));
        assert_eq!(tree_agent_kind(&rows, 300), Some(DetectedAgent::Claude));
        assert_eq!(tree_agent_kind(&rows, 999), None);
    }

    #[test]
    fn the_resumable_agents_are_each_detected_by_name() {
        for kind in RESUMABLE_AGENTS {
            let name = kind.as_str();
            assert!(looks_like_agent(name), "{name}");
            assert_eq!(
                tree_agent_kind(&[row(2, 1, &format!("{name} --x"))], 1),
                Some(DetectedAgent::from(kind)),
                "{name}"
            );
        }
    }

    #[test]
    fn the_resumable_agents_pass_the_prefilter() {
        for kind in RESUMABLE_AGENTS {
            assert!(prefilter(kind.as_str()), "{}", kind.as_str());
        }
        assert!(prefilter("aider"));
        assert!(prefilter("gemini"));
        assert!(!prefilter("pwsh.exe -NoLogo"));
        assert_eq!(AgentKind::parse("claude"), Some(AgentKind::Claude));
    }

    #[test]
    fn the_agents_process_is_its_identity_nearest_first() {
        let rows = vec![
            row(10, 1, "pwsh.exe"),
            row(11, 10, CODEX),
            row(12, 11, CODEX),
            row(13, 10, "cmd.exe"),
        ];
        assert_eq!(tab_agent_pid(&rows, 10, DetectedAgent::Codex), Some(11));
        assert_eq!(tab_agent_pid(&rows, 10, DetectedAgent::Claude), None);
        // After `exec codex` the shell's own process is the agent.
        let rows = vec![row(20, 1, CODEX)];
        assert_eq!(tab_agent_pid(&rows, 20, DetectedAgent::Codex), Some(20));
    }

    #[test]
    fn no_source_file_lists_the_resumable_agents_by_hand() {
        // Walk crates/*/src and look for a second copy of the agent list (the one list is RESUMABLE_AGENTS).
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut offenders = Vec::new();
        let mut stack = Vec::new();
        for entry in std::fs::read_dir(&crates).expect("crates dir") {
            // sync-ok: test-only scan of the source tree
            stack.push(entry.expect("entry").path().join("src"));
        }
        while let Some(dir) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue; // sync-ok: test-only scan of the source tree
            };
            for entry in read.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.ends_with(".rs") || name == "kinds.rs" || name == "detect.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default(); // sync-ok: test-only
                // A comment that names the agents is prose, not a second list.
                let hand = text
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .any(|line| {
                        let kinds = ["AgentKind::Claude", "AgentKind::Codex", "AgentKind::Agy"];
                        let words = ["\"claude\"", "\"codex\"", "\"agy\""];
                        kinds.iter().filter(|k| line.contains(*k)).count() >= 2
                            || words.iter().filter(|w| line.contains(*w)).count() >= 2
                    });
                if hand {
                    offenders.push(path.display().to_string());
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "agent list written by hand in: {offenders:?}"
        );
    }
}
