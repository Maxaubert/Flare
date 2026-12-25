//! `flare sessions [--json]` (issue #61): a command that prints the running Flare's tabs for the person's own tools, then
//! exits: per tab its name, folder, machine, agent, session id, state and when the state last changed.
//!
//! It runs where `flare open --on` runs (before the e2e set-up, the lock and any window), finds this profile's Flare on
//! its pipe and never starts one: with none running it says so and exits 3.
//!
//! It says `hello` with this run's list key from the profile, the only token that opens `sessions.list`
//! (`session_list`). In a tab of the asked Flare it shows the tab's secret too, so an agent's tab gets itself only; in a
//! tab of another Flare it stops, since that Flare's secret says nothing to this one. The key is never printed or logged.

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use flare_ctl::framing::Wire;
use flare_ctl::text::clean_text;
use flare_ctl::{Client, ClientError, HelloParams, Method, code};
use serde_json::{Value, json};

use crate::cli_claude::{Here, here};
use crate::config::SessionsCmd;

const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// How long a Flare that is still starting (its saved tabs are opening, or its window does not answer yet) is asked again,
/// and how often.
const RESTORE_WAIT: Duration = Duration::from_secs(60);
const RESTORE_POLL: Duration = Duration::from_millis(250);

/// The exit code when no Flare runs on this profile.
const NOT_RUNNING: i32 = 3;

/// The longest cell of the table, in characters.
const CELL_MAX: usize = 1000;

/// `flare sessions --help`.
pub const HELP: &str = "\
flare sessions: list the tabs of the running Flare

  flare sessions [--json]
      Prints each tab's state, when the state last changed (UTC), agent, name,
      machine (for a tab on a linked machine), folder and Claude session id.
      --json    one line of JSON with a version field, for scripts

      The states are working, finished, question, failed, idle, and none for a
      tab with no agent. Never a transcript, a prompt or a question's words.

      In a tab where an agent runs, only that tab is listed.

      PowerShell waits for the command only when its output is read, for
      example: flare sessions --json | Out-String

      Exit codes: 0 the list was printed, 1 it failed (one line says why),
      3 no Flare runs on this profile. It never starts a Flare.

  flare ./sessions
      Opens a tab in a folder named sessions.";

/// A Flare that does not know the key, the tab's secret or the method.
const NOT_TAKEN: &str = "the running Flare did not take the command; it may be an older build, so install the newer one and restart Flare, or this shell may be from before Flare last started";

const OTHER_FLARE: &str =
    "this is a tab of another Flare; run the command in a terminal outside it";

const OWN_NOTE: &str = "an agent runs in this tab, so only this tab is listed";

/// Pure: the exit code and the line of a failed connect. A busy Flare is a timeout, and it runs (rule 1612).
fn connect_failure(e: &ClientError) -> (i32, String) {
    match e {
        ClientError::Io(io)
            if matches!(
                io.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            (NOT_RUNNING, "no Flare runs on this profile".into())
        }
        e => (1, format!("could not reach the running Flare: {e}")),
    }
}

/// Says `hello` with the key and asks for the list, again (up to `wait`) while the saved tabs are still opening or the
/// window did not take the question in time. The call only reads, so asking again is safe.
fn list_with<W: Wire>(
    c: &mut Client<W>,
    key: &str,
    here: &Here,
    wait: Duration,
    poll: Duration,
) -> Result<Value, String> {
    c.hello(
        &HelloParams {
            client: "flare-sessions".into(),
            version: crate::app_facts::version().into(),
            token: Some(key.into()),
            tab_token: here.tab_token.clone(),
            no_events: true,
        },
        CONNECT_WAIT,
    )
    .map_err(|e| match e {
        ClientError::Remote(e) if e.code == code::UNAUTHORIZED => NOT_TAKEN.to_string(),
        e => format!("the running Flare did not take the command: {e}"),
    })?;
    let m = Method::SessionsList;
    let end = Instant::now() + wait;
    loop {
        match c.call(m, json!({}), m.timeout() + Duration::from_secs(5)) {
            Ok(v) => return Ok(v),
            Err(ClientError::Remote(e))
                if (e.code == code::BUSY || e.code == code::TIMEOUT) && Instant::now() < end =>
            {
                std::thread::sleep(poll); // sync-ok: the command waits for the saved tabs
            }
            Err(ClientError::Remote(e))
                if e.code == code::UNKNOWN_METHOD || e.code == code::UNAUTHORIZED =>
            {
                return Err(NOT_TAKEN.into());
            }
            Err(ClientError::Remote(e)) => return Err(format!("Flare refused: {}", e.message)),
            Err(e) => return Err(format!("Flare did not answer: {e}")),
        }
    }
}

/// The running Flare's answer, or the exit code and the line that says why there is none.
fn list(user_data_dir: Option<&Path>) -> Result<Value, (i32, String)> {
    let (profile, pipe) = crate::serve_remote::profile_and_pipe(user_data_dir);
    let pipe = pipe.ok_or((1, "no pipe name for this user".to_string()))?;
    let here = here(|k| std::env::var(k).ok(), &pipe);
    if here.in_tab && here.tab_token.is_none() {
        return Err((1, OTHER_FLARE.into()));
    }
    let mut c = here
        .connect(&pipe, CONNECT_WAIT)
        .map_err(|e| connect_failure(&e))?;
    // After the connect: a Flare writes its key before it takes the first caller.
    let key = crate::session_list::read_key(&profile).ok_or((1, NOT_TAKEN.to_string()))?;
    list_with(&mut c, &key, &here, RESTORE_WAIT, RESTORE_POLL).map_err(|why| (1, why))
}

/// Pure: the answer as a table, a header and one line per tab. Every cell is cleaned: a folder's name can hold an escape
/// sequence, and this goes to a terminal.
fn table(answer: &Value) -> String {
    const COLUMNS: [(&str, &str); 7] = [
        ("STATE", "state"),
        ("CHANGED (UTC)", "changed_at"),
        ("AGENT", "agent"),
        ("NAME", "name"),
        ("MACHINE", "machine"),
        ("FOLDER", "folder"),
        ("SESSION", "session"),
    ];
    let mut rows = vec![COLUMNS.map(|(head, _)| head.to_string())];
    for tab in answer["tabs"].as_array().into_iter().flatten() {
        rows.push(COLUMNS.map(|(_, field)| {
            let cell = clean_text(tab[field].as_str().unwrap_or_default(), CELL_MAX);
            if cell.is_empty() {
                "-".to_string()
            } else {
                cell
            }
        }));
    }
    let mut widths = [0usize; COLUMNS.len()];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(widths)
                .map(|(cell, w)| format!("{cell:<w$}"))
                .collect();
            cells.join("  ").trim_end().to_string()
        })
        .collect();
    lines.join("\n")
}

/// Prints `text`. The exit code: a reader that has gone (`| head`) is no failure.
fn put(out: &mut dyn Write, text: &str) -> i32 {
    match writeln!(out, "{text}").and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            eprintln!("flare: could not print the list: {e}");
            1
        }
        _ => 0,
    }
}

/// Runs the command. The exit code: 0 printed, 3 when no Flare runs, 1 for any other failure (one line on stderr).
pub fn run(cmd: SessionsCmd, user_data_dir: Option<&Path>) -> i32 {
    let mut out = std::io::stdout();
    if cmd == SessionsCmd::Help {
        return put(&mut out, HELP);
    }
    let answer = match list(user_data_dir) {
        Ok(v) => v,
        Err((code, why)) => {
            eprintln!("flare: {why}");
            return code;
        }
    };
    if answer["scope"] == "own" {
        eprintln!("flare: {OWN_NOTE}");
    }
    let text = if cmd == SessionsCmd::Json {
        answer.to_string()
    } else {
        table(&answer)
    };
    put(&mut out, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_ctl::framing::testwire::{MemWire, pair};
    use flare_ctl::session::{ConnHandle, Shared, serve_connection};
    use flare_ctl::{CallContext, CtlError, Dispatcher, Grant, ServerConfig};
    use std::sync::{Arc, Mutex};

    const KEY: &str = "list-key";
    const MS: Duration = Duration::from_millis(1);

    /// One call as the running Flare saw it: the method, its params, the grant and the tab.
    type Seen = (Method, Value, String, Option<String>);

    /// The running Flare as the command meets it: `busy_code` for the first `busy` asks, then `answer`. An older one does
    /// not know the key.
    struct Running {
        busy: Mutex<u32>,
        busy_code: &'static str,
        answer: Result<Value, CtlError>,
        knows_key: bool,
        seen: Mutex<Vec<Seen>>,
    }

    impl Dispatcher for Running {
        fn resolve_token(&self, t: &str) -> Option<Grant> {
            (self.knows_key && t == KEY).then_some(Grant::Lister)
        }
        fn resolve_tab_token(&self, t: &str) -> Option<String> {
            (t == "secret").then(|| "t1".to_string())
        }
        fn call(&self, ctx: &CallContext, m: Method, p: Value) -> Result<Value, CtlError> {
            self.seen
                .lock()
                .unwrap()
                .push((m, p, ctx.grant.kind().into(), ctx.tab.clone()));
            let mut busy = self.busy.lock().unwrap();
            if *busy > 0 {
                *busy -= 1;
                return Err(CtlError::new(self.busy_code, "restoring"));
            }
            self.answer.clone()
        }
    }

    fn running(
        busy: u32,
        knows_key: bool,
        answer: Result<Value, CtlError>,
    ) -> (Arc<Running>, Client<MemWire>) {
        running_with(code::BUSY, busy, knows_key, answer)
    }

    fn running_with(
        busy_code: &'static str,
        busy: u32,
        knows_key: bool,
        answer: Result<Value, CtlError>,
    ) -> (Arc<Running>, Client<MemWire>) {
        let d = Arc::new(Running {
            busy: Mutex::new(busy),
            busy_code,
            answer,
            knows_key,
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

    fn answer() -> Value {
        json!({
            "version": 1,
            "scope": "all",
            "tabs": [
                {
                    "name": "work",
                    "folder": "/w",
                    "machine": null,
                    "agent": "claude",
                    "session": "b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9",
                    "state": "working",
                    "changed_at": "2023-11-14T22:13:20.123Z",
                },
                {
                    "name": "p",
                    "folder": "/Users/me/p",
                    "machine": "mac",
                    "agent": "codex",
                    "session": null,
                    "state": "question",
                    "changed_at": "2023-11-14T22:13:21.000Z",
                },
                {
                    "name": "shell",
                    "folder": "/s",
                    "machine": null,
                    "agent": null,
                    "session": null,
                    "state": "none",
                    "changed_at": "2023-11-14T22:13:22.000Z",
                },
            ],
        })
    }

    #[test]
    fn the_command_shows_the_key_and_its_tab_and_hands_the_answer_on() {
        let (d, mut c) = running(0, true, Ok(answer()));
        let here = Here {
            tab_token: Some("secret".into()),
            server_pid: None,
            in_tab: true,
        };
        assert_eq!(list_with(&mut c, KEY, &here, MS, MS).unwrap(), answer());
        let seen = d.seen.lock().unwrap();
        assert_eq!(
            *seen,
            [(
                Method::SessionsList,
                json!({}),
                "lister".to_string(),
                Some("t1".to_string())
            )]
        );
    }

    #[test]
    fn the_command_waits_for_the_saved_tabs_and_an_endless_restore_is_one_line() {
        let (d, mut c) = running(2, true, Ok(answer()));
        let wait = Duration::from_secs(10);
        let got = list_with(&mut c, KEY, &Here::default(), wait, MS).unwrap();
        assert_eq!(got, answer());
        let seen = d.seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[2].3, None);
        let (_, mut c) = running(u32::MAX, true, Ok(answer()));
        let why = list_with(&mut c, KEY, &Here::default(), MS * 20, MS).unwrap_err();
        assert_eq!(why, "Flare refused: restoring");
    }

    /// A slow cold start: the channel is up before the window takes a question.
    #[test]
    fn the_command_asks_again_when_the_window_did_not_answer_in_time() {
        let (d, mut c) = running_with(code::TIMEOUT, 2, true, Ok(answer()));
        let wait = Duration::from_secs(10);
        let got = list_with(&mut c, KEY, &Here::default(), wait, MS).unwrap();
        assert_eq!(got, answer());
        assert_eq!(d.seen.lock().unwrap().len(), 3);
        let (_, mut c) = running_with(code::TIMEOUT, u32::MAX, true, Ok(answer()));
        let why = list_with(&mut c, KEY, &Here::default(), MS * 20, MS).unwrap_err();
        assert_eq!(why, "Flare refused: restoring");
    }

    #[test]
    fn an_older_flare_and_a_refusal_are_one_line() {
        let (d, mut c) = running(0, false, Ok(answer()));
        let why = list_with(&mut c, KEY, &Here::default(), MS, MS).unwrap_err();
        assert_eq!(why, NOT_TAKEN);
        assert!(d.seen.lock().unwrap().is_empty());
        let old = Err(CtlError::new(code::UNKNOWN_METHOD, "sessions.list"));
        let (_, mut c) = running(0, true, old);
        let why = list_with(&mut c, KEY, &Here::default(), MS, MS).unwrap_err();
        assert_eq!(why, NOT_TAKEN);
        let hidden = Err(CtlError::new(code::UNAVAILABLE, "this session shows on pc"));
        let (_, mut c) = running(0, true, hidden);
        let why = list_with(&mut c, KEY, &Here::default(), MS, MS).unwrap_err();
        assert_eq!(why, "Flare refused: this session shows on pc");
    }

    #[test]
    fn the_connect_error_decides_the_exit_code() {
        let io = |k: ErrorKind| ClientError::Io(std::io::Error::from(k));
        for gone in [ErrorKind::NotFound, ErrorKind::ConnectionRefused] {
            let (code, why) = connect_failure(&io(gone));
            assert_eq!(
                (code, why.as_str()),
                (NOT_RUNNING, "no Flare runs on this profile")
            );
        }
        for there in [
            ClientError::Timeout,
            io(ErrorKind::PermissionDenied),
            ClientError::Protocol("the pipe is served by another user".into()),
        ] {
            assert_eq!(connect_failure(&there).0, 1, "{there:?}");
        }
    }

    #[test]
    fn the_table_has_a_header_and_a_line_per_tab() {
        assert_eq!(
            table(&answer()),
            "\
STATE     CHANGED (UTC)             AGENT   NAME   MACHINE  FOLDER       SESSION
working   2023-11-14T22:13:20.123Z  claude  work   -        /w           b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9
question  2023-11-14T22:13:21.000Z  codex   p      mac      /Users/me/p  -
none      2023-11-14T22:13:22.000Z  -       shell  -        /s           -"
        );
        assert_eq!(
            table(&json!({"version": 1, "scope": "all", "tabs": []})),
            "STATE  CHANGED (UTC)  AGENT  NAME  MACHINE  FOLDER  SESSION"
        );
    }

    /// The table goes to a terminal: a folder's name cannot send it a sequence or add a line.
    #[test]
    fn an_escape_sequence_in_a_name_does_not_reach_the_table() {
        let mut v = answer();
        v["tabs"][0]["folder"] = json!("/w\u{1b}]0;x\u{7}\n/y\u{9b}2J");
        v["tabs"][1]["name"] = json!("\u{1b}\r");
        let text = table(&v);
        assert!(
            text.chars().all(|c| c == '\n' || !c.is_control()),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 4);
        assert!(text.contains("/w ]0;x /y 2J"), "{text}");
    }

    /// `flare sessions | head -1` is no failure; a full disk is.
    #[test]
    fn a_reader_that_has_gone_is_no_failure() {
        struct Broken(ErrorKind);
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(put(&mut Broken(ErrorKind::BrokenPipe), "x"), 0);
        assert_eq!(put(&mut Broken(ErrorKind::StorageFull), "x"), 1);
        let mut out = Vec::new();
        assert_eq!(put(&mut out, "x"), 0);
        assert_eq!(out, b"x\n");
    }

    #[test]
    fn the_help_names_the_exit_codes_and_the_limits() {
        for told in [
            "--json",
            "0 the list was printed",
            "1 it failed",
            &format!("{NOT_RUNNING} no Flare runs"),
            "flare ./sessions",
            "only that tab is listed",
        ] {
            assert!(HELP.contains(told), "{told}");
        }
    }
}
