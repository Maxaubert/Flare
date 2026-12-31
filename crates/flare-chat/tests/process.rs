//! The run against a stand-in program: this test binary itself, started again as the test [`stand_in`]. No real tool.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use flare_chat::claude::{self, ClaudeTalk};
use flare_chat::codex::{self, Codex};
use flare_chat::run::{Place, Run, Talk, environment};
use flare_chat::writer::{Side, Take, Writers};
use flare_chat::{Attachments, End, Event};
use serde_json::{Value, json};

/// What the stand-in is to do.
const HOW: &str = "FLARE_CHAT_STAND_IN";
const LONG: Duration = Duration::from_secs(60);

/// Not a test on its own: macOS guards of this binary run as this test.
#[cfg(target_os = "macos")]
#[test]
fn guard_entry() {
    flare_proc::guard::run_if_guard();
}

/// Not a test on its own: what the other tests start.
#[test]
fn stand_in() {
    let Ok(how) = std::env::var(HOW) else {
        return;
    };
    // The harness has begun a line of its own.
    say("");
    match how.as_str() {
        "claude" => as_claude(),
        "codex" => as_codex(),
        "sleep" => {
            std::fs::write("up", "").expect("a file");
            std::thread::sleep(LONG);
        }
        "leaves" => leaves(false, 0),
        "holds" => leaves(true, 0),
        #[cfg(windows)]
        "escapes" => leaves(false, flare_proc::job::BREAKAWAY),
        "quiet" => quiet(),
        "deaf" => deaf(),
        other => panic!("{other}"),
    }
    std::process::exit(0);
}

/// Past the harness, which keeps what `print!` says.
fn say(l: &str) {
    let mut out = std::io::stdout();
    writeln!(out, "{l}")
        .and_then(|()| out.flush())
        .expect("a line");
}

fn lines() -> impl Iterator<Item = Value> {
    let all = std::io::stdin().lines().map_while(Result::ok);
    all.map(|l| serde_json::from_str(&l).expect("json"))
}

/// Answers each message with its arguments, its token and what the message holds.
fn as_claude() {
    let args: Vec<String> = std::env::args().collect();
    let at = args
        .iter()
        .position(|a| a == "--session-id" || a == "--resume");
    let session = at.map(|i| args[i + 1].clone()).expect("a session");
    say(&json!({"type": "system", "subtype": "hook_response", "hook_event": "SessionStart", "output": "x", "session_id": session}).to_string());
    for l in lines() {
        if l["type"] != "user" {
            continue;
        }
        let token = std::env::var("FLARE_TAB_TOKEN").unwrap_or_default();
        let has = json!({"args": args, "token": token, "outer": std::env::var("CLAUDECODE").is_ok(), "content": l["message"]["content"]});
        for m in [
            json!({"type": "system", "subtype": "init", "session_id": session, "model": "m", "permissionMode": "default"}),
            json!({"type": "user", "uuid": l["uuid"], "isReplay": true, "message": l["message"]}),
            json!({"type": "never_heard_of", "n": 1}),
            json!({"type": "result", "subtype": "success", "result": has.to_string()}),
        ] {
            say(&m.to_string());
        }
    }
    // Its input closed. The session's file is written yet.
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write("written", "").expect("the last write");
}

/// Takes a message, and nothing stops it.
fn deaf() {
    for l in lines() {
        if l["type"] == "user" {
            let back = json!({"type": "user", "uuid": l["uuid"], "isReplay": true, "message": l["message"]});
            say(&back.to_string());
        }
    }
    std::thread::sleep(LONG);
}

/// Refuses the session.
fn as_codex() {
    for l in lines() {
        let id = &l["id"];
        match l["method"].as_str() {
            Some("initialize") => say(&json!({"id": id, "result": {}}).to_string()),
            Some("account/read") => {
                say(&json!({"id": id, "result": {"account": {}}}).to_string());
            }
            // The folder it was started in and the one it was told, in the model's place.
            Some("thread/start") => {
                let own = std::env::current_dir().expect("a folder");
                let told = l["params"]["cwd"].as_str().expect("a folder");
                let model = format!("{} {told}", own.display());
                let r = json!({"thread": {"id": "t"}, "model": model});
                say(&json!({"id": id, "result": r}).to_string());
            }
            Some("thread/resume") => {
                let e = json!({"message": "no rollout found for thread id x"});
                say(&json!({"id": id, "error": e}).to_string());
            }
            _ => {}
        }
    }
}

/// Starts another one (Windows: with these flags), writes its process id down and ends, or stays when `holds`.
// It is left running on purpose: that the run ends it is what the tests look at.
#[allow(clippy::zombie_processes)]
fn leaves(holds: bool, flags: u32) {
    let mut c = Command::new(std::env::current_exe().expect("this program"));
    c.args(["stand_in", "--exact", "--nocapture"])
        .env(HOW, "sleep")
        .stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, flags);
    #[cfg(not(windows))]
    let _ = flags;
    let child = c.spawn().expect("it starts");
    // It says its first lines before the run is gone: a write to a closed pipe would end it.
    let from = Instant::now();
    while !Path::new("up").exists() && from.elapsed() < LONG {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::write("pid.new", child.id().to_string()).expect("a file");
    std::fs::rename("pid.new", "pid").expect("a file");
    eprintln!("last words");
    if holds {
        std::thread::sleep(LONG);
    }
}

/// Closes its output and goes on.
fn quiet() {
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        // SAFETY: the output is this program's own; nothing uses it after this.
        drop(unsafe { OwnedHandle::from_raw_handle(std::io::stdout().as_raw_handle()) });
    }
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: the output is this program's own; nothing uses it after this.
        drop(unsafe { OwnedFd::from_raw_fd(std::io::stdout().as_raw_fd()) });
    }
    std::thread::sleep(LONG);
}

fn alive(pid: u32) -> bool {
    #[cfg(windows)]
    return flare_proc::job::pid_alive(pid);
    #[cfg(target_os = "macos")]
    return flare_proc::alive(pid);
}

fn place(dir: &Path, how: &str) -> Place {
    #[cfg(target_os = "macos")]
    flare_proc::guard::use_test_entry("guard_entry").expect("a guard");
    let mut all: Vec<(String, String)> = std::env::vars().collect();
    all.push(("CLAUDECODE".into(), "1".into()));
    let own = [
        (HOW.to_string(), how.to_string()),
        ("FLARE_TAB_TOKEN".to_string(), "secret".to_string()),
    ];
    Place {
        program: std::env::current_exe().expect("this program"),
        folder: dir.to_path_buf(),
        env: environment(&all, None, None, None, None, &own),
    }
}

/// Starts the stand-in with a tool's own arguments behind the harness's.
fn start(dir: &Path, how: &str, args: Vec<String>, talk: Box<dyn Talk>) -> (Run, Receiver<Event>) {
    let own = ["stand_in", "--exact", "--nocapture", "--"].map(String::from);
    let args: Vec<String> = own.into_iter().chain(args).collect();
    let (tx, rx) = channel();
    let run = Run::start(&place(dir, how), &args, talk, move |e| drop(tx.send(e)));
    (run.expect("it starts"), rx)
}

fn next(rx: &Receiver<Event>) -> Event {
    rx.recv_timeout(LONG / 2).expect("an event")
}

fn closed(rx: &Receiver<Event>) -> Option<String> {
    loop {
        if let Event::Closed { error } = next(rx) {
            assert_eq!(next(rx), Event::Gone, "now the session is free");
            assert!(rx.recv().is_err(), "nothing comes after it");
            return error;
        }
    }
}

/// The process that `leaves` started, once it has written it down.
fn left(dir: &Path) -> u32 {
    let from = Instant::now();
    loop {
        if let Ok(pid) = std::fs::read_to_string(dir.join("pid")) {
            return pid.parse().expect("a number");
        }
        assert!(from.elapsed() < LONG / 2, "it starts none");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn plain() -> Box<dyn Talk> {
    Box::new(ClaudeTalk::default())
}

#[test]
fn a_session_goes_on_with_all_that_flare_gives_it_and_is_written_when_closed_is_said() {
    let dir = tempfile::tempdir().expect("a folder");
    let picture = dir.path().join("a.png");
    std::fs::write(&picture, b"\x89PNG\r\n\x1a\n").expect("a picture");
    let id = "0b0c0d0e-0000-4000-8000-000000000001";
    let s = claude::Start {
        session: id.into(),
        resume: true,
        extra: vec!["--plugin-dir".into(), "my plugin".into()],
        ..claude::Start::default()
    };
    let (mut run, rx) = start(dir.path(), "claude", s.args(), plain());
    // Named before a word is said to it.
    assert_eq!(next(&rx), Event::Session(id.into()));
    assert!(matches!(next(&rx), Event::Other { kind, .. } if kind == "system/hook_response"));
    let mut with = Attachments::default();
    with.add(&picture).expect("it goes along");
    assert!(run.say_with("m1", "Look", &with));
    let mut got = Vec::new();
    while !matches!(got.last(), Some(Event::TurnEnd(_))) {
        got.push(next(&rx));
    }
    assert!(got.contains(&Event::Took("m1".into())));
    assert!(
        got.iter()
            .any(|e| matches!(e, Event::Other { kind, .. } if kind == "never_heard_of"))
    );
    assert_eq!(got.last(), Some(&Event::TurnEnd(End::Done)));
    let text = got.iter().find_map(|e| match e {
        Event::Text(t) => serde_json::from_str::<Value>(t).ok(),
        _ => None,
    });
    let has = text.expect("its answer");
    let args: Vec<&str> = has["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    assert!(args.ends_with(&["--plugin-dir", "my plugin"]), "{args:?}");
    assert!(args.windows(2).any(|a| a == ["--resume", id]));
    assert_eq!(
        (&has["token"], &has["outer"]),
        (&json!("secret"), &json!(false))
    );
    assert!(!args.iter().any(|a| a.contains("secret")));
    assert_eq!(has["content"][0]["type"], "image");
    // The terminal wants the session: it gets it only when the chat has written its last.
    let mut w = Writers::default();
    let Take::Yours(chat) = w.take(id, Side::Chat) else {
        panic!("nobody has it");
    };
    let Take::Wait { mine, .. } = w.take(id, Side::Terminal) else {
        panic!("the chat has it");
    };
    run.finish();
    assert_eq!(closed(&rx), None);
    assert!(dir.path().join("written").exists());
    assert!(!alive(run.pid()));
    assert_eq!(w.heard(chat, &Event::Gone), Some((Side::Terminal, mine)));
    assert!(!run.say("m2", "Too late"));
}

#[test]
fn closed_waits_for_what_the_program_left_running() {
    // As an npm script does that ends before its Node. Its child holds the output open, too.
    let dir = tempfile::tempdir().expect("a folder");
    let (_run, rx) = start(dir.path(), "leaves", Vec::new(), plain());
    let error = closed(&rx);
    assert!(error.is_some_and(|e| e.contains("last words")));
    assert!(!alive(left(dir.path())));
}

/// One that got out of the job is not Flare's to end, but it holds the output open: the chat ends all the same.
#[cfg(windows)]
#[test]
fn closed_does_not_wait_for_one_that_got_out() {
    let dir = tempfile::tempdir().expect("a folder");
    let (run, rx) = start(dir.path(), "escapes", Vec::new(), plain());
    let error = closed(&rx);
    let out = left(dir.path());
    let lives = alive(out);
    // Only the one that this test started.
    let end = Command::new("taskkill")
        .args(["/f", "/pid", &out.to_string()])
        .output();
    assert!(end.is_ok_and(|o| o.status.success()));
    assert!(lives, "it was to get out");
    assert!(error.is_some_and(|e| e.contains("last words")));
    assert!(!alive(run.pid()));
}

#[test]
fn a_kill_and_a_drop_end_the_whole_tree() {
    let dir = tempfile::tempdir().expect("a folder");
    let (run, rx) = start(dir.path(), "holds", Vec::new(), plain());
    let (own, child) = (run.pid(), left(dir.path()));
    assert!(alive(own) && alive(child));
    assert!(run.end());
    assert!(!alive(own) && !alive(child), "its end waits for all of it");
    closed(&rx);

    let dir = tempfile::tempdir().expect("a folder");
    let (run, rx) = start(dir.path(), "holds", Vec::new(), plain());
    let (own, child) = (run.pid(), left(dir.path()));
    drop(run);
    closed(&rx);
    assert!(!alive(own) && !alive(child));
}

#[test]
fn a_program_that_says_no_more_but_stays_is_ended() {
    let dir = tempfile::tempdir().expect("a folder");
    let (run, rx) = start(dir.path(), "quiet", Vec::new(), plain());
    closed(&rx);
    assert!(!alive(run.pid()));
}

#[test]
fn a_tool_that_does_not_stop_is_ended_and_the_chat_says_why() {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut run, rx) = start(dir.path(), "deaf", Vec::new(), plain());
    let soon = Duration::from_millis(500);
    assert!(!run.stop_within(soon), "there is nothing to stop");
    assert!(run.say("m1", "Hi"));
    assert_eq!(next(&rx), Event::Took("m1".into()));
    let from = Instant::now();
    assert!(run.stop_within(soon));
    // Said again, it gives it no more time.
    assert!(run.stop_within(LONG));
    let error = closed(&rx).expect("why");
    assert!(error.contains("did not stop"), "{error}");
    assert!(from.elapsed() >= soon);
    assert!(!alive(run.pid()));
}

#[test]
fn a_tool_that_refuses_the_session_is_gone_when_it_is_said() {
    let dir = tempfile::tempdir().expect("a folder");
    let s = codex::Start {
        session: Some("x".into()),
        ..codex::Start::default()
    };
    let (mut run, rx) = start(
        dir.path(),
        "codex",
        s.args(),
        Box::new(Codex::new(s.clone())),
    );
    let error = closed(&rx).expect("why");
    assert_eq!(flare_chat::lost(&error), Some(flare_chat::Lost::Unknown));
    assert!(!alive(run.pid()));
    assert!(!run.say("a", "Hi"));
}

/// However the tab wrote the folder, Codex's process and its chat are in the same one.
#[test]
fn codex_starts_in_the_folder_that_it_is_told() {
    let dir = tempfile::tempdir().expect("a folder");
    let plain = dir.path().to_string_lossy().into_owned();
    let mut forms = vec![plain.clone(), format!("{plain}/")];
    if cfg!(windows) {
        forms.extend([format!(r"\\?\{plain}"), plain.replace('\\', "/")]);
    }
    for said in forms {
        let folder = flare_chat::folder::start_folder(Path::new(&said)).expect("it is there");
        let s = codex::Start {
            folder: folder.to_string_lossy().into_owned(),
            ..codex::Start::default()
        };
        let talk = Box::new(Codex::new(s.clone()));
        let (run, rx) = start(&folder, "codex", s.args(), talk);
        let Event::Ready { model, .. } = next(&rx) else {
            panic!("it is up");
        };
        // A Mac's temp folder is behind a link.
        let own = std::fs::canonicalize(&plain).expect("a folder");
        let own = own.to_string_lossy().replace(r"\\?\", "");
        assert!(
            model == format!("{plain} {plain}") || model == format!("{own} {plain}"),
            "{said}"
        );
        assert!(run.end());
    }
}

#[test]
fn a_program_with_no_whole_path_is_not_started() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut p = place(dir.path(), "sleep");
    p.program = PathBuf::from("claude");
    assert!(Run::start(&p, &[], plain(), |_| {}).is_err());
}
