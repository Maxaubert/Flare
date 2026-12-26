//! with_resume, RESUME_ENV.

use crate::first::supported;
use crate::list::ShellDef;

/// The variable that carries the resume id into the shell (never written into the command line).
pub const RESUME_ENV: &str = "FLARE_RESUME_ID";

/// In front of a Claude session id in [`RESUME_ENV`] on a macOS shell: the integration adds [`ACCOUNT_SWITCH`] to the
/// resume (rule 1543). The command line there is the plain login shell, so the flag rides with the id.
pub const SWITCH_PREFIX: &str = "switch:";

/// cmd.exe's switch that keeps the current folder out of the program search.
const NO_CWD_EXE: &str = "NoDefaultCurrentDirectoryInExePath";

/// How a shell is started for a resumed tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub exe: String,
    pub args: Vec<String>,
    pub env: Option<(String, String)>,
}

/// Claude Code's flag that lets the account a session runs under now continue a session another account started
/// (rule 1543). Added to a Claude resume only while this PC has more than one Claude account, so with one account the
/// command line stays exactly as it was (an older Claude Code may not know the flag).
pub const ACCOUNT_SWITCH: &str = "--allow-account-switch";

/// Claude Code's flag that makes a resume go on as a new session with its own id, so the resumed one stays as it is.
pub const FORK_FLAG: &str = "--fork-session";

/// What stands before the session id in [`RESUME_ENV`] when a zsh, bash or fish shall fork that session: the
/// integration (`macos/scripts`) reads it. It is no resume id: `valid_resume` refuses it.
pub const FORK_MARK: &str = "claude:fork:";

/// The launch for a resumed tab; the id travels in the environment, so two resumes share one command line.
pub fn with_resume(def: &ShellDef, resume: &str) -> Launch {
    with_resume_switch(def, resume, false)
}

/// [`with_resume`], with [`ACCOUNT_SWITCH`] on a Claude session's resume when `switch` (rule 1543).
pub fn with_resume_switch(def: &ShellDef, resume: &str, switch: bool) -> Launch {
    let prior = std::env::var(NO_CWD_EXE).ok();
    with_resume_prior_switch(def, resume, prior.as_deref(), switch)
}

/// A user's own value of the search switch can go back after the resume only if cmd reads it as plain text:
/// no character that ends or reshapes a command line.
fn plain_switch_value(v: &str) -> bool {
    !v.is_empty()
        && v.chars().all(|c| c.is_ascii_graphic() || c == ' ')
        && !v.contains(['&', '|', '<', '>', '^', '%', '"', '!', '(', ')'])
}

/// `with_resume` with the shell's own value of `NoDefaultCurrentDirectoryInExePath` (what the tab inherits)
/// given: the resume line puts it back when the agent ends, where it used to erase it.
pub fn with_resume_prior(def: &ShellDef, resume: &str, prior: Option<&str>) -> Launch {
    with_resume_prior_switch(def, resume, prior, false)
}

/// [`with_resume_prior`] with [`ACCOUNT_SWITCH`] on a Claude session's resume when `switch` (rule 1543). The markers
/// never get it: a new Claude or a sign-in continues no session.
pub fn with_resume_prior_switch(
    def: &ShellDef,
    resume: &str,
    prior: Option<&str>,
    switch: bool,
) -> Launch {
    let flags = if switch {
        format!(" {ACCOUNT_SWITCH}")
    } else {
        String::new()
    };
    resume_launch(def, resume, prior, &flags, switch)
}

/// The launch for a new tab that forks the Claude session `id`: its resume line with [`FORK_FLAG`] (and
/// [`ACCOUNT_SWITCH`] when `switch`, as a resume has it). None, never a plain resume, for anything but a session id and
/// for a shell with no such line: two Claudes would write one session.
pub fn with_fork(def: &ShellDef, id: &str, switch: bool) -> Option<Launch> {
    let prior = std::env::var(NO_CWD_EXE).ok();
    with_fork_prior(def, id, prior.as_deref(), switch)
}

/// [`with_fork`] with the shell's own value of `NoDefaultCurrentDirectoryInExePath` given.
pub fn with_fork_prior(
    def: &ShellDef,
    id: &str,
    prior: Option<&str>,
    switch: bool,
) -> Option<Launch> {
    if !is_typed_session_id(id) || !(def.id == "cmd" || supported(def)) {
        return None;
    }
    let mut flags = format!(" {FORK_FLAG}");
    if switch {
        flags.push(' ');
        flags.push_str(ACCOUNT_SWITCH);
    }
    let mut launch = resume_launch(def, id, prior, &flags, switch);
    if matches!(def.id.as_str(), "zsh" | "bash" | "fish") {
        launch.env = Some((RESUME_ENV.to_string(), format!("{FORK_MARK}{id}")));
    }
    Some(launch)
}

/// The launch both lines share: `flags` (each with a space before it) go behind the id of a Claude session's resume. A
/// Mac's line is the plain shell, so there `switch` rides with the id.
fn resume_launch(
    def: &ShellDef,
    resume: &str,
    prior: Option<&str>,
    flags: &str,
    switch: bool,
) -> Launch {
    let restore = match prior {
        Some(v) if plain_switch_value(v) => format!("set {NO_CWD_EXE}={v}"),
        _ => format!("set {NO_CWD_EXE}="),
    };
    // A marker resumes the agent's most recent session in the folder, or starts a new blank Claude (rule 1286): no id
    // travels, and the line is a constant.
    let marker = match resume {
        "codex:last" => Some("codex resume --last"),
        "agy:last" => Some("agy -c"),
        "claude:new" => Some("claude"),
        // An account's sign-in tab (rule 1537): the AI's own sign-in, in the account's folder by its variable.
        "claude:login" => Some("claude auth login"),
        "codex:login" => Some("codex login"),
        _ => None,
    };
    let env = if marker.is_some() {
        None
    } else {
        Some((RESUME_ENV.to_string(), resume.to_string()))
    };
    let (args, env) = match def.id.as_str() {
        "pwsh" | "powershell" if !def.args.is_empty() => {
            let step = if let Some(line) = marker {
                line.to_string()
            } else {
                format!(
                    "& {{ $r = $env:{RESUME_ENV}; Remove-Item Env:{RESUME_ENV}; claude --resume $r{flags} }}"
                )
            };
            let mut args = def.args.clone();
            if let Some(last) = args.last_mut() {
                last.push_str("; ");
                last.push_str(&step);
            }
            (args, env)
        }
        "cmd" => {
            // cmd looks in the current folder (the tab's project) before PATH; a claude.cmd a
            // repo carries must never run on a restore.
            let step = if let Some(line) = marker {
                format!("set {NO_CWD_EXE}=1& {line}& {restore}")
            } else {
                format!(
                    "set {NO_CWD_EXE}=1& set {RESUME_ENV}=& claude --resume %{RESUME_ENV}%{flags}& {restore}"
                )
            };
            (vec!["/K".to_string(), step], env)
        }
        // The macOS shells: the command line stays the plain login shell, and Flare's shell integration
        // runs the resume once the user's startup files have set PATH (`macos/scripts`). The id (or the
        // marker) rides in the environment, so a Mac tab comes back resumed as a Windows one does.
        // A session id gets [`SWITCH_PREFIX`] when `switch` (rule 1543); a marker never does.
        "zsh" | "bash" | "fish" => {
            let value = if switch && marker.is_none() {
                format!("{SWITCH_PREFIX}{resume}")
            } else {
                resume.to_string()
            };
            (def.args.clone(), Some((RESUME_ENV.to_string(), value)))
        }
        _ => (def.args.clone(), None),
    };
    Launch {
        exe: def.exe.clone(),
        args,
        env,
    }
}

/// A Claude session id as Flare accepts one for a typed line: a lower-case UUID, nothing else (36 bytes, hex and four
/// dashes in their places). The typed start line is built from it, so nothing else may reach the shell.
fn is_typed_session_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(&c),
        })
}

/// The line the "Start Claude" rows type at a live shell's prompt (rule 1381; the Enter is the caller's): `claude
/// --resume <id>` for a known session, else `claude`. In cmd the line runs inside the restore's guard (the current
/// folder kept out of the program search, the user's own switch value put back after), so a `claude.cmd` in the
/// project never runs. `None` for a shell this line is not made for (WSL, an unknown shell): nothing is typed there.
/// An id that is not a session id is never typed: the line starts a new Claude instead.
pub fn typed_start_line(shell_id: &str, resume: Option<&str>) -> Option<String> {
    let prior = std::env::var(NO_CWD_EXE).ok();
    typed_start_line_prior(shell_id, resume, prior.as_deref())
}

/// [`typed_start_line`] with the shell's own value of `NoDefaultCurrentDirectoryInExePath` given.
pub fn typed_start_line_prior(
    shell_id: &str,
    resume: Option<&str>,
    prior: Option<&str>,
) -> Option<String> {
    typed_start_line_prior_switch(shell_id, resume, prior, false)
}

/// [`typed_start_line`] with [`ACCOUNT_SWITCH`] on a resume when `switch` (rule 1543).
pub fn typed_start_line_switch(
    shell_id: &str,
    resume: Option<&str>,
    switch: bool,
) -> Option<String> {
    let prior = std::env::var(NO_CWD_EXE).ok();
    typed_start_line_prior_switch(shell_id, resume, prior.as_deref(), switch)
}

/// [`typed_start_line_prior`] with [`ACCOUNT_SWITCH`] on a resume when `switch`.
pub fn typed_start_line_prior_switch(
    shell_id: &str,
    resume: Option<&str>,
    prior: Option<&str>,
    switch: bool,
) -> Option<String> {
    let claude = match resume.filter(|r| is_typed_session_id(r)) {
        Some(id) if switch => format!("claude --resume {id} {ACCOUNT_SWITCH}"),
        Some(id) => format!("claude --resume {id}"),
        None => "claude".to_string(),
    };
    match shell_id {
        "pwsh" | "powershell" | "zsh" | "bash" | "fish" => Some(claude),
        "cmd" => {
            let restore = match prior {
                Some(v) if plain_switch_value(v) => format!("set {NO_CWD_EXE}={v}"),
                _ => format!("set {NO_CWD_EXE}="),
            };
            Some(format!("set {NO_CWD_EXE}=1& {claude}& {restore}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

    /// Rule 1381: the typed start line is `claude` or `claude --resume <id>`, cmd's inside the search guard, and a
    /// shell it is not made for gets none.
    #[test]
    fn the_typed_start_line_resumes_a_known_session_or_starts_a_new_claude() {
        for sh in ["pwsh", "powershell", "zsh", "bash", "fish"] {
            assert_eq!(
                typed_start_line_prior(sh, Some(A), None).as_deref(),
                Some(format!("claude --resume {A}").as_str()),
                "{sh}"
            );
            assert_eq!(
                typed_start_line_prior(sh, None, None).as_deref(),
                Some("claude")
            );
        }
        assert_eq!(
            typed_start_line_prior("cmd", Some(A), None).as_deref(),
            Some(format!("set {NO_CWD_EXE}=1& claude --resume {A}& set {NO_CWD_EXE}=").as_str())
        );
        assert_eq!(
            typed_start_line_prior("cmd", None, Some("1")).as_deref(),
            Some(format!("set {NO_CWD_EXE}=1& claude& set {NO_CWD_EXE}=1").as_str()),
            "the user's own value goes back"
        );
        assert_eq!(
            typed_start_line_prior("cmd", None, Some("x& calc")).as_deref(),
            Some(format!("set {NO_CWD_EXE}=1& claude& set {NO_CWD_EXE}=").as_str()),
            "a value cmd would run is not put back"
        );
        assert_eq!(typed_start_line_prior("wsl-Arch", Some(A), None), None);
        assert_eq!(typed_start_line_prior("", None, None), None);
    }

    /// Rule 1381: only a session id reaches the line; anything else starts a new Claude.
    /// Rule 1543: with more than one Claude account a session's resume carries `--allow-account-switch`, on every
    /// Windows shell and in the typed line; the markers never do, and with one account nothing changes.
    #[test]
    fn a_resume_lets_another_account_continue_only_when_asked() {
        for def in [pwsh(), powershell(), cmd()] {
            let plain = with_resume_prior(&def, A, None);
            let off = with_resume_prior_switch(&def, A, None, false);
            assert_eq!(plain, off, "one account: the line is exactly as before");
            let on = with_resume_prior_switch(&def, A, None, true);
            let line = on.args.join(" ");
            assert!(line.contains("claude --resume"), "{line}");
            assert!(line.contains(ACCOUNT_SWITCH), "{line}");
            assert!(!plain.args.join(" ").contains(ACCOUNT_SWITCH));
            assert_eq!(on.env, plain.env, "the id still rides in the environment");
            for marker in ["codex:last", "agy:last", "claude:new", "claude:login"] {
                let m = with_resume_prior_switch(&def, marker, None, true);
                assert!(!m.args.join(" ").contains(ACCOUNT_SWITCH), "{marker}");
            }
        }
        assert_eq!(
            typed_start_line_prior_switch("pwsh", Some(A), None, true).as_deref(),
            Some(format!("claude --resume {A} --allow-account-switch").as_str())
        );
        assert_eq!(
            typed_start_line_prior_switch("pwsh", None, None, true).as_deref(),
            Some("claude")
        );
        assert_eq!(
            typed_start_line_prior_switch("pwsh", Some(A), None, false),
            typed_start_line_prior("pwsh", Some(A), None)
        );
    }

    #[test]
    fn a_bad_id_is_never_typed() {
        for bad in [
            "x; rm -rf ~",
            "5A1D0C2E-1111-4222-8333-94445555A666",
            "5a1d0c2e-1111-4222-8333-94445555a66",
            "5a1d0c2e-1111-4222-8333-94445555a666 & calc",
            "",
        ] {
            assert_eq!(
                typed_start_line_prior("pwsh", Some(bad), None).as_deref(),
                Some("claude"),
                "{bad}"
            );
        }
    }
    const B: &str = "0f0e0d0c-2222-4333-8444-955566667777";

    fn def(id: &str, exe: &str, args: &[&str]) -> ShellDef {
        ShellDef {
            id: id.to_string(),
            name: id.to_string(),
            exe: exe.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn pwsh() -> ShellDef {
        def(
            "pwsh",
            "pwsh.exe",
            &["-NoLogo", "-NoExit", "-Command", "boot"],
        )
    }

    fn powershell() -> ShellDef {
        def(
            "powershell",
            "powershell.exe",
            &["-NoLogo", "-NoExit", "-Command", "boot"],
        )
    }

    fn cmd() -> ShellDef {
        def("cmd", "cmd.exe", &[])
    }

    #[test]
    fn two_resumes_share_one_command_line() {
        for d in [pwsh(), powershell(), cmd()] {
            let ra = with_resume(&d, A);
            let rb = with_resume(&d, B);
            assert_eq!(ra.args, rb.args);
            assert!(!ra.args.join(" ").contains(A));
            assert_eq!(ra.env, Some(("FLARE_RESUME_ID".to_string(), A.to_string())));
            assert_eq!(rb.env, Some(("FLARE_RESUME_ID".to_string(), B.to_string())));
        }
    }

    #[test]
    fn powershell_resume_clears_the_variable() {
        let r = with_resume(&pwsh(), A);
        assert_eq!(r.exe, "pwsh.exe");
        assert_eq!(r.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        assert_eq!(
            r.args[3],
            "boot; & { $r = $env:FLARE_RESUME_ID; Remove-Item Env:FLARE_RESUME_ID; claude --resume $r }"
        );
    }

    #[test]
    fn cmd_resume_has_no_quote() {
        let r = with_resume_prior(&cmd(), A, None);
        assert_eq!(
            r.args,
            [
                "/K",
                "set NoDefaultCurrentDirectoryInExePath=1& set FLARE_RESUME_ID=& claude --resume %FLARE_RESUME_ID%& set NoDefaultCurrentDirectoryInExePath="
            ]
        );
        assert!(!r.args[1].contains('"'));
    }

    #[test]
    fn a_cmd_resume_clears_the_search_switch_once_the_agent_ends() {
        for id in [A, "codex:last", "agy:last", "claude:new"] {
            let r = with_resume_prior(&cmd(), id, None);
            assert!(
                r.args[1].ends_with("& set NoDefaultCurrentDirectoryInExePath="),
                "{}",
                r.args[1]
            );
        }
    }

    /// A user's own value of the switch is put back, not erased (new-4 residual).
    #[test]
    fn a_cmd_resume_puts_the_users_own_switch_value_back() {
        for id in [A, "codex:last", "agy:last", "claude:new"] {
            let r = with_resume_prior(&cmd(), id, Some("1"));
            assert!(
                r.args[1].ends_with("& set NoDefaultCurrentDirectoryInExePath=1"),
                "{}",
                r.args[1]
            );
            assert!(
                r.args[1].starts_with("set NoDefaultCurrentDirectoryInExePath=1& "),
                "{}",
                r.args[1]
            );
            // A value cmd would read as more than text is cleared, never spliced into the line.
            for bad in ["a&calc", "x|y", "%PATH%", "q\"z", ""] {
                let r = with_resume_prior(&cmd(), id, Some(bad));
                assert!(
                    r.args[1].ends_with("& set NoDefaultCurrentDirectoryInExePath="),
                    "{bad}: {}",
                    r.args[1]
                );
                assert!(!r.args[1].contains(bad) || bad.is_empty());
            }
        }
    }

    #[test]
    fn a_cmd_resume_never_searches_the_current_folder() {
        for id in [A, "codex:last", "agy:last", "claude:new"] {
            let r = with_resume_prior(&cmd(), id, None);
            assert!(
                r.args[1].starts_with("set NoDefaultCurrentDirectoryInExePath=1& "),
                "{:?}",
                r.args
            );
        }
    }

    #[test]
    fn codex_resume_has_no_id() {
        assert_eq!(
            with_resume(&pwsh(), "codex:last"),
            Launch {
                exe: "pwsh.exe".to_string(),
                args: [
                    "-NoLogo",
                    "-NoExit",
                    "-Command",
                    "boot; codex resume --last"
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
                env: None,
            }
        );
        let r = with_resume_prior(&cmd(), "codex:last", None);
        assert_eq!(
            r.args,
            [
                "/K",
                "set NoDefaultCurrentDirectoryInExePath=1& codex resume --last& set NoDefaultCurrentDirectoryInExePath="
            ]
        );
        assert_eq!(r.env, None);
    }

    #[test]
    fn agy_resumes_its_last_conversation_with_no_id() {
        let r = with_resume(&pwsh(), "agy:last");
        assert_eq!(r.args[3], "boot; agy -c");
        assert_eq!(r.env, None);
        let r = with_resume_prior(&cmd(), "agy:last", None);
        assert_eq!(
            r.args,
            [
                "/K",
                "set NoDefaultCurrentDirectoryInExePath=1& agy -c& set NoDefaultCurrentDirectoryInExePath="
            ]
        );
        assert_eq!(r.env, None);
    }

    /// Rule 1286: a Claude tab whose session was never used starts a new blank Claude: plain `claude`, no
    /// `--resume` or `--continue`, and nothing in the environment on Windows.
    #[test]
    fn the_new_claude_marker_starts_plain_claude_on_every_windows_shell() {
        for d in [pwsh(), powershell()] {
            let r = with_resume(&d, "claude:new");
            assert_eq!(r.args[3], "boot; claude", "{}", d.id);
            assert_eq!(r.env, None, "{}", d.id);
        }
        let r = with_resume_prior(&cmd(), "claude:new", None);
        assert_eq!(
            r.args,
            [
                "/K",
                "set NoDefaultCurrentDirectoryInExePath=1& claude& set NoDefaultCurrentDirectoryInExePath="
            ]
        );
        assert_eq!(r.env, None);
    }

    /// A fork is the resume line with the fork flag, on every Windows shell: the id only in the environment, one command
    /// line for every id, and cmd's search guard kept.
    #[test]
    fn a_fork_is_the_resume_line_with_the_fork_flag() {
        for (switch, flags) in [
            (false, "--fork-session"),
            (true, "--fork-session --allow-account-switch"),
        ] {
            for d in [pwsh(), powershell()] {
                let f = with_fork_prior(&d, A, None, switch).unwrap();
                assert_eq!(f.exe, d.exe);
                assert_eq!(
                    f.args[3],
                    format!(
                        "boot; & {{ $r = $env:FLARE_RESUME_ID; Remove-Item Env:FLARE_RESUME_ID; claude --resume $r {flags} }}"
                    ),
                    "{}",
                    d.id
                );
            }
            for (prior, back) in [(None, ""), (Some("1"), "1"), (Some("x& calc"), "")] {
                let f = with_fork_prior(&cmd(), A, prior, switch).unwrap();
                assert_eq!(
                    f.args,
                    [
                        "/K".to_string(),
                        format!(
                            "set {NO_CWD_EXE}=1& set FLARE_RESUME_ID=& claude --resume %FLARE_RESUME_ID% {flags}& set {NO_CWD_EXE}={back}"
                        )
                    ]
                );
            }
            for d in [pwsh(), powershell(), cmd()] {
                let fa = with_fork_prior(&d, A, None, switch).unwrap();
                let fb = with_fork_prior(&d, B, None, switch).unwrap();
                assert_eq!(fa.args, fb.args, "{}", d.id);
                assert!(!fa.args.join(" ").contains(A), "{}", d.id);
                assert_eq!(fa.env, Some((RESUME_ENV.to_string(), A.to_string())));
                assert_eq!(fb.env, Some((RESUME_ENV.to_string(), B.to_string())));
            }
        }
    }

    /// Anything but a session id, and a shell with no resume line or without its integration, gets no launch at all: a
    /// plain resume in its place would put two Claudes on one session.
    #[test]
    fn a_fork_takes_only_a_session_id_and_a_known_shell() {
        let upper = A.to_uppercase();
        let marked = format!("{FORK_MARK}{A}");
        for d in [pwsh(), cmd(), def("zsh", "/bin/zsh", &["-l"])] {
            for bad in [
                "codex:last",
                "claude:new",
                "abcdef01",
                "x; calc",
                "",
                &upper,
                &marked,
            ] {
                assert_eq!(with_fork(&d, bad, false), None, "{} {bad:?}", d.id);
            }
        }
        for d in [
            def("wsl-Ubuntu", "wsl.exe", &["-d", "Ubuntu"]),
            def("nu", "nu", &[]),
            def("pwsh", "pwsh.exe", &[]),
            def("bash", "/bin/bash", &["-l"]),
        ] {
            assert_eq!(with_fork(&d, A, false), None, "{}", d.id);
        }
    }

    /// A Mac shell keeps its plain login line; the mark before the id tells the integration to fork, and all three
    /// scripts know that mark and Claude's flag.
    #[test]
    fn a_mac_fork_rides_as_a_mark_in_the_environment() {
        for d in [
            def("zsh", "/bin/zsh", &["-l"]),
            def("bash", "/bin/bash", &["--rcfile", "/si/bash/flare.bash"]),
            def(
                "fish",
                "/opt/homebrew/bin/fish",
                &["-l", "--init-command", "source '/si/fish/flare.fish'"],
            ),
        ] {
            let f = with_fork(&d, A, false).unwrap();
            assert_eq!((&f.exe, &f.args), (&d.exe, &d.args), "{}", d.id);
            assert_eq!(
                f.env,
                Some((RESUME_ENV.to_string(), format!("claude:fork:{A}"))),
                "{}",
                d.id
            );
        }
        for script in [
            include_str!("macos/scripts/flare.zsh"),
            include_str!("macos/scripts/flare.bash"),
            include_str!("macos/scripts/flare.fish"),
        ] {
            assert!(script.contains(FORK_MARK) && script.contains(FORK_FLAG));
        }
    }

    /// Rule 1133: a Mac tab that hosted Claude hands the id to its zsh, bash or fish, which the
    /// integration turns into `claude --resume <id>`; the command line stays the plain login shell.
    #[test]
    fn a_mac_shell_carries_the_resume_in_its_environment() {
        let zsh = def("zsh", "/bin/zsh", &["-l"]);
        let bash = def("bash", "/bin/bash", &["--rcfile", "/si/bash/flare.bash"]);
        let fish = def(
            "fish",
            "/opt/homebrew/bin/fish",
            &["-l", "--init-command", "source '/si/fish/flare.fish'"],
        );
        for d in [zsh, bash, fish] {
            for id in [A, "codex:last", "agy:last", "claude:new"] {
                let r = with_resume(&d, id);
                assert_eq!(r.exe, d.exe, "{}", d.id);
                assert_eq!(
                    r.args, d.args,
                    "{}: the command line is the plain shell",
                    d.id
                );
                assert_eq!(
                    r.env,
                    Some((RESUME_ENV.to_string(), id.to_string())),
                    "{} {id}",
                    d.id
                );
            }
            assert_eq!(with_resume(&d, A).args, with_resume(&d, B).args);
        }
    }

    /// Rule 1543 on a Mac: with more than one Claude account a session's resume carries the switch in front of the id
    /// (the integration adds `--allow-account-switch`); the markers never do, and with one account nothing changes.
    #[test]
    fn a_mac_resume_lets_another_account_continue_only_when_asked() {
        for d in [
            def("zsh", "/bin/zsh", &["-l"]),
            def("bash", "/bin/bash", &["--rcfile", "/si/bash/flare.bash"]),
            def("fish", "/opt/homebrew/bin/fish", &["-l"]),
        ] {
            let off = with_resume_prior_switch(&d, A, None, false);
            assert_eq!(off, with_resume(&d, A), "{}", d.id);
            assert_eq!(off.env, Some((RESUME_ENV.to_string(), A.to_string())));
            let on = with_resume_prior_switch(&d, A, None, true);
            assert_eq!(
                on.args, d.args,
                "{}: the command line is the plain shell",
                d.id
            );
            assert_eq!(
                on.env,
                Some((RESUME_ENV.to_string(), format!("{SWITCH_PREFIX}{A}"))),
                "{}",
                d.id
            );
            for marker in [
                "codex:last",
                "agy:last",
                "claude:new",
                "claude:login",
                "codex:login",
            ] {
                let m = with_resume_prior_switch(&d, marker, None, true);
                assert_eq!(
                    m.env,
                    Some((RESUME_ENV.to_string(), marker.to_string())),
                    "{marker}"
                );
            }
        }
    }

    #[test]
    fn other_shells_are_left_alone() {
        let wsl = def("wsl-Ubuntu", "wsl.exe", &["-d", "Ubuntu"]);
        assert_eq!(
            with_resume(&wsl, A),
            Launch {
                exe: "wsl.exe".to_string(),
                args: vec!["-d".to_string(), "Ubuntu".to_string()],
                env: None
            }
        );
    }
}
