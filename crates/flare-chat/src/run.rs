//! The tool's process. Five small threads of its own read, write, keep its last error words and wait for its end: the
//! caller never waits for it.
//!
//! [`Event::Closed`] comes last, and only once the process and all that it started are gone: from then on another program
//! may write to the session ([`crate::writer`]).

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use flare_shells::env::{CtlEnv, Env, PluginEnv, pty_env};

use crate::attach::Attachments;
use crate::event::{Event, Mode, Reply};
use crate::tree::Tree;

/// Longest line taken from a tool (a picture in a step's result is one line). A longer one ends the process.
const LINE_MAX: u64 = 64 * 1024 * 1024;
/// How many of its last error lines are kept, and how much of each.
const ERRORS: usize = 6;
const ERROR_MAX: usize = 400;
/// Lines that were read and not looked at yet. With more, the tool waits.
const AHEAD: usize = 4;
/// How long its last error words are waited for once it says no more.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// How long a process that says no more may take to end by itself (it may still write its session's file).
const LAST_STEPS: Duration = Duration::from_secs(5);
/// Variables of a Codex that this app was started from.
const CODEX_MARKS: [&str; 4] = [
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
];

/// One tool's own words. No process in here: what is to be sent waits in [`Talk::lines`].
pub trait Talk: Send {
    /// What goes first.
    fn hello(&mut self);
    /// The person's message; `id` (a UUID) comes back in [`Event::Took`].
    fn say(&mut self, id: &str, text: &str) {
        self.say_with(id, text, &Attachments::default());
    }
    /// The same, with pictures and files.
    fn say_with(&mut self, id: &str, text: &str, with: &Attachments);
    /// How it asks for permission. False when the tool has no such thing.
    fn mode(&mut self, _mode: &Mode) -> bool {
        false
    }
    fn model(&mut self, model: &str);
    /// Stops the turn that runs; the process stays.
    fn stop(&mut self);
    /// False when the question waits no more, or when this is no answer to it.
    fn reply(&mut self, id: &str, reply: &Reply) -> bool;
    /// One line from the tool. After an [`Event::Closed`] nothing more is read from it.
    fn line(&mut self, line: &str) -> Vec<Event>;
    /// The lines to send now.
    fn lines(&mut self) -> Vec<String>;
}

/// Lines for the writer's thread; `None` once the process is told to end (its input closes with the last sender).
type Lines = Arc<Mutex<Option<Sender<String>>>>;

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends what `talk` has to say. `talk` is locked by the caller, so the lines of two threads keep their order.
fn send(talk: &mut dyn Talk, lines: &Lines) -> bool {
    let all = talk.lines();
    let tx = held(lines);
    tx.as_ref()
        .is_some_and(|tx| all.into_iter().all(|l| tx.send(l).is_ok()))
}

/// Where and how a tool's process runs.
pub struct Place {
    /// Its whole path.
    pub program: PathBuf,
    /// The chat's own folder.
    pub folder: PathBuf,
    /// ALL of its variables: nothing of this app's own environment is passed on. The caller leaves out what names another
    /// session (this app may itself have been started from an AI tool or another terminal).
    pub env: Vec<(String, String)>,
}

/// The variables for [`Place::env`]: what a shell in a tab gets of this app's own `all` (`pty_env`: no other session's
/// marks, Flare's plugin, the control channel with the tab's token), without a Codex's own. `own` goes over all of it. A
/// secret belongs in here, never in an argument.
pub fn environment(
    all: &[(String, String)],
    plugin: Option<&PluginEnv>,
    is_ours: Option<&dyn Fn(&str) -> bool>,
    tab: Option<&str>,
    ctl: Option<&CtlEnv>,
    own: &[(String, String)],
) -> Env {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut env = pty_env(all, None, plugin, is_ours, tab, ctl);
    env.retain(|(k, _)| {
        !CODEX_MARKS.iter().any(|m| same(m, k)) && !own.iter().any(|(o, _)| same(o, k))
    });
    env.extend(own.iter().cloned());
    env
}

/// Said once the process and all that it started are gone.
#[derive(Default)]
struct Gone(Mutex<bool>, Condvar);

impl Gone {
    fn say(&self) {
        *held(&self.0) = true;
        self.1.notify_all();
    }

    /// Waits for it, `max` at most. BLOCKING: for the run's own threads, and for [`Run::end`].
    fn within(&self, max: Duration) -> bool {
        // sync-ok: the documented blocking wait, for a time
        let r = self.1.wait_timeout_while(held(&self.0), max, |gone| !*gone);
        *r.unwrap_or_else(PoisonError::into_inner).0
    }
}

/// A tool's process that runs. Dropped, the process ends.
pub struct Run {
    talk: Arc<Mutex<Box<dyn Talk>>>,
    lines: Lines,
    tree: Arc<Tree>,
    gone: Arc<Gone>,
    pid: u32,
}

impl Run {
    /// Starts it with no window, in a job or behind a guard of its own (rule 1053). `on` hears every event, on the reader's
    /// thread. A start reads the disk: not for a window's thread.
    pub fn start(
        place: &Place,
        args: &[String],
        talk: Box<dyn Talk>,
        on: impl FnMut(Event) + Send + 'static,
    ) -> io::Result<Run> {
        let (mut child, tree) = Tree::start(&mut command(&place.program, args, place)?)?;
        let tree = Arc::new(tree);
        let pid = child.id();
        let talk = Arc::new(Mutex::new(talk));
        let (tx, rx) = channel::<String>();
        let lines: Lines = Arc::new(Mutex::new(Some(tx)));
        let (Some(mut to), Some(from), Some(err)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            tree.kill();
            return Err(io::Error::other("no pipes"));
        };
        let words = Arc::new(Mutex::new(VecDeque::new()));
        let kept = words.clone();
        let (said, all_said) = channel::<()>();
        let gone = Arc::new(Gone::default());
        let (piece, pieces) = sync_channel::<Piece>(AHEAD);
        let ended = piece.clone();
        let named = |n: &str| thread::Builder::new().name(format!("agent-{n}"));
        let (its, says) = (tree.clone(), gone.clone());
        // First: whatever fails after it, the process is waited for.
        let threads = named("end")
            .spawn(move || {
                its.wait(child); // sync-ok: this thread is there to wait
                says.say();
                let _ = ended.send(Piece::Gone);
            })
            .and_then(|_| {
                named("in").spawn(move || {
                    for l in rx {
                        if writeln!(to, "{l}").and_then(|()| to.flush()).is_err() {
                            return;
                        }
                    }
                })
            })
            .and_then(|_| {
                named("err").spawn(move || {
                    keep_last(err, &kept);
                    let _ = said.send(());
                })
            })
            .and_then(|_| named("read").spawn(move || read(from, &piece)))
            .and_then(|_| {
                let (talk, lines) = (talk.clone(), lines.clone());
                let (tree, gone) = (tree.clone(), gone.clone());
                let mut on = on;
                named("out").spawn(move || {
                    let end = hear(pieces, &talk, &lines, &mut on);
                    // Nothing more is said to it, and its input closes.
                    *held(&lines) = None;
                    if end != Ended::Quiet || !gone.within(LAST_STEPS) {
                        tree.kill();
                    }
                    while !gone.within(LAST_STEPS) {}
                    let error = match end {
                        Ended::Said(e) => e,
                        Ended::TooMuch => {
                            Some("The tool sent more than the chat can take.".to_string())
                        }
                        Ended::Quiet => {
                            // sync-ok: the reader's own thread, half a second at most
                            let _ = all_said.recv_timeout(LAST_WORDS);
                            let words = held(&words);
                            Some(words.iter().cloned().collect::<Vec<_>>().join("\n"))
                        }
                    };
                    on(Event::Closed {
                        error: error.filter(|e| !e.is_empty()),
                    });
                })
            });
        if let Err(e) = threads {
            tree.kill();
            return Err(e);
        }
        let run = Run {
            talk,
            lines,
            tree,
            gone,
            pid,
        };
        run.tell(|c| c.hello());
        Ok(run)
    }

    /// The person's message; `id` is a UUID. False when it was told to end.
    pub fn say(&mut self, id: &str, text: &str) -> bool {
        self.tell(|c| c.say(id, text))
    }

    /// The same, with pictures and files.
    pub fn say_with(&mut self, id: &str, text: &str, with: &Attachments) -> bool {
        self.tell(|c| c.say_with(id, text, with))
    }

    pub fn model(&mut self, model: &str) -> bool {
        self.tell(|c| c.model(model))
    }

    /// How it asks for permission from now on. False also when the tool has no such thing.
    pub fn mode(&mut self, mode: &Mode) -> bool {
        let mut talk = held(&self.talk);
        talk.mode(mode) && send(&mut **talk, &self.lines)
    }

    pub fn stop(&mut self) -> bool {
        self.tell(|c| c.stop())
    }

    /// False when the question is gone, or when this is no answer to it.
    pub fn reply(&mut self, id: &str, reply: &Reply) -> bool {
        let mut talk = held(&self.talk);
        talk.reply(id, reply) && send(&mut **talk, &self.lines)
    }

    /// No more messages: it ends by itself once it has nothing left to do. A background task of its own can hold it for
    /// long: the caller gives it a time, and then [`Run::kill`].
    pub fn finish(&mut self) {
        *held(&self.lines) = None;
    }

    /// Ends it now, without a wait.
    pub fn kill(&mut self) {
        self.tree.kill();
    }

    /// Ends it now and waits until it is gone, with the files it held and all that it started. Not for a window's thread.
    pub fn end(self) {
        self.tree.kill();
        while !self.gone.within(LAST_STEPS) {}
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn tell(&self, say: impl FnOnce(&mut dyn Talk)) -> bool {
        // Held only while a line is read or made, never over the process's pipes.
        let mut talk = held(&self.talk);
        say(&mut **talk);
        send(&mut **talk, &self.lines)
    }
}

/// Deletes what Codex keeps of EVERY session whose folder is or was `of`; how many that were. It waits at most `max`: not
/// for a window's thread. Only for a folder that belongs to one chat, as Flare Browser gives each one. A chat in a folder
/// of the person's must never use it: their own sessions there would go too.
pub fn forget_codex(place: &Place, of: &Path, max: Duration) -> Result<usize, String> {
    let args = crate::codex::ARGS.map(String::from);
    let (mut child, tree) = command(&place.program, &args, place)
        // Nobody reads its error words here: with a pipe it would stand still once that is full.
        .and_then(|mut c| Tree::start(c.stderr(Stdio::null())))
        .map_err(|e| e.to_string())?;
    let r = forget(&mut child, &of.to_string_lossy(), max);
    tree.kill();
    tree.wait(child); // sync-ok: the caller's own thread, and it was killed
    r
}

fn forget(child: &mut Child, folder: &str, max: Duration) -> Result<usize, String> {
    let (Some(mut to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("no pipes".into());
    };
    let (tx, rx) = channel::<String>();
    // It ends with the process.
    thread::spawn(move || {
        let lines = BufReader::new(from).lines();
        let _ = lines.map_while(Result::ok).try_for_each(|l| tx.send(l));
    });
    let mut talk = crate::codex::Forget::new(folder);
    let mut out = vec![talk.hello()];
    let t0 = Instant::now();
    loop {
        for l in out {
            writeln!(to, "{l}").map_err(|e| e.to_string())?;
        }
        to.flush().map_err(|e| e.to_string())?;
        let left = max.saturating_sub(t0.elapsed());
        let line = rx.recv_timeout(left).map_err(|e| e.to_string())?; // sync-ok: the caller's own thread, `max` at most
        out = match talk.line(&line) {
            Ok(out) => out,
            Err(end) => return end.map(|()| talk.deleted),
        };
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // With all that it started.
        self.tree.kill();
    }
}

fn command(program: &Path, args: &[String], place: &Place) -> io::Result<Command> {
    // A bare name would be looked for in the chat's folder too, where the tool writes.
    if !program.is_absolute() {
        return Err(io::Error::other("the program's path is not whole"));
    }
    let mut c = Command::new(program); // sync-ok: it only names the program, the start is the caller's
    c.args(args)
        .current_dir(&place.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c.env_clear();
    c.envs(place.env.iter().map(|(k, v)| (k, v)));
    // A tool from npm is a `.cmd` that calls a bare `node`, and cmd.exe looks in the current folder first: the chat's own,
    // where anyone's files may lie. With this it looks on the PATH alone. Set here, so no caller can leave it out.
    #[cfg(windows)]
    c.env("NoDefaultCurrentDirectoryInExePath", "1");
    Ok(c)
}

/// Why there is nothing more to read.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    /// It closed its output.
    Quiet,
    /// It said that it cannot go on, and why.
    Said(Option<String>),
    TooMuch,
}

/// What the reader's thread hands on.
enum Piece {
    Line(Vec<u8>),
    /// A line longer than [`LINE_MAX`].
    TooMuch,
    /// It closed its output.
    Quiet,
    /// The process and all that it started are gone (from the thread that waits for that).
    Gone,
}

/// Reads its lines until there are no more, or nobody wants them.
fn read(from: impl Read, to: &SyncSender<Piece>) {
    let mut from = BufReader::new(from);
    loop {
        let mut buf = Vec::new();
        let piece = match from.by_ref().take(LINE_MAX).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => Piece::Quiet,
            Ok(n) if n as u64 == LINE_MAX && !buf.ends_with(b"\n") => Piece::TooMuch,
            Ok(_) => Piece::Line(buf),
        };
        let last = !matches!(piece, Piece::Line(_));
        if to.send(piece).is_err() || last {
            return;
        }
    }
}

/// Takes the lines in. It does not count on the end of the pipe: a program that got out of the job, or one of another part
/// of the app that took the pipe's handle along by accident, can hold it open long after the tool is gone.
fn hear(
    from: Receiver<Piece>,
    talk: &Mutex<Box<dyn Talk>>,
    lines: &Lines,
    on: &mut impl FnMut(Event),
) -> Ended {
    let mut gone: Option<Instant> = None;
    loop {
        let piece = match gone {
            None => from.recv().ok(), // sync-ok: this thread is there to wait
            // What it said last may still be on its way.
            Some(at) => {
                let left = LAST_STEPS.saturating_sub(at.elapsed()).min(LAST_WORDS);
                from.recv_timeout(left).ok() // sync-ok: as above, and for a time
            }
        };
        let line = match piece {
            Some(Piece::Line(l)) => l,
            Some(Piece::Gone) => {
                gone = Some(Instant::now());
                continue;
            }
            Some(Piece::TooMuch) => return Ended::TooMuch,
            Some(Piece::Quiet) | None => return Ended::Quiet,
        };
        let line = String::from_utf8_lossy(&line);
        let events = {
            let mut talk = held(talk);
            let events = talk.line(line.trim());
            send(&mut **talk, lines);
            events
        };
        for e in events {
            if let Event::Closed { error } = e {
                return Ended::Said(error);
            }
            on(e);
        }
    }
}

fn keep_last(err: impl Read, kept: &Mutex<VecDeque<String>>) {
    let mut err = BufReader::new(err);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match err.by_ref().take(64 * 1024).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line: String = String::from_utf8_lossy(&buf)
            .trim()
            .chars()
            .take(ERROR_MAX)
            .collect();
        if line.is_empty() {
            continue;
        }
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() == ERRORS {
            kept.pop_front();
        }
        kept.push_back(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(out: &str, talk: Box<dyn Talk>) -> (Vec<Event>, Ended) {
        let mut got = Vec::new();
        let (to, from) = sync_channel(AHEAD);
        let out = out.to_string();
        thread::spawn(move || read(out.as_bytes(), &to));
        let end = hear(from, &Mutex::new(talk), &Lines::default(), &mut |e| {
            got.push(e)
        });
        (got, end)
    }

    /// Rule 2214: a program that lies in the chat's folder is never taken for one the tool calls by its bare name.
    #[cfg(windows)]
    #[test]
    fn a_tool_never_runs_a_program_that_lies_in_the_chats_folder() {
        let (tools, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let write = |dir: &Path, name: &str, text: &str| {
            std::fs::write(dir.join(name), format!("@{text}\r\n")).unwrap(); // sync-ok: test code only
        };
        write(tools.path(), "tool.cmd", "call flare-test-helper");
        write(tools.path(), "flare-test-helper.cmd", "echo the real one");
        write(folder.path(), "flare-test-helper.cmd", "echo planted");
        let root = std::env::var("SystemRoot").unwrap();
        let path = format!("{};{root}\\System32", tools.path().display());
        let place = Place {
            program: tools.path().join("tool.cmd"),
            folder: folder.path().to_path_buf(),
            env: vec![("SystemRoot".into(), root), ("PATH".into(), path)],
        };
        let mut c = command(&place.program, &[], &place).unwrap();
        let out = c.output().unwrap(); // sync-ok: test code only
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "the real one");
    }

    #[test]
    fn the_end_of_the_pipe_is_the_end_of_the_tool() {
        let claude = || Box::new(crate::claude::ClaudeTalk::default());
        assert_eq!(heard("", claude()), (Vec::new(), Ended::Quiet));
        let took = r#"{"type":"user","uuid":"m","isReplay":true,"message":{"content":"x"}}"#;
        // A last line with no line end counts too.
        assert_eq!(
            heard(&format!("noise\r\n{took}"), claude()),
            (vec![Event::Took("m".into())], Ended::Quiet)
        );
        // A tool that says it cannot go on: that is no event yet, as its process still runs.
        let mut codex = crate::codex::Codex::new(crate::codex::Start::default());
        codex.hello();
        let no = r#"{"id":1,"error":{"message":"no"}}"#;
        let more = r#"{"method":"new/thing","params":{}}"#;
        assert_eq!(
            heard(&format!("{no}\n{more}\n"), Box::new(codex)),
            (Vec::new(), Ended::Said(Some("no".into())))
        );
    }

    #[test]
    fn a_pipe_that_stays_open_does_not_hold_the_end() {
        let took = |id: &str| {
            let m = format!(
                r#"{{"type":"user","uuid":"{id}","isReplay":true,"message":{{"content":"x"}}}}"#
            );
            Piece::Line(m.into_bytes())
        };
        let (to, from) = sync_channel(AHEAD);
        for p in [took("a"), Piece::Gone, took("b")] {
            to.send(p).expect("room");
        }
        let mut got = Vec::new();
        let talk: Box<dyn Talk> = Box::new(crate::claude::ClaudeTalk::default());
        // `to` lives on, as the pipe does.
        let end = hear(from, &Mutex::new(talk), &Lines::default(), &mut |e| {
            got.push(e);
        });
        assert_eq!(end, Ended::Quiet);
        let all = ["a", "b"].map(|m| Event::Took(m.into()));
        assert_eq!(got, all, "with what it said last");
        assert!(to.send(Piece::Quiet).is_err(), "nobody listens any more");
    }

    #[test]
    fn the_environment_has_the_tab_and_nothing_of_another_session() {
        let e = |all: &[(&str, &str)]| -> Env {
            let all = all.iter().map(|(k, v)| (k.to_string(), v.to_string()));
            all.collect()
        };
        let all = e(&[
            ("PATH", "p"),
            ("CLAUDECODE", "1"),
            ("Codex_Thread_Id", "x"),
            ("FLARE_TAB_TOKEN", "old"),
            ("claude_config_dir", "old"),
        ]);
        let ctl = CtlEnv {
            tab_token: "new".into(),
            pipe: "pipe".into(),
            pid: 1,
            mcp_exe: Some("mcp".into()),
        };
        let own = e(&[("CLAUDE_CONFIG_DIR", "mine")]);
        let got = environment(&all, None, None, Some("tab"), Some(&ctl), &own);
        let of = |k: &str| -> Vec<&str> {
            let same = got.iter().filter(|(n, _)| n.eq_ignore_ascii_case(k));
            same.map(|(_, v)| v.as_str()).collect()
        };
        assert_eq!(of("PATH"), ["p"]);
        assert!(of("CLAUDECODE").is_empty() && of("CODEX_THREAD_ID").is_empty());
        assert_eq!(of("FLARE_TAB_TOKEN"), ["new"]);
        assert_eq!(of("FLARE_MCP_EXE"), ["mcp"]);
        assert_eq!(of("CLAUDE_CONFIG_DIR"), ["mine"]);
    }

    #[test]
    fn only_the_last_error_words_are_kept() {
        let kept = Mutex::default();
        let all: String = (0..20).map(|n| format!("line {n}\n\n")).collect();
        keep_last(all.as_bytes(), &kept);
        let kept = kept.into_inner().expect("lock");
        assert_eq!((kept.len(), kept[5].as_str()), (ERRORS, "line 19"));
    }
}
