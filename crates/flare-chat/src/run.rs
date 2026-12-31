//! The tool's process. Five small threads of its own read, write, keep its last error words and wait for its end: the
//! caller never waits for it.
//!
//! [`Event::Gone`] comes last, and only once the process and all that it started are gone: from then on another program
//! may write to the session ([`crate::writer`]). [`Event::Closed`] comes before it. It waits for that end too, but not for
//! ever.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use flare_shells::env::{CtlEnv, Env, PluginEnv, pty_env};

use crate::attach::Attachments;
use crate::event::{Command as Offer, Event, Mode, ModelOffer, Reply};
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
/// How long the end of a process that was told to end is waited for before the chat says so.
const END_MAX: Duration = Duration::from_secs(30);
/// How often somebody who asks a few things is asked if they still want the answer.
const ENOUGH: Duration = Duration::from_millis(100);
/// How long a tool may take to stop its turn. Then its process is ended.
const STOP_MAX: Duration = Duration::from_secs(10);
const DEAF: &str = "It did not stop in time, so it was ended. Your next message starts it again.";
const STAYS: &str = "It could not be ended yet. This session cannot go on before that. Restart the PC if it stays so.";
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
    /// Stops the turn that runs; the process stays. False when there is nothing to stop: no [`Event::TurnEnd`] is to
    /// come then.
    fn stop(&mut self) -> bool;
    /// False when the question waits no more, or when this is no answer to it.
    fn reply(&mut self, id: &str, reply: &Reply) -> bool;
    /// One line from the tool. After an [`Event::Closed`] nothing more is read from it.
    fn line(&mut self, line: &str) -> Vec<Event>;
    /// The lines to send now.
    fn lines(&mut self) -> Vec<String>;
}

/// Lines for the writer's thread; `None` once the process is told to end (its input closes with the last sender).
type Lines = Arc<Mutex<Option<Sender<String>>>>;

/// When a tool that was told to stop has to have done it. Changed only while the talk is locked: a turn that ends just then
/// is never taken for the next one.
type StopBy = Arc<Mutex<Option<Instant>>>;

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

    /// Says it on a thread of its own once the process and all that it started are gone. When there is no such thread, the
    /// process is ended.
    fn follow(
        child: Child,
        tree: &Arc<Tree>,
        then: impl FnOnce() + Send + 'static,
    ) -> io::Result<Arc<Gone>> {
        let gone = Arc::new(Gone::default());
        let (its, says) = (tree.clone(), gone.clone());
        let thread = thread::Builder::new().name("agent-end".into());
        let started = thread.spawn(move || {
            its.wait(child); // sync-ok: this thread is there to wait
            says.say();
            then();
        });
        match started {
            Ok(_) => Ok(gone),
            Err(e) => {
                tree.kill();
                Err(e)
            }
        }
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
    stop_by: StopBy,
    look: SyncSender<Piece>,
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
        let (piece, pieces) = sync_channel::<Piece>(AHEAD);
        let (ended, look) = (piece.clone(), piece.clone());
        let named = |n: &str| thread::Builder::new().name(format!("agent-{n}"));
        let stop_by = StopBy::default();
        // First: whatever fails after it, the process is waited for.
        let gone = Gone::follow(child, &tree, move || drop(ended.send(Piece::Gone)))?;
        let threads = named("in")
            .spawn(move || {
                for l in rx {
                    if writeln!(to, "{l}").and_then(|()| to.flush()).is_err() {
                        return;
                    }
                }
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
                let (tree, gone, stop_by) = (tree.clone(), gone.clone(), stop_by.clone());
                let mut on = on;
                named("out").spawn(move || {
                    let end = hear(pieces, &talk, &lines, &stop_by, &mut on);
                    // Nothing more is said to it, and its input closes.
                    *held(&lines) = None;
                    if end != Ended::Quiet || !gone.within(LAST_STEPS) {
                        tree.kill();
                    }
                    say_end(&gone, END_MAX, &mut on, || match end {
                        Ended::Said(e) => e,
                        Ended::Deaf => Some(DEAF.to_string()),
                        Ended::TooMuch => {
                            Some("The tool sent more than the chat can take.".to_string())
                        }
                        Ended::Quiet => {
                            // sync-ok: the reader's own thread, half a second at most
                            let _ = all_said.recv_timeout(LAST_WORDS);
                            let words = held(&words);
                            Some(words.iter().cloned().collect::<Vec<_>>().join("\n"))
                        }
                    });
                })
            });
        if let Err(e) = threads {
            tree.kill();
            // No `Event::Gone` comes for it: the caller takes this error as the word that the session is free.
            gone.within(END_MAX);
            return Err(e);
        }
        let run = Run {
            talk,
            lines,
            tree,
            gone,
            stop_by,
            look,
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

    /// Stops the turn that runs; the process stays. One that has not stopped after ten seconds is ended, and
    /// [`Event::Closed`] says so. False when there is nothing to stop.
    pub fn stop(&mut self) -> bool {
        self.stop_within(STOP_MAX)
    }

    /// The same with another limit.
    pub fn stop_within(&mut self, max: Duration) -> bool {
        let mut talk = held(&self.talk);
        let stops = talk.stop();
        send(&mut **talk, &self.lines);
        if stops {
            // A second stop does not give it more time.
            held(&self.stop_by).get_or_insert(Instant::now() + max);
            // The thread that listens has to know. When there is no room, it is awake.
            let _ = self.look.try_send(Piece::Look);
        }
        stops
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

    /// Ends it now and waits until it is gone, with the files it held and all that it started, but half a minute at most.
    /// False: it is still there, and only [`Event::Gone`] says when it is not. Not for a window's thread.
    #[must_use]
    pub fn end(self) -> bool {
        self.tree.kill();
        self.gone.within(END_MAX)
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
    let mut talk = crate::codex::Forget::new(&of.to_string_lossy());
    let first = talk.hello();
    let args = crate::codex::ARGS.map(String::from);
    small_talk(place, &args, first, max, &|| false, |l| {
        talk.line(l).map_err(|end| end.map(|()| talk.deleted))
    })
}

/// What Claude Code offers before a word is said to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offered {
    pub commands: Vec<Offer>,
    pub models: Vec<ModelOffer>,
}

/// The commands, skills and models that Claude Code has in the folder of `place`. As [`forget_codex`]
/// waits. It keeps no session, but `-p` runs the folder's own hooks and MCP servers and asks nobody: only for a folder
/// that the person trusts, and with an [`environment`] that has no tab in it, or its start hooks speak for that tab.
/// `enough` is asked again and again: once it says yes, the process is ended.
pub fn claude_commands(
    place: &Place,
    max: Duration,
    enough: &dyn Fn() -> bool,
) -> Result<Offered, String> {
    let mut talk = crate::claude::ClaudeTalk::default();
    let mut models = Vec::new();
    talk.hello();
    let first = talk.lines().concat();
    let args = crate::claude::ASK_ARGS.map(String::from);
    small_talk(place, &args, first, max, enough, |l| {
        for e in talk.line(l) {
            match e {
                Event::Models(all) => models = all,
                Event::Commands(commands) => {
                    let models = std::mem::take(&mut models);
                    return Err(Ok(Offered { commands, models }));
                }
                Event::Other { kind, .. } if kind == "control_response/error" => {
                    return Err(Err("it did not say its commands".into()));
                }
                _ => {}
            }
        }
        Ok(talk.lines())
    })
}

/// The skills that Codex has in the folder of `place`, the same way.
pub fn codex_skills(
    place: &Place,
    max: Duration,
    enough: &dyn Fn() -> bool,
) -> Result<Vec<Offer>, String> {
    let talk = crate::codex::Skills::new(&place.folder.to_string_lossy());
    let args = crate::codex::ARGS.map(String::from);
    small_talk(place, &args, talk.hello(), max, enough, |l| talk.line(l))
}

/// A process of its own for a few questions: `line` gives what to send next, or how it ended. BLOCKING: `max` at most, and
/// then for the end of that process.
fn small_talk<T>(
    place: &Place,
    args: &[String],
    first: String,
    max: Duration,
    enough: &dyn Fn() -> bool,
    line: impl FnMut(&str) -> Result<Vec<String>, Result<T, String>>,
) -> Result<T, String> {
    let (mut child, tree) = command(&place.program, args, place)
        // Nobody reads its error words here: with a pipe it would stand still once that is full.
        .and_then(|mut c| Tree::start(c.stderr(Stdio::null())))
        .map_err(|e| e.to_string())?;
    let tree = Arc::new(tree);
    let r = ask(&mut child, first, max, enough, line);
    tree.kill();
    let gone = Gone::follow(child, &tree, || {}).map_err(|e| e.to_string())?;
    gone.within(END_MAX);
    r
}

fn ask<T>(
    child: &mut Child,
    first: String,
    max: Duration,
    enough: &dyn Fn() -> bool,
    mut line: impl FnMut(&str) -> Result<Vec<String>, Result<T, String>>,
) -> Result<T, String> {
    let (Some(mut to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("no pipes".into());
    };
    let (tx, rx) = channel::<String>();
    // It ends with the process.
    thread::spawn(move || {
        let lines = BufReader::new(from).lines();
        let _ = lines.map_while(Result::ok).try_for_each(|l| tx.send(l));
    });
    let mut out = vec![first];
    let t0 = Instant::now();
    loop {
        for l in out {
            writeln!(to, "{l}").map_err(|e| e.to_string())?;
        }
        to.flush().map_err(|e| e.to_string())?;
        let l = loop {
            if enough() {
                return Err("nobody waits for it".into());
            }
            let left = max.saturating_sub(t0.elapsed());
            // sync-ok: the caller's own thread, `max` at most
            match rx.recv_timeout(left.min(ENOUGH)) {
                Ok(l) => break l,
                Err(RecvTimeoutError::Disconnected) => return Err("it ended with no answer".into()),
                Err(RecvTimeoutError::Timeout) if left <= ENOUGH => {
                    return Err("it did not answer in time".into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        out = match line(&l) {
            Ok(out) => out,
            Err(end) => return end,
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
    /// It was told to stop, and did not in time.
    Deaf,
}

/// Says that the talk is over, once the process is gone or after `max`, and then that it is gone. BLOCKING: for the run's
/// own thread.
fn say_end(
    gone: &Gone,
    max: Duration,
    on: &mut impl FnMut(Event),
    error: impl FnOnce() -> Option<String>,
) {
    let is_gone = gone.within(max);
    let error = error().filter(|e| !e.is_empty());
    let stays = (!is_gone).then(|| STAYS.to_string());
    let all: Vec<String> = error.into_iter().chain(stays).collect();
    on(Event::Closed {
        error: (!all.is_empty()).then(|| all.join("\n")),
    });
    // Nobody waits for this: the person knows, and the session stays taken until then.
    while !gone.within(LAST_STEPS) {}
    on(Event::Gone);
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
    /// The tool was told to stop: there is a time to look at.
    Look,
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
    stop_by: &StopBy,
    on: &mut impl FnMut(Event),
) -> Ended {
    let mut gone: Option<Instant> = None;
    loop {
        let by = *held(stop_by);
        let piece = match (gone, by) {
            (None, None) => from.recv().ok(), // sync-ok: this thread is there to wait
            (None, Some(by)) => {
                // Looked at each time: one that does not stop may well go on talking.
                let left = by.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ended::Deaf;
                }
                // sync-ok: as above, and for a time
                match from.recv_timeout(left) {
                    Ok(p) => Some(p),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => None,
                }
            }
            // What it said last may still be on its way.
            (Some(at), _) => {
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
            Some(Piece::Look) => continue,
            Some(Piece::TooMuch) => return Ended::TooMuch,
            Some(Piece::Quiet) | None => return Ended::Quiet,
        };
        let line = String::from_utf8_lossy(&line);
        let events = {
            let mut talk = held(talk);
            let events = talk.line(line.trim());
            send(&mut **talk, lines);
            if events.iter().any(|e| matches!(e, Event::TurnEnd(_))) {
                *held(stop_by) = None;
            }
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

    /// Not a test on its own: macOS guards of this binary run as this test.
    #[cfg(target_os = "macos")]
    #[test]
    fn guard_entry() {
        flare_proc::guard::run_if_guard();
    }

    const CHATTY: &str = "FLARE_CHAT_CHATTY";

    /// Not a test on its own: a tool that writes more error words than a pipe takes, and then answers.
    #[test]
    fn chatty() {
        if std::env::var(CHATTY).is_err() {
            return;
        }
        let line = "x".repeat(1000);
        for _ in 0..1000 {
            let _ = writeln!(io::stderr(), "{line}");
        }
        let mut out = io::stdout();
        for l in io::stdin().lines().map_while(Result::ok) {
            writeln!(out, "\n{l}")
                .and_then(|()| out.flush())
                .expect("a line");
        }
        std::process::exit(0);
    }

    #[test]
    fn a_short_talk_is_not_held_up_by_error_words_that_nobody_reads() {
        #[cfg(target_os = "macos")]
        flare_proc::guard::use_test_entry("run::tests::guard_entry").expect("a guard");
        let dir = tempfile::tempdir().expect("a folder");
        let mut env: Vec<(String, String)> = std::env::vars().collect();
        env.push((CHATTY.into(), "1".into()));
        let place = Place {
            program: std::env::current_exe().expect("this program"),
            folder: dir.path().to_path_buf(),
            env,
        };
        let args = ["run::tests::chatty", "--exact", "--nocapture"].map(String::from);
        let max = Duration::from_secs(30);
        let hear = |l: &str| match l {
            "one" => Ok(vec!["two".to_string()]),
            "two" => Err(Ok(2)),
            _ => Ok(Vec::new()),
        };
        let ask = |max, enough: &dyn Fn() -> bool| {
            let none = |_: &str| Ok::<_, Result<(), String>>(Vec::new());
            small_talk(&place, &args, "one".into(), max, enough, none)
        };
        let two = small_talk(&place, &args, "one".into(), max, &|| false, hear);
        assert_eq!(two, Ok(2));
        // Never answered: it ends all the same.
        let got = ask(Duration::from_millis(300), &|| false);
        assert_eq!(got, Err("it did not answer in time".into()));
        // Nobody wants the answer any more (its tab closed): it is not waited for.
        let from = Instant::now();
        let got = ask(max, &|| from.elapsed() > ENOUGH);
        assert_eq!(got, Err("nobody waits for it".into()));
        assert!(from.elapsed() < max / 2);
    }

    #[test]
    fn a_process_that_cannot_be_ended_is_said_and_keeps_the_session() {
        let gone = Arc::new(Gone::default());
        let (tx, rx) = channel();
        let (its, mut on) = (gone.clone(), move |e| drop(tx.send(e)));
        let words = || Some("Session ID x is already in use".to_string());
        let t = thread::spawn(move || say_end(&its, Duration::from_millis(20), &mut on, words));
        let next = || rx.recv_timeout(Duration::from_secs(20)).expect("an event");
        let Event::Closed { error: Some(e) } = next() else {
            panic!("the chat waits for ever");
        };
        assert!(e.contains("could not be ended"), "{e}");
        // Its own words are still read.
        assert_eq!(crate::lost(&e), Some(crate::Lost::Taken));
        let early = rx.recv_timeout(Duration::from_millis(100));
        assert!(early.is_err(), "it may still write: {early:?}");
        gone.say();
        assert_eq!(next(), Event::Gone);
        t.join().expect("it ends");
    }

    #[test]
    fn a_tool_that_goes_on_talking_after_a_stop_is_ended_and_one_that_stopped_is_not() {
        let (to, from) = sync_channel(AHEAD);
        let stop_by: StopBy = Arc::new(Mutex::new(Some(Instant::now() + LAST_WORDS)));
        let word = br#"{"type":"assistant","message":{"id":"a","content":[]}}"#;
        let talks = thread::spawn(move || while to.send(Piece::Line(word.to_vec())).is_ok() {});
        let talk: Box<dyn Talk> = Box::new(crate::claude::ClaudeTalk::default());
        let talk = Mutex::new(talk);
        let end = hear(from, &talk, &Lines::default(), &stop_by, &mut |_| {});
        assert_eq!(end, Ended::Deaf);
        talks.join().expect("it ends");

        // The turn's end comes in time: the next silence is no reason to end it.
        let (to, from) = sync_channel(AHEAD);
        *held(&stop_by) = Some(Instant::now() + LAST_WORDS);
        let over = br#"{"type":"result","subtype":"success","result":""}"#;
        to.send(Piece::Line(over.to_vec())).expect("room");
        let quiet = thread::spawn(move || {
            thread::sleep(LAST_WORDS * 2);
            to.send(Piece::Quiet).is_ok()
        });
        let end = hear(from, &talk, &Lines::default(), &stop_by, &mut |_| {});
        assert_eq!(end, Ended::Quiet);
        assert!(quiet.join().expect("it ends"));
    }

    fn heard(out: &str, talk: Box<dyn Talk>) -> (Vec<Event>, Ended) {
        let mut got = Vec::new();
        let (to, from) = sync_channel(AHEAD);
        let out = out.to_string();
        thread::spawn(move || read(out.as_bytes(), &to));
        let (talk, never) = (Mutex::new(talk), StopBy::default());
        let end = hear(from, &talk, &Lines::default(), &never, &mut |e| got.push(e));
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
        let (talk, never) = (Mutex::new(talk), StopBy::default());
        let end = hear(from, &talk, &Lines::default(), &never, &mut |e| got.push(e));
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
