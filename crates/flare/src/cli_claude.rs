//! `flare open <folder> --claude [--message <text>] [--no-remote-control]` (rule 1827): a command that opens a tab in a
//! folder of this computer and starts Claude in it, with Remote Control on and a first message, then exits.
//!
//! It runs where `flare open --on` runs (before the e2e set-up, the lock and any window), checks the folder and the
//! message before it starts anything, finds this profile's Flare on its pipe (a normal launch starts one when none runs)
//! and calls `open.claude`. While that Flare is still opening its saved tabs it answers `busy` and is asked again, so the
//! new tab joins them.
//!
//! It says `hello` with no token (the agent grant). Inside a Flare tab the new tab opens behind the one in front, so what
//! the person types there never lands in the new session (the reason of rule 299). The message is never printed or logged.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flare_ctl::framing::Wire;
use flare_ctl::{Client, ClientError, HelloParams, Method, code};
use serde_json::{Value, json};

use crate::config::OpenClaude;

const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// How long a Flare that is still opening its saved tabs is asked again, and how often.
const RESTORE_WAIT: Duration = Duration::from_secs(60);
const RESTORE_POLL: Duration = Duration::from_millis(250);

/// `flare open --help`.
pub const HELP: &str = "\
flare open: open a tab from a command line

  flare open <folder> --claude [--message <text>] [--no-remote-control]
      Opens a tab in <folder> on this computer and starts Claude in it, with
      Remote Control on (named after the folder). Starts Flare when none runs.
      Not for a network folder (\\\\server\\share). At most five tabs at once, then
      one every 12 seconds.
      --message <text>       the first message Claude gets, up to 8000
                             characters; line breaks are fine. More than one
                             word, and not starting like --name=value
      --no-remote-control    leaves Remote Control as Claude is set up

      Your own shell reads the message first. Put it in single quotes (double
      quotes in Command Prompt): inside double quotes bash, zsh and PowerShell
      run what is in $(). Git Bash turns a / at the start of the message into a
      Windows path; set MSYS_NO_PATHCONV=1 for the command to stop that, and
      write the folder as C:/... then. Windows PowerShell 5.1 drops double
      quotes inside the message; PowerShell 7 keeps them.

      For agents: run this only when the person asked you to open a tab. Never
      open one on your own. The new Claude acts on the message at once and Flare
      asks nobody first. Run inside a Flare tab, the new tab opens behind the one
      in front.

      Exit code 0 means the tab opened, not that Claude started: a tab where
      Claude cannot start says why. Any failure is exit code 1.

  flare open --on <machine> <folder> [--resume <session id>]
      Opens a tab that shows a session on a linked machine.

  flare <folder>
      Opens a tab with a shell in <folder>.";

/// Where the command runs: the secret of its own tab and the process that gave it, when that tab is the asked Flare's,
/// and whether it is in a Flare tab at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Here {
    pub(crate) tab_token: Option<String>,
    pub(crate) server_pid: Option<u32>,
    pub(crate) in_tab: bool,
}

impl Here {
    /// Connects to the running Flare. In a tab of that Flare only the process that started the tab is spoken to:
    /// another program of this user could have made the pipe's name first, and would then be handed the tab's secret.
    pub(crate) fn connect(
        &self,
        pipe: &str,
        wait: Duration,
    ) -> Result<Client<flare_ctl::PipeEnd>, ClientError> {
        match (&self.tab_token, self.server_pid) {
            (None, _) => flare_ctl::connect(pipe, wait),
            (Some(_), Some(pid)) => flare_ctl::connect_to_server(pipe, wait, pid),
            (Some(_), None) => Err(ClientError::Protocol(
                "this tab does not say which Flare started it".into(),
            )),
        }
    }
}

/// Pure over the environment. The token goes to the Flare that made it only.
pub(crate) fn here(var: impl Fn(&str) -> Option<String>, pipe: &str) -> Here {
    use flare_shells::env::{CTL_PID_VAR, CTL_PIPE_VAR, TAB_ID_VAR, TAB_TOKEN_VAR};
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let token = var(TAB_TOKEN_VAR);
    Here {
        in_tab: token.is_some() || var(TAB_ID_VAR).is_some(),
        tab_token: token.filter(|_| var(CTL_PIPE_VAR).as_deref() == Some(pipe)),
        server_pid: var(CTL_PID_VAR).and_then(|p| p.parse().ok()),
    }
}

/// The folder as an absolute path that is there, or the line that says why not.
fn folder_of(raw: &str, base: &Path) -> Result<PathBuf, String> {
    let path = flare_win::argv::absolute_arg(raw, base);
    // Before the first look: a look alone makes Windows sign in to the other machine.
    if path.to_str().is_some_and(flare_shells::cwd::is_remote) {
        return Err(format!(
            "{} is a network folder; this command opens folders on this computer only",
            path.display()
        ));
    }
    // sync-ok: the command's own thread
    if path.is_absolute() && path.is_dir() {
        Ok(path)
    } else {
        Err(format!("there is no folder {}", path.display()))
    }
}

fn params(folder: &str, o: &OpenClaude, front: bool) -> Value {
    let mut p = json!({"folder": folder, "remote_control": o.remote_control, "front": front});
    if let Some(m) = &o.message {
        p["message"] = json!(m);
    }
    p
}

/// Pure: the one line on success.
fn opened(folder: &str, front: bool, answer: &Value) -> String {
    let mut line = format!("Opened a Claude tab in {folder}");
    if !front {
        line.push_str(", behind the tab in front");
    }
    if let (Some(used), Some(saved)) = (answer["shell"].as_str(), answer["instead_of"].as_str()) {
        line.push_str(&format!(
            " (in {used}: {saved} cannot start Claude this way)"
        ));
    }
    line.push('.');
    line
}

/// Says `hello` and asks for the tab, again while the saved tabs are still opening (up to `wait`).
fn open_with<W: Wire>(
    c: &mut Client<W>,
    folder: &str,
    o: &OpenClaude,
    here: &Here,
    wait: Duration,
    poll: Duration,
) -> Result<String, String> {
    c.hello(
        &HelloParams {
            client: "flare-open".into(),
            version: crate::app_facts::version().into(),
            token: None,
            tab_token: here.tab_token.clone(),
            no_events: true,
        },
        CONNECT_WAIT,
    )
    .map_err(|e| format!("the running Flare did not take the command: {e}"))?;
    let m = Method::OpenClaudeHere;
    let front = !here.in_tab;
    let end = Instant::now() + wait;
    loop {
        match c.call(
            m,
            params(folder, o, front),
            m.timeout() + Duration::from_secs(5),
        ) {
            Ok(v) => return Ok(opened(folder, front, &v)),
            Err(ClientError::Remote(e)) if e.code == code::BUSY && Instant::now() < end => {
                std::thread::sleep(poll); // sync-ok: the command waits for the saved tabs
            }
            Err(ClientError::Remote(e)) if e.code == code::UNKNOWN_METHOD => {
                return Err(
                    "the running Flare is too old for this command; install the newer build".into(),
                );
            }
            Err(ClientError::Remote(e)) => return Err(format!("Flare refused: {}", e.message)),
            Err(e) => return Err(format!("Flare did not answer: {e}")),
        }
    }
}

fn open(o: &OpenClaude, user_data_dir: Option<&Path>, e2e: bool) -> Result<String, String> {
    let base = std::env::current_dir().map_err(|e| format!("no current folder: {e}"))?;
    let folder = folder_of(&o.folder, &base)?;
    let folder = folder
        .to_str()
        .ok_or("the folder's name is not valid text")?;
    // Checked here too, so a message that cannot be sent starts no Flare.
    flare_shells::first::FirstStart::new(folder, o.remote_control, o.message.as_deref())?;
    let (_, pipe) = crate::serve_remote::profile_and_pipe(user_data_dir);
    let pipe = pipe.ok_or("no pipe name for this user")?;
    let starter = crate::hidden_start::SystemStarter {
        pipe: Some(pipe.clone()),
        user_data_dir: user_data_dir.map(Path::to_path_buf),
        e2e,
        hidden: false,
    };
    crate::hidden_start::ensure_running(
        &starter,
        crate::hidden_start::PIPE_WAIT,
        crate::hidden_start::PIPE_POLL,
    )
    .map_err(|e| e.message)?;
    let here = here(|k| std::env::var(k).ok(), &pipe);
    let mut c = here
        .connect(&pipe, CONNECT_WAIT)
        .map_err(|e| format!("could not reach the running Flare: {e}"))?;
    open_with(&mut c, folder, o, &here, RESTORE_WAIT, RESTORE_POLL)
}

/// Runs the command. The exit code: 0 when the tab is open, 1 otherwise (one line on stderr says why).
pub fn run(o: &OpenClaude, user_data_dir: Option<&Path>, e2e: bool) -> i32 {
    match open(o, user_data_dir, e2e) {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(why) => {
            eprintln!("flare: {why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_ctl::framing::testwire::{MemWire, pair};
    use flare_ctl::session::{ConnHandle, Shared, serve_connection};
    use flare_ctl::{CallContext, CtlError, Dispatcher, Grant, ServerConfig};
    use std::sync::{Arc, Mutex};

    /// The running Flare as the command meets it: `busy` for the first `busy` asks, then `answer`.
    struct Running {
        busy: Mutex<u32>,
        answer: Result<Value, CtlError>,
        seen: Mutex<Vec<(Method, Value, Option<String>)>>,
    }

    impl Dispatcher for Running {
        fn resolve_token(&self, _: &str) -> Option<Grant> {
            None
        }
        fn resolve_tab_token(&self, t: &str) -> Option<String> {
            (t == "secret").then(|| "t1".to_string())
        }
        fn call(&self, ctx: &CallContext, m: Method, p: Value) -> Result<Value, CtlError> {
            self.seen.lock().unwrap().push((m, p, ctx.tab.clone()));
            let mut busy = self.busy.lock().unwrap();
            if *busy > 0 {
                *busy -= 1;
                return Err(CtlError::new(code::BUSY, "restoring"));
            }
            self.answer.clone()
        }
    }

    fn running(busy: u32, answer: Result<Value, CtlError>) -> (Arc<Running>, Client<MemWire>) {
        let d = Arc::new(Running {
            busy: Mutex::new(busy),
            answer,
            seen: Mutex::default(),
        });
        let shared = Shared::new(d.clone(), ServerConfig::default());
        let (server_end, client) = pair();
        let handle = ConnHandle::new(1);
        shared.hub.add(handle.clone());
        std::thread::spawn(move || {
            serve_connection(&server_end, &shared, &handle);
            server_end.close();
        });
        (d, Client::new(client))
    }

    fn ask() -> OpenClaude {
        OpenClaude {
            folder: "p".into(),
            message: Some("fix the \"tests\"".into()),
            remote_control: true,
        }
    }

    const MS: Duration = Duration::from_millis(1);

    /// Rule 1827: outside a tab the new tab comes to the front; the ask is repeated while the saved tabs come back.
    #[test]
    fn the_command_waits_for_the_saved_tabs_and_opens_in_front() {
        let (d, mut c) = running(2, Ok(json!({"tab": "t3", "shell": "PowerShell 7"})));
        let line = open_with(
            &mut c,
            "C:\\p",
            &ask(),
            &Here::default(),
            Duration::from_secs(10),
            MS,
        )
        .unwrap();
        assert_eq!(line, "Opened a Claude tab in C:\\p.");
        let seen = d.seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[2].0, Method::OpenClaudeHere);
        assert_eq!(
            seen[2].1,
            json!({"folder": "C:\\p", "message": "fix the \"tests\"", "remote_control": true, "front": true})
        );
        assert_eq!(seen[2].2, None);
    }

    /// Inside a tab (an agent) it opens behind, and says which tab asked.
    #[test]
    fn inside_a_tab_it_opens_behind_and_names_its_tab() {
        let (d, mut c) = running(
            0,
            Ok(json!({"tab": "t3", "shell": "PowerShell 7", "instead_of": "Command Prompt"})),
        );
        let here = Here {
            tab_token: Some("secret".into()),
            server_pid: None,
            in_tab: true,
        };
        let line = open_with(&mut c, "/p", &ask(), &here, MS, MS).unwrap();
        assert_eq!(
            line,
            "Opened a Claude tab in /p, behind the tab in front (in PowerShell 7: Command Prompt cannot start Claude this way)."
        );
        let seen = d.seen.lock().unwrap();
        assert_eq!(seen[0].1["front"], false);
        assert_eq!(seen[0].2.as_deref(), Some("t1"));
    }

    #[test]
    fn a_refusal_and_an_endless_restore_are_one_line() {
        let no = Err(CtlError::new(code::NOT_FOUND, "there is no folder /p"));
        let (_, mut c) = running(0, no);
        let why = open_with(&mut c, "/p", &ask(), &Here::default(), MS, MS).unwrap_err();
        assert_eq!(why, "Flare refused: there is no folder /p");
        let (_, mut c) = running(u32::MAX, Ok(json!({})));
        let why = open_with(&mut c, "/p", &ask(), &Here::default(), MS * 20, MS).unwrap_err();
        assert_eq!(why, "Flare refused: restoring");
        let old = Err(CtlError::new(code::UNKNOWN_METHOD, "open.claude"));
        let (_, mut c) = running(0, old);
        let why = open_with(&mut c, "/p", &ask(), &Here::default(), MS, MS).unwrap_err();
        assert!(why.contains("too old"), "{why}");
    }

    /// The tab's secret goes to the Flare that made it only; any Flare's tab counts as being inside one.
    #[test]
    fn the_tabs_secret_goes_to_its_own_flare_only() {
        let env = |pipe: &'static str| {
            move |k: &str| match k {
                "FLARE_TAB_TOKEN" => Some("secret".to_string()),
                "FLARE_CTL_PIPE" => Some(pipe.to_string()),
                _ => None,
            }
        };
        let own = here(env("a"), "a");
        assert_eq!(
            (own.tab_token.as_deref(), own.in_tab),
            (Some("secret"), true)
        );
        let other = here(env("b"), "a");
        assert_eq!((other.tab_token, other.in_tab), (None, true));
        assert_eq!(here(|_| None, "a"), Here::default());
        assert!(here(|k| (k == "FLARE_TAB_ID").then(|| "x".into()), "a").in_tab);
    }

    /// Another program of this user can make the pipe's name first: in a tab, only the Flare that started the tab is
    /// spoken to, and a tab that does not say which one that is speaks to nobody.
    #[test]
    fn a_tab_speaks_only_to_the_flare_that_started_it() {
        let d: Arc<dyn Dispatcher> = Arc::new(Running {
            busy: Mutex::new(0),
            answer: Ok(json!({})),
            seen: Mutex::new(Vec::new()),
        });
        let me = std::process::id();
        let name = flare_ctl::pipe_name("flare-open-test", Some(&me.to_string()));
        let _server =
            flare_ctl::Server::start(&name, ServerConfig::default(), d).expect("the pipe");
        let at = |pid: Option<u32>| Here {
            tab_token: Some("secret".into()),
            server_pid: pid,
            in_tab: true,
        };
        let wait = Duration::from_secs(5);
        assert!(at(Some(me)).connect(&name, wait).is_ok());
        for bad in [None, Some(me + 1)] {
            assert!(
                matches!(at(bad).connect(&name, wait), Err(ClientError::Protocol(_))),
                "{bad:?}"
            );
        }
        assert!(Here::default().connect(&name, wait).is_ok());
    }

    #[test]
    fn a_folder_is_made_absolute_where_it_was_typed_and_must_be_there() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("p")).unwrap();
        std::fs::write(tmp.path().join("f"), "").unwrap();
        assert_eq!(folder_of("p", tmp.path()).unwrap(), tmp.path().join("p"));
        assert_eq!(
            folder_of("p/../p/.", tmp.path()).unwrap(),
            tmp.path().join("p")
        );
        assert_eq!(folder_of(".", tmp.path()).unwrap(), tmp.path());
        for bad in ["gone", "f"] {
            let why = folder_of(bad, tmp.path()).unwrap_err();
            assert!(why.starts_with("there is no folder "), "{why}");
        }
        #[cfg(windows)]
        let remote = ["//host.invalid/share", "//host.invalid/share/p/.."];
        // A Mac reads `//x` as `/x`, a local path; its network folders are the automounter's.
        #[cfg(not(windows))]
        let remote = ["/net/host.invalid/share", "/net/host.invalid/share/p/.."];
        for remote in remote {
            let why = folder_of(remote, tmp.path()).unwrap_err();
            assert!(why.contains("network folder"), "{why}");
        }
        #[cfg(windows)]
        {
            let why = folder_of("p", Path::new(r"\\host.invalid\share")).unwrap_err();
            assert!(why.contains("network folder"), "{why}");
        }
    }

    /// The owner's words: agents open one only when asked.
    #[test]
    fn the_help_says_it_is_for_when_the_person_asked() {
        assert!(HELP.contains("only when the person asked"));
        assert!(HELP.contains(&flare_shells::first::MESSAGE_MAX.to_string()));
        for flag in ["--claude", "--message", "--no-remote-control", "--on"] {
            assert!(HELP.contains(flag), "{flag}");
        }
        // What the caller's own shell does to a message before Flare can see it, and what is refused.
        for told in ["single quotes", "MSYS_NO_PATHCONV=1", "$()", "--name=value"] {
            assert!(HELP.contains(told), "{told}");
        }
    }
}
