//! The start line of a new Claude tab that was asked for with a first message (`flare open <folder> --claude`,
//! rule 1827).
//!
//! The message and the session's name are free text, so neither is ever part of a shell's command line: they ride in two
//! environment variables, and one constant start line per shell reads them, takes them out of the environment and hands
//! them to Claude as arguments. Claude gets `--remote-control=<name>`, then `--`, then the message as one argument: with
//! the `=` the message is never read as the name, and after `--` it is never read as a flag.
//!
//! On Windows the values travel already quoted as a program reads its command line (`win_quote`), and the start line
//! passes them on as they are, since Windows PowerShell quotes an argument that holds a `"` wrongly. They go to a program
//! only (`.exe`, or npm's `claude.ps1`): a `.cmd` or `.bat` reads its arguments as commands. A tab whose shell is Command
//! Prompt opens in PowerShell instead, since cmd pastes a variable into the line before it reads the line.

use crate::list::{ShellDef, shell_by_id};
use crate::resume::RESUME_ENV;

/// The variable that carries the first message.
pub const MESSAGE_ENV: &str = "FLARE_FIRST_MESSAGE";
/// The variable that carries the Remote Control name; without it Claude starts with Remote Control as it is set up.
pub const NAME_ENV: &str = "FLARE_FIRST_NAME";
/// What the macOS shells find in [`RESUME_ENV`] for such a tab. Never a resume id: `valid_resume` refuses it, so no
/// saved tab can hold it.
pub const FIRST_MARK: &str = "claude:first";

/// The longest message, in UTF-16 units. Quoting at most doubles it, and Windows ends a command line at 32,767.
pub const MESSAGE_MAX: usize = 8_000;
/// The longest session name, in characters.
const NAME_MAX: usize = 100;

/// How a new Claude tab starts: its Remote Control name (None: no flag) and its first message, both checked.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct FirstStart {
    name: Option<String>,
    message: Option<String>,
}

/// The text itself never reaches a log.
impl std::fmt::Debug for FirstStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirstStart")
            .field("name", &self.name.as_ref().map(String::len))
            .field("message", &self.message.as_ref().map(String::len))
            .finish()
    }
}

impl FirstStart {
    /// A start in `folder`, or why the message cannot be sent (one line for the person).
    pub fn new(
        folder: &str,
        remote_control: bool,
        message: Option<&str>,
    ) -> Result<FirstStart, String> {
        if let Some(why) = message.and_then(message_problem) {
            return Err(why);
        }
        Ok(FirstStart {
            name: remote_control.then(|| session_name(folder)),
            message: message.map(str::to_string),
        })
    }

    /// The first message, for a start that is no command line.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// It is to be steered from elsewhere too.
    pub fn remote_control(&self) -> bool {
        self.name.is_some()
    }

    /// The variables of the start; `quoted` for a Windows program's command line.
    fn env(&self, quoted: bool) -> Vec<(String, String)> {
        let text = |s: &str| if quoted { win_quote(s) } else { s.to_string() };
        [(NAME_ENV, &self.name), (MESSAGE_ENV, &self.message)]
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_string(), text(v.as_deref()?))))
            .collect()
    }
}

/// Why `m` cannot be a first message; None when it can.
pub fn message_problem(m: &str) -> Option<String> {
    let t = m.trim();
    if t.is_empty() {
        return Some("the message is empty".to_string());
    }
    let units = m.encode_utf16().count();
    if units > MESSAGE_MAX {
        return Some(format!(
            "the message has {units} characters; the most is {MESSAGE_MAX}"
        ));
    }
    // A line break (LF or CRLF) and a tab are text; every other control character is refused.
    if m.replace("\r\n", "\n")
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Some(
            "the message holds a control character; only line breaks and tabs are taken"
                .to_string(),
        );
    }
    // Claude runs `claude update` or `claude purge` as a command of its own even after `--`, and may look for an exact
    // flag before it reads the `--`. A sentence is neither.
    if !t.contains(char::is_whitespace)
        && (t.starts_with('-')
            || t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    {
        return Some(
            "one word alone could be one of Claude's own commands or flags; write a message of more than one word"
                .to_string(),
        );
    }
    if starts_with_flag_value(m) {
        return Some(
            "the message starts like a flag with a value (--name=...); start it with a word"
                .to_string(),
        );
    }
    None
}

/// Whether `m` starts as `-x=` or `--name=`: a program that looks through its arguments for `--name=` before it reads
/// the `--` would take the whole message as that flag.
fn starts_with_flag_value(m: &str) -> bool {
    let Some(rest) = m.strip_prefix('-') else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    rest.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// The Remote Control name of a session in `folder`: the folder's own name, or the path when it has none (a drive).
fn session_name(folder: &str) -> String {
    let seps: &[char] = if cfg!(windows) { &['\\', '/'] } else { &['/'] };
    let path = folder.trim_end_matches(seps);
    let last = path.rsplit(seps).next().unwrap_or_default();
    let name: String = last
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_MAX)
        .collect();
    let name = name.trim();
    if name.is_empty() { "Flare" } else { name }.to_string()
}

/// `s` as one argument on a Windows command line, always in quotes: the backslashes before a quote are doubled, a quote
/// gets a backslash.
fn win_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// Reads both variables and takes them out of the environment, then builds Claude's arguments in `$a`.
const PS_READ: &str = concat!(
    "$n = $env:FLARE_FIRST_NAME; $m = $env:FLARE_FIRST_MESSAGE; ",
    "Remove-Item Env:FLARE_FIRST_NAME, Env:FLARE_FIRST_MESSAGE -ErrorAction SilentlyContinue; ",
    "$a = @(); if ($n) { $a += '--remote-control=' + $n }; if ($m) { $a += '--'; $a += $m }; ",
    "$c = Get-Command claude -CommandType Application, ExternalScript -ErrorAction SilentlyContinue | Select-Object -First 1; ",
    "if (-not $c) { Write-Host 'Flare found no claude program on the PATH, so it started nothing.' } ",
);

/// Windows: the values are quoted already, so PowerShell passes them on as they are (`Legacy`, which Windows PowerShell
/// always does). Only a program gets them: an exe, or a script that starts no batch file (npm's `claude.ps1`). Windows
/// PowerShell splits an argument that holds a quote (`$q`) however it is written, so there .NET starts the exe with the
/// line as it is, and a script does not get such a message.
const PS_RUN_WINDOWS: &str = concat!(
    "else { ",
    "$exe = $c.Path -match '\\.(exe|com)$'; ",
    "$ps1 = $c.Path -match '\\.ps1$' -and (Get-Content -Raw -LiteralPath $c.Path) -notmatch '\\bcmd\\b|\\.bat\\b'; ",
    "$q = $PSVersionTable.PSVersion.Major -lt 6 -and ($a -join ' ') -match '(?<!\\\\)(\\\\\\\\)*\\\\\\x22'; ",
    "if ($exe -and $q) { ",
    "$s = New-Object Diagnostics.ProcessStartInfo $c.Path, ($a -join ' '); $s.UseShellExecute = $false; ",
    "$s.WorkingDirectory = $PWD.ProviderPath; [Diagnostics.Process]::Start($s).WaitForExit() } ",
    "elseif ($exe -or ($ps1 -and -not $q)) { $PSNativeCommandArgumentPassing = 'Legacy'; & $c @a } ",
    "elseif ($m) { Write-Host 'Flare did not start Claude: the claude on this PC is a script or a batch file, which cannot take this message safely. Start claude and paste the message.' } ",
    "elseif ($n) { & $c --remote-control } else { & $c } }",
);

/// PowerShell on macOS expands `*`, `?`, `[` and `~` in an argument that is not in double quotes, a splatted one too
/// (`~` alone became the home folder, `*.txt` the files here), so each argument is written in double quotes.
const PS_RUN_UNIX: &str = concat!(
    "else { $r = '--remote-control=' + $n; ",
    "if ($n -and $m) { & $c \"$r\" \"--\" \"$m\" } elseif ($m) { & $c \"--\" \"$m\" } ",
    "elseif ($n) { & $c \"$r\" } else { & $c } }",
);

/// The whole step after the shell's own boot, the same for every message.
fn ps_step(windows: bool) -> String {
    let run = if windows { PS_RUN_WINDOWS } else { PS_RUN_UNIX };
    format!("& {{ {PS_READ}{run} }}")
}

/// How a shell is started for a [`FirstStart`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstLaunch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// The launch for a new Claude tab. None for a shell this start is not made for: cmd, WSL, or a login shell Flare has no
/// integration for (`pick_shell` never picks one).
pub fn with_first(def: &ShellDef, first: &FirstStart) -> Option<FirstLaunch> {
    if !supported(def) {
        return None;
    }
    let mut args = def.args.clone();
    if matches!(def.id.as_str(), "pwsh" | "powershell") {
        let last = args.last_mut()?;
        last.push_str("; ");
        last.push_str(&ps_step(cfg!(windows)));
        return Some(FirstLaunch {
            args,
            env: first.env(cfg!(windows)),
        });
    }
    // The command line stays the plain login shell; the integration (`macos/scripts`) reads the variables.
    let mut env = first.env(false);
    env.push((RESUME_ENV.to_string(), FIRST_MARK.to_string()));
    Some(FirstLaunch { args, env })
}

/// Whether [`with_first`] (and, beside cmd, a fork) starts Claude in this shell. bash and fish carry their integration in their arguments.
pub(crate) fn supported(def: &ShellDef) -> bool {
    match def.id.as_str() {
        "pwsh" | "powershell" => !def.args.is_empty(),
        "zsh" => true,
        "bash" => def.args.iter().any(|a| a == "--rcfile"),
        "fish" => def.args.iter().any(|a| a == "--init-command"),
        _ => false,
    }
}

/// The shell a new Claude tab opens in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub id: String,
    pub name: String,
    /// The name of the shell the person's setting names, when this is another one.
    pub instead_of: Option<String>,
}

/// The saved shell (as any new tab resolves it) when Claude can be started in it, PowerShell in place of Command Prompt,
/// else why not.
pub fn pick_shell(saved: Option<&str>, list: &[ShellDef]) -> Result<Picked, String> {
    let def = shell_by_id(saved, list).ok_or("Flare found no shell to start")?;
    if supported(def) {
        return Ok(Picked {
            id: def.id.clone(),
            name: def.name.clone(),
            instead_of: None,
        });
    }
    if def.id == "cmd"
        && let Some(ps) = ["pwsh", "powershell"]
            .iter()
            .find_map(|id| list.iter().find(|s| s.id == *id && supported(s)))
    {
        return Ok(Picked {
            id: ps.id.clone(),
            name: ps.name.clone(),
            instead_of: Some(def.name.clone()),
        });
    }
    Err(format!(
        "new tabs open in {}, where Flare cannot start Claude by itself; pick another shell in Settings > Terminal",
        def.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: &str, args: &[&str]) -> ShellDef {
        ShellDef {
            id: id.into(),
            name: format!("The {id}"),
            exe: format!("{id}.exe"),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn ps(id: &str) -> ShellDef {
        def(id, &["-NoLogo", "-NoExit", "-Command", "boot"])
    }

    fn first(m: &str) -> FirstStart {
        FirstStart::new("/w/proj", true, Some(m)).unwrap()
    }

    /// Rule 1827: free text is only ever in the environment. Two starts of a kind share one command line (rule 3).
    #[test]
    fn the_message_and_the_name_never_reach_a_command_line() {
        for d in [
            ps("pwsh"),
            ps("powershell"),
            def("zsh", &["-l"]),
            def("bash", &["--rcfile", "/si/flare.bash"]),
            def("fish", &["-l", "--init-command", "source x"]),
        ] {
            let a = with_first(&d, &first("fix $(calc) \"now\"")).unwrap();
            let b = with_first(&d, &FirstStart::default()).unwrap();
            assert_eq!(a.args, b.args, "{}", d.id);
            let line = a.args.join(" ");
            assert!(!line.contains("calc") && !line.contains("proj"), "{line}");
            assert!(a.env.iter().any(|(k, _)| k == MESSAGE_ENV));
            assert!(a.env.iter().any(|(k, _)| k == NAME_ENV));
            assert!(b.env.iter().all(|(k, _)| k == RESUME_ENV), "{:?}", b.env);
        }
    }

    /// The step is inside a PowerShell `-Command` argument: one line, and on Windows, where the arguments become one
    /// command line, no double quote to escape. On a Mac each value is in double quotes, or PowerShell expands it.
    #[test]
    fn the_powershell_step_is_one_line_and_quotes_what_its_system_needs() {
        for w in [true, false] {
            let s = ps_step(w);
            assert!(!s.contains(['\n', '\r']), "{s}");
            assert!(s.contains(NAME_ENV) && s.contains(MESSAGE_ENV));
        }
        assert!(!ps_step(true).contains('"'));
        let mac = ps_step(false);
        assert!(!mac.contains("@a"), "a splatted value is expanded: {mac}");
        assert!(mac.contains(r#"& $c "$r" "--" "$m""#), "{mac}");
    }

    #[test]
    fn the_macos_shells_keep_their_line_and_find_the_mark() {
        let d = def("zsh", &["-l"]);
        let l = with_first(&d, &first("it's \"raw\"")).unwrap();
        assert_eq!(l.args, d.args);
        assert!(l.env.contains(&(RESUME_ENV.into(), FIRST_MARK.into())));
        assert!(l.env.contains(&(MESSAGE_ENV.into(), "it's \"raw\"".into())));
        assert!(l.env.contains(&(NAME_ENV.into(), "proj".into())));
    }

    #[test]
    fn cmd_wsl_and_a_shell_without_its_integration_start_nothing() {
        for d in [
            def("cmd", &[]),
            def("wsl-Ubuntu", &["-d", "Ubuntu"]),
            def("bash", &["-l"]),
            def("fish", &["-l"]),
            def("nu", &["-l"]),
        ] {
            assert_eq!(with_first(&d, &first("a b")), None, "{}", d.id);
        }
    }

    #[test]
    fn command_prompt_becomes_powershell_and_wsl_is_refused() {
        let list = [
            ps("pwsh"),
            ps("powershell"),
            def("cmd", &[]),
            def("wsl-Ubuntu", &["-d"]),
        ];
        let got = pick_shell(Some("powershell"), &list).unwrap();
        assert_eq!((got.id.as_str(), got.instead_of), ("powershell", None));
        let got = pick_shell(Some("cmd"), &list).unwrap();
        assert_eq!(got.id, "pwsh");
        assert_eq!(got.instead_of.as_deref(), Some("The cmd"));
        let why = pick_shell(Some("wsl-Ubuntu"), &list).unwrap_err();
        assert!(why.contains("The wsl-Ubuntu"), "{why}");
        assert!(pick_shell(Some("cmd"), &list[2..]).is_err());
        assert!(pick_shell(None, &[]).is_err());
    }

    #[test]
    fn a_message_is_refused_with_a_reason_or_kept_whole() {
        for bad in [
            "",
            " \n ",
            "a\u{7}b c",
            "a \u{1b}[2J",
            "a \u{0}b",
            "a\rb c",
            "del \u{7f}",
            "c1 \u{9b}x",
            "update",
            " purge ",
            "self-hosted-runner",
            "Hello",
            "-p",
            "--print",
            "--settings=/x.json and more",
            "-x=1 y",
        ] {
            assert!(message_problem(bad).is_some(), "{bad:?}");
        }
        assert!(message_problem(&"a ".repeat(MESSAGE_MAX / 2)).is_none());
        assert!(message_problem(&"a ".repeat(MESSAGE_MAX / 2 + 1)).is_some());
        for good in [
            "Hello there",
            "Hello!",
            "- first\n- second",
            "--print this",
            "-p x=1",
            "a = b",
            "/review the diff",
            "こんにちは",
            "привет",
            "line one\r\nline two\tend",
        ] {
            assert_eq!(message_problem(good), None, "{good:?}");
            assert_eq!(first(good).message.as_deref(), Some(good));
        }
    }

    #[test]
    fn the_session_is_named_after_its_folder() {
        assert_eq!(session_name("/w/My proj/"), "My proj");
        assert_eq!(session_name("/"), "Flare");
        assert_eq!(session_name("/w/-x"), "-x");
        #[cfg(windows)]
        {
            assert_eq!(session_name("C:\\w\\Flare"), "Flare");
            assert_eq!(session_name("D:\\"), "D:");
        }
        assert!(
            FirstStart::new("/w/p", false, None)
                .unwrap()
                .env(false)
                .is_empty()
        );
    }

    #[test]
    fn quoting_follows_the_windows_rules() {
        assert_eq!(win_quote("a b"), r#""a b""#);
        assert_eq!(win_quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(win_quote(r"dir\"), r#""dir\\""#);
        assert_eq!(win_quote(r#"x\"y"#), r#""x\\\"y""#);
        assert_eq!(win_quote(r"a\b"), r#""a\b""#);
    }

    #[test]
    fn the_debug_text_holds_no_message() {
        let s = format!("{:?}", first("my secret words"));
        assert!(!s.contains("secret") && !s.contains("proj"), "{s}");
    }
}
