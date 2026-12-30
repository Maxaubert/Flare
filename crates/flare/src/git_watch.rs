//! Git marks in the sidebar (rule 1532): the worker that reads them. One thread, started only while the Settings switch
//! is on, the rows' second line shows the branch (rule 1819) or the agents are told about their pull requests. It finds each folder's repo by walking up to its `.git` (no process), stats a few named files of the repo
//! every few seconds (no process either) and runs `git --no-optional-locks status --porcelain=v2 --branch -uno` only when
//! one changed, when asked (an agent's turn ended) or when a folder is new. Repos are read once however many sessions
//! sit in them. With a pull request tick on, one `gh api graphql` call every [`GH_POLL`] asks GitHub about every branch
//! of a github.com remote at once, and once more soon after a push is seen. A branch not asked about yet does not wait
//! for the poll: GitHub is asked in the same pass, at least [`NEW_BRANCH_GAP`] after the last call. The same call
//! carries the news of each branch's pull request (`pr_news`) while that is wanted. When `gh` is missing or signed out
//! the UI is told why ([`News::Gh`]). Flare never holds the token: `gh` does.
//! Every program runs with no window, below normal priority, with no input, and is killed when it hangs, with
//! everything it started (rules 1911 and 1912). On macOS `git` and `gh` are looked for in the login shell's PATH and
//! Homebrew, Apple's git shim is never run without the Command Line Tools, and network volumes are skipped
//! (`macos`, rules 1913 to 1915).

#[cfg(target_os = "macos")]
mod macos;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use crate::git_marks::{
    Backoff, GhError, LocalGit, PrInfo, PrKey, PrLink, github_repo, graphql_query, parse_graphql,
    parse_status_v2, remote_url,
};
use crate::pr_news;
use flare_settings::sidebar::GhTrouble;

/// How often the repo files are statted.
pub const STAT_EVERY: Duration = Duration::from_secs(3);
/// The longest a `git status` may take before it is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest the GitHub call may take before it is killed.
const GH_TIMEOUT: Duration = Duration::from_secs(30);
/// After a push is seen, GitHub is asked this soon (its PR may have just been opened or merged).
const AFTER_PUSH: Duration = Duration::from_secs(20);
/// A branch not asked about yet waits at least this long after the last call, so a run of new branches shares one.
const NEW_BRANCH_GAP: Duration = Duration::from_secs(20);

/// What a program said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOut {
    Ok(String),
    /// It ran and failed: its error text.
    Failed(String),
    /// It is not installed.
    Missing,
    TimedOut,
}

/// What a program printed, byte for byte (paths and file text need not be UTF-8), up to a limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BytesOut {
    /// `cut`: it had more to say than was asked for, so how it ended is not known.
    Done {
        out: Vec<u8>,
        cut: bool,
    },
    /// It exited with code 1 and printed nothing at all, no error either: how git says that there is none.
    Nothing,
    /// It ran and failed in any other way: its error text, which may be empty.
    Failed(String),
    /// It is not installed.
    Missing,
    TimedOut,
}

/// Runs a program. The real one spawns; the tests' one answers from a table.
pub trait Runner: Send + Sync {
    fn run(&self, prog: &str, args: &[String], cwd: Option<&Path>, timeout: Duration) -> RunOut;

    /// Runs `git` for the Changes view (`git_review`): at most `max` bytes of what it prints. The real runner also
    /// shuts it off from the network and from a repo named in Flare's own environment. A runner with text only knows no
    /// exit code, so it never answers [`BytesOut::Nothing`].
    fn run_bytes(
        &self,
        prog: &str,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        max: usize,
    ) -> BytesOut {
        match self.run(prog, args, cwd, timeout) {
            RunOut::Ok(s) => {
                let mut out = s.into_bytes();
                let cut = out.len() > max;
                out.truncate(max);
                BytesOut::Done { out, cut }
            }
            RunOut::Failed(why) => BytesOut::Failed(why),
            RunOut::Missing => BytesOut::Missing,
            RunOut::TimedOut => BytesOut::TimedOut,
        }
    }
}

/// A runner that runs nothing: every program is missing. The app's own tests and `--e2e` use it.
pub struct NoRunner;

impl Runner for NoRunner {
    fn run(&self, _: &str, _: &[String], _: Option<&Path>, _: Duration) -> RunOut {
        RunOut::Missing
    }
}

/// The real runner: no window, below normal priority, stdin closed, `gh` never prompts, killed at the timeout.
pub struct ProcRunner;

impl Runner for ProcRunner {
    fn run(&self, prog: &str, args: &[String], cwd: Option<&Path>, timeout: Duration) -> RunOut {
        match Self::found(prog) {
            Some((prog, path)) => Self::run_at(&prog, args, cwd, timeout, path),
            None => RunOut::Missing,
        }
    }

    fn run_bytes(
        &self,
        prog: &str,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        max: usize,
    ) -> BytesOut {
        let Some((prog, path)) = Self::found(prog) else {
            return BytesOut::Missing;
        };
        match Self::run_raw(&prog, args, cwd, timeout, path, Some(max)) {
            Ok(r) if r.ok || r.cut => BytesOut::Done {
                out: r.out,
                cut: r.cut,
            },
            Ok(r) => failed_bytes(&r),
            Err(RunOut::Missing) => BytesOut::Missing,
            Err(RunOut::TimedOut) => BytesOut::TimedOut,
            Err(RunOut::Ok(why) | RunOut::Failed(why)) => BytesOut::Failed(why),
        }
    }
}

/// How a program that ran ended, and what it printed.
struct Raw {
    ok: bool,
    /// `None` when a signal ended it.
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
    /// `out` stopped at the limit.
    cut: bool,
}

/// The most of a program's error text a limited run keeps.
const ERR_MAX: usize = 64 * 1024;

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// What a read for the Changes view adds to git's environment: nothing is fetched (a partial clone would fetch a
/// missing file by itself, with a program its own config may name), nothing asks for a password, and the repo is the
/// one the folder is in.
fn review_env(cmd: &mut std::process::Command) {
    cmd.env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ASKPASS", "");
    for k in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_EXTERNAL_DIFF",
        "GIT_CONFIG_PARAMETERS",
    ] {
        cmd.env_remove(k);
    }
}

/// The variables that tell git to use another repository, index or object store than the folder it runs in. A Flare
/// started from a shell that set one must never read or change that other repository.
const GIT_PLACE_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// How long the output of a program that ended is waited for before what it left behind is ended (macOS).
#[cfg(target_os = "macos")]
const READ_GRACE: Duration = Duration::from_secs(2);

/// What a pipe gave, and whether it stopped at its limit.
type Drained = (Vec<u8>, bool);

impl ProcRunner {
    /// `prog` with its arguments, closed input and the variables every run gets. Nothing is started here.
    fn command(
        prog: &Path,
        args: &[String],
        cwd: Option<&Path>,
        path: Option<std::ffi::OsString>,
    ) -> std::process::Command {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(prog); // sync-ok: the git marks and worktree workers, never the UI thread
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            // A partial clone never fetches what a read is missing.
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("NO_COLOR", "1");
        for name in GIT_PLACE_VARS {
            cmd.env_remove(name);
        }
        if let Some(d) = cwd {
            cmd.current_dir(d);
        }
        if let Some(p) = path {
            cmd.env("PATH", p);
        }
        cmd
    }

    /// The program to start for `prog` and the PATH it gets. macOS: found in the login shell's PATH or Homebrew, never
    /// Apple's git shim without the tools (rules 1913, 1914), and run with that PATH.
    #[cfg(target_os = "macos")]
    fn found(prog: &str) -> Option<(PathBuf, Option<std::ffi::OsString>)> {
        let found = macos::program(prog)?;
        Some((found, std::env::join_paths(macos::path()).ok()))
    }

    #[cfg(not(target_os = "macos"))]
    fn found(prog: &str) -> Option<(PathBuf, Option<std::ffi::OsString>)> {
        Some((PathBuf::from(prog), None))
    }

    /// Runs `prog` as it is named, with `path` as its PATH when given.
    fn run_at(
        prog: &Path,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        path: Option<std::ffi::OsString>,
    ) -> RunOut {
        match Self::run_raw(prog, args, cwd, timeout, path, None) {
            Ok(r) if r.ok => RunOut::Ok(lossy(&r.out)),
            Ok(r) => RunOut::Failed(failed_text(lossy(&r.out), lossy(&r.err))),
            Err(e) => e,
        }
    }

    /// Runs `prog` to its end. `review`: a read for the Changes view, with [`review_env`] and at most this many bytes
    /// of what it prints; the pipe is dropped there, which ends git. The error is `Missing`, `Failed` (it did not
    /// start) or `TimedOut`.
    fn run_raw(
        prog: &Path,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        path: Option<std::ffi::OsString>,
        review: Option<usize>,
    ) -> Result<Raw, RunOut> {
        use std::io::Read;
        let mut cmd = Self::command(prog, args, cwd, path);
        if review.is_some() {
            review_env(&mut cmd);
        }
        #[cfg(target_os = "macos")]
        flare_proc::own_group(&mut cmd, true);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(RunOut::Missing),
            Err(e) => return Err(RunOut::Failed(e.to_string())),
        };
        // Git for Windows' `git.exe` is a launcher that starts the real one: a kill-on-close job ends the whole tree
        // when it is dropped, once the program ended or timed out and before the pipes are read, so a hung program never
        // outlives its timeout and nothing a program left behind keeps the reads waiting.
        #[cfg(windows)]
        let mut tree = flare_proc::job::guard_child(&child)
            .map_err(|e| log::warn!("a program runs without its kill-on-close job: {e}"))
            .ok();
        // Both pipes drain on threads of their own, so a chatty program never blocks on a full pipe. Past `max` the
        // pipe is dropped, or read on and thrown away (`rest`). Each reader hands what it read over a channel, so a
        // read that never ends can be given up on (macOS below).
        let drain = |r: Option<Box<dyn Read + Send>>, max: Option<usize>, rest: bool| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut s = Vec::new();
                let mut cut = false;
                if let Some(mut r) = r {
                    let _ = match max {
                        Some(max) => r.by_ref().take(max as u64 + 1).read_to_end(&mut s),
                        None => r.read_to_end(&mut s),
                    };
                    if let Some(max) = max {
                        cut = s.len() > max;
                        s.truncate(max);
                    }
                    if rest {
                        let _ = std::io::copy(&mut r, &mut std::io::sink());
                    }
                }
                let _ = tx.send((s, cut));
            });
            rx
        };
        let out = drain(
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
            review,
            false,
        );
        let err = drain(
            child
                .stderr
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
            review.map(|_| ERR_MAX),
            true,
        );
        let start = Instant::now();
        // The first looks come soon and often (a `git status` of a small repo ends in a few ms): every few ms for
        // the first quarter second, then every 40 ms.
        let mut nap = Duration::from_millis(1);
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() >= timeout => {
                    // The launcher's child (the real git) holds the pipes too: end the whole tree first, or the
                    // reads below would wait for it and the worker would hang for good.
                    #[cfg(windows)]
                    drop(tree.take());
                    #[cfg(target_os = "macos")]
                    flare_proc::signal_group(child.id(), flare_proc::Signal::Kill);
                    let _ = child.kill();
                    let _ = child.wait(); // sync-ok: the git marks worker, after a kill
                    break None;
                }
                Ok(None) => {
                    std::thread::sleep(nap); // sync-ok: the git marks worker
                    let cap = if start.elapsed() < Duration::from_millis(250) {
                        4
                    } else {
                        40
                    };
                    nap = (nap * 2).min(Duration::from_millis(cap));
                }
                Err(_) => break None,
            }
        };
        // Windows: a program that ended on its own can leave something holding the pipes too. What it printed is in the
        // pipes already, so the leftover is ended now.
        #[cfg(windows)]
        drop(tree.take());
        // macOS (audit 2026-12-23): a program that ended on its own can leave something in its group holding the
        // pipes (a login shell's `agent &` from the profile), and the reads would wait for it for good. After
        // READ_GRACE the group is killed; a leftover that left the group too is given up on (timed out).
        #[cfg(target_os = "macos")]
        let read = |rx: &std::sync::mpsc::Receiver<Drained>| {
            use std::sync::mpsc::RecvTimeoutError;
            match rx.recv_timeout(READ_GRACE) {
                // sync-ok: the git marks worker, bounded by READ_GRACE
                Ok(s) => Some(s),
                Err(RecvTimeoutError::Disconnected) => Some(Drained::default()),
                Err(RecvTimeoutError::Timeout) => {
                    flare_proc::signal_group(child.id(), flare_proc::Signal::Kill);
                    rx.recv_timeout(READ_GRACE).ok() // sync-ok: the git marks worker, bounded by READ_GRACE
                }
            }
        };
        #[cfg(not(target_os = "macos"))]
        let read = |rx: &std::sync::mpsc::Receiver<Drained>| Some(rx.recv().unwrap_or_default()); // sync-ok: the git marks worker
        let (Some((out, cut)), Some((err, _))) = (read(&out), read(&err)) else {
            return Err(RunOut::TimedOut);
        };
        match status {
            None => Err(RunOut::TimedOut),
            Some(s) => Ok(Raw {
                ok: s.success(),
                code: s.code(),
                out,
                err,
                cut,
            }),
        }
    }
}

/// What a failed program said: `gh api graphql` exits 1 with the whole answer on stdout when one repo of many is not
/// found (checked with a real call, 2026-12-12), and the answer still holds the others; anything else is its error.
fn failed_text(out: String, err: String) -> String {
    if out.trim_start().starts_with('{') || err.trim().is_empty() {
        out
    } else {
        err
    }
}

/// A failed run for the Changes view. Only a clean exit 1 with no output is [`BytesOut::Nothing`]: a crash or a kill
/// prints nothing either.
fn failed_bytes(r: &Raw) -> BytesOut {
    if r.code == Some(1) && r.out.is_empty() && r.err.is_empty() {
        BytesOut::Nothing
    } else {
        BytesOut::Failed(failed_text(lossy(&r.out), lossy(&r.err)))
    }
}

/// Where a repo keeps its files: the work tree's top, its git dir (a worktree's own), and the common dir (refs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoDirs {
    pub top: PathBuf,
    pub git_dir: PathBuf,
    pub common: PathBuf,
}

/// The repo a folder sits in, found by walking up to a `.git` folder or a worktree's `.git` file. No process.
/// A `.git` file and a `commondir` are data in a folder that may be anyone's: a git folder they name on the network
/// ([`local_folder`], `on_local_volume`, rule 1915) is never read, and there is no repo then.
pub fn find_repo(folder: &Path, on_local_volume: fn(&Path) -> bool) -> Option<RepoDirs> {
    let here = |p: &Path| local_folder(&p.to_string_lossy()) && on_local_volume(p);
    for dir in folder.ancestors() {
        let dot = dir.join(".git");
        let git_dir = if dot.is_dir() {
            dot
        } else if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?; // sync-ok: the git marks worker
            let rel = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            let p = PathBuf::from(rel);
            if p.is_absolute() { p } else { dir.join(p) }
        } else {
            continue;
        };
        if !here(&git_dir) || !git_dir.join("HEAD").is_file() {
            return None;
        }
        // sync-ok: the git marks worker
        let common = match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(c) => {
                let p = PathBuf::from(c.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
            // Git may still read it (bytes that are no text) and follow it to where this cannot look.
            Err(_) => return None,
        };
        if !here(&common) {
            return None;
        }
        return Some(RepoDirs {
            top: dir.to_path_buf(),
            git_dir,
            common,
        });
    }
    None
}

/// A folder the marks may be read for: not a network share (UNC) or a `\\?\` path, and not empty. A macOS network
/// volume is a plain path: the worker skips it (rule 1915), since asking may block.
pub fn local_folder(f: &str) -> bool {
    // Windows takes either slash, so a mixed pair names a server too.
    let slashes = f.chars().take_while(|c| matches!(c, '/' | '\\')).count();
    !f.is_empty() && slashes < 2
}

/// The files whose change means the branch's counts may have moved: HEAD, the index, the branch's ref, the upstream's
/// ref, `packed-refs` and `FETCH_HEAD`. A folder's own time does not move when a file deep in it changes, so these are
/// named one by one.
fn stat_paths(r: &RepoDirs, local: Option<&LocalGit>) -> Vec<PathBuf> {
    let mut v = vec![
        r.git_dir.join("HEAD"),
        r.git_dir.join("index"),
        r.git_dir.join("FETCH_HEAD"),
        r.common.join("FETCH_HEAD"),
        r.common.join("packed-refs"),
    ];
    // sync-ok: the git marks worker
    if let Ok(head) = std::fs::read_to_string(r.git_dir.join("HEAD"))
        && let Some(rf) = head.trim().strip_prefix("ref: ")
        // `HEAD` is data too: a name git would refuse could be a whole path, on the network too, and is never looked at.
        && rf.starts_with("refs/")
        && !rf.contains("..")
    {
        v.push(r.common.join(rf));
    }
    if let Some(up) = local.and_then(|l| l.upstream.as_deref()) {
        v.push(r.common.join("refs").join("remotes").join(up));
    }
    v
}

type Sig = Vec<Option<(SystemTime, u64)>>;

fn signature(paths: &[PathBuf]) -> Sig {
    paths
        .iter()
        .map(|p| {
            // sync-ok: the git marks worker
            std::fs::metadata(p)
                .ok()
                .and_then(|m| Some((m.modified().ok()?, m.len())))
        })
        .collect()
}

/// What one folder shows: its branch's counts and its pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderGit {
    pub local: Option<LocalGit>,
    pub pr: Option<PrInfo>,
    /// Where that pull request is; there only with `pr`.
    pub link: Option<PrLink>,
    /// What GitHub last said of the branch for the messages about its pull request, while [`Want::news`] is on. `None`:
    /// not known.
    pub news: Option<(PrKey, pr_news::Answer)>,
}

/// Every folder the worker knows, by the folder as the UI named it.
pub type Snapshot = HashMap<String, FolderGit>;

/// What the UI wants read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Want {
    pub folders: BTreeSet<String>,
    /// Ask GitHub (a pull request tick is on).
    pub github: bool,
    /// The same call also asks for what the messages about a pull request need. Only with `github`.
    pub news: bool,
}

/// What the worker tells the UI thread.
pub enum News {
    Folders(Snapshot),
    /// Why there are no pull requests, or that nothing is wrong any more. Said only when it changes.
    Gh(Option<GhTrouble>),
}

enum Cmd {
    Want(Want),
    /// An agent's turn ended: read every repo again now.
    Nudge,
    /// The user may have installed `gh` or signed in: try it again soon.
    LookAgain,
}

/// The worker's handle. Dropping it ends the thread at its next wake.
pub struct GitWatch {
    tx: Sender<Cmd>,
}

impl GitWatch {
    /// Starts the worker. `post` hands its news to the UI thread.
    pub fn start(runner: Arc<dyn Runner>, post: Arc<dyn Fn(News) + Send + Sync>) -> Option<Self> {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("flare-git-marks".into())
            .spawn(move || Worker::new(runner, post).run(&rx))
            .map_err(|e| log::warn!("could not start the git marks worker: {e}"))
            .ok()?;
        Some(Self { tx })
    }

    pub fn want(&self, w: Want) {
        let _ = self.tx.send(Cmd::Want(w));
    }

    pub fn nudge(&self) {
        let _ = self.tx.send(Cmd::Nudge);
    }

    pub fn look_again(&self) {
        let _ = self.tx.send(Cmd::LookAgain);
    }

    /// A handle with no worker, and how many times it was asked to look again since the last count.
    #[cfg(test)]
    pub fn unmanned() -> (Self, impl Fn() -> usize) {
        let (tx, rx) = channel();
        let looks = move || {
            rx.try_iter()
                .filter(|c| matches!(c, Cmd::LookAgain))
                .count()
        };
        (Self { tx }, looks)
    }
}

struct RepoState {
    dirs: RepoDirs,
    sig: Option<Sig>,
    local: Option<LocalGit>,
    /// The commit checked out, as git names it.
    head: Option<String>,
    /// The GitHub repo of the branch's remote, read from the config.
    pr_key: Option<PrKey>,
}

struct Worker {
    runner: Arc<dyn Runner>,
    post: Arc<dyn Fn(News) + Send + Sync>,
    want: Want,
    /// Folder to its repo's top (`None`: not in a repo).
    folder_repo: HashMap<String, Option<PathBuf>>,
    repos: HashMap<PathBuf, RepoState>,
    prs: HashMap<PrKey, Option<PrInfo>>,
    news: HashMap<PrKey, pr_news::Answer>,
    gh_next: Option<Instant>,
    /// When `gh` was last run.
    last_ask: Option<Instant>,
    backoff: Backoff,
    /// Why `gh` is of no use, as last told.
    trouble: Option<GhTrouble>,
    sent: Option<Snapshot>,
    dirty: bool,
    /// BLOCKING: whether a folder is on a local volume (macOS `statfs`; always yes elsewhere, where UNC paths are
    /// turned away by [`local_folder`]).
    on_local_volume: fn(&Path) -> bool,
}

#[cfg(target_os = "macos")]
pub(crate) const ON_LOCAL_VOLUME: fn(&Path) -> bool = macos::on_local_volume;
#[cfg(not(target_os = "macos"))]
pub(crate) const ON_LOCAL_VOLUME: fn(&Path) -> bool = |_| true;

/// BLOCKING: whether a folder is on a disk of this computer. Windows names a network folder in its path, which the
/// caller turns away; on a Mac a mounted server looks like any folder.
pub fn on_local_disk(folder: &Path) -> bool {
    ON_LOCAL_VOLUME(folder)
}

impl Worker {
    fn new(runner: Arc<dyn Runner>, post: Arc<dyn Fn(News) + Send + Sync>) -> Self {
        Self {
            runner,
            post,
            want: Want::default(),
            folder_repo: HashMap::new(),
            repos: HashMap::new(),
            prs: HashMap::new(),
            news: HashMap::new(),
            gh_next: None,
            last_ask: None,
            backoff: Backoff::default(),
            trouble: None,
            sent: None,
            dirty: false,
            on_local_volume: ON_LOCAL_VOLUME,
        }
    }

    fn run(mut self, rx: &Receiver<Cmd>) {
        loop {
            let got = if self.want.folders.is_empty() {
                // sync-ok: the git marks worker waits for work
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                // sync-ok: the git marks worker waits for the next stat
                rx.recv_timeout(STAT_EVERY)
            };
            match got {
                Ok(c) => self.take(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Take every waiting message before working, so a burst of changes is one pass.
            while let Ok(c) = rx.try_recv() {
                self.take(c);
            }
            self.pass(Instant::now());
        }
    }

    fn take(&mut self, c: Cmd) {
        match c {
            Cmd::Want(w) => self.set_want(w),
            Cmd::Nudge => self.dirty = true,
            Cmd::LookAgain => self.look_again(Instant::now()),
        }
    }

    /// Ends the long wait after a missing or signed-out `gh`; a back-off for any other reason stands.
    fn look_again(&mut self, now: Instant) {
        if self.trouble.is_some() {
            let soon = self.last_ask.map_or(now, |l| (l + NEW_BRANCH_GAP).max(now));
            self.gh_next = Some(self.gh_next.map_or(soon, |n| n.min(soon)));
        }
    }

    fn set_want(&mut self, w: Want) {
        if w.github && (!self.want.github || (w.news && !self.want.news)) {
            self.gh_next = Some(Instant::now());
        }
        if !w.news {
            self.news.clear();
        }
        self.folder_repo.retain(|f, _| w.folders.contains(f));
        self.want = w;
    }

    fn pass(&mut self, now: Instant) {
        let force = std::mem::take(&mut self.dirty);
        // A turn ended: a folder that was in no repo may be one now (`git init`, a clone into it), so it looks again.
        if force {
            self.folder_repo.retain(|_, top| top.is_some());
        }
        // Each new folder finds its repo once.
        for f in &self.want.folders {
            if !self.folder_repo.contains_key(f) {
                // A network volume is never read (rule 1915): git and the stats would cross the network.
                let dirs = Some(Path::new(f))
                    .filter(|p| (self.on_local_volume)(p))
                    .and_then(|p| find_repo(p, self.on_local_volume));
                let top = dirs.as_ref().map(|d| d.top.clone());
                if let Some(d) = dirs {
                    self.repos.entry(d.top.clone()).or_insert(RepoState {
                        dirs: d,
                        sig: None,
                        local: None,
                        head: None,
                        pr_key: None,
                    });
                }
                self.folder_repo.insert(f.clone(), top);
            }
        }
        let live: BTreeSet<PathBuf> = self.folder_repo.values().flatten().cloned().collect();
        self.repos.retain(|top, _| live.contains(top));

        let mut pushed = false;
        for st in self.repos.values_mut() {
            let paths = stat_paths(&st.dirs, st.local.as_ref());
            let sig = signature(&paths);
            if !force && st.sig.as_ref() == Some(&sig) {
                continue;
            }
            // `core.fsmonitor` off: a repo's own config never makes Flare start the program it names.
            let args: Vec<String> = [
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "status",
                "--porcelain=v2",
                "--branch",
                "-uno",
                "--ignore-submodules",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
            let (local, head) = match self
                .runner
                .run("git", &args, Some(&st.dirs.top), GIT_TIMEOUT)
            {
                RunOut::Ok(out) => (parse_status_v2(&out), head_of(&out)),
                _ => (None, None),
            };
            let was_ahead = st.local.as_ref().is_some_and(|l| l.counted && l.ahead > 0);
            let now_even = local.as_ref().is_some_and(|l| l.counted && l.ahead == 0);
            pushed |= was_ahead && now_even;
            st.pr_key = local.as_ref().and_then(|l| pr_key(&st.dirs, l));
            // Another commit, or a push: what GitHub said before is of the old one. Not known until it answers again.
            if (st.head != head || (was_ahead && now_even))
                && let Some(k) = &st.pr_key
            {
                self.news.remove(k);
            }
            st.head = head;
            st.local = local;
            // The files after the read (the upstream's ref may be new), each as it was before it: what changed while
            // git ran may not be in its answer, so the next pass reads again.
            let after = stat_paths(&st.dirs, st.local.as_ref());
            st.sig = Some(
                signature(&after)
                    .into_iter()
                    .zip(&after)
                    .map(|(new, p)| paths.iter().position(|o| o == p).map_or(new, |i| sig[i]))
                    .collect(),
            );
        }
        if pushed && self.want.github {
            let soon = now + AFTER_PUSH;
            self.gh_next = Some(self.gh_next.map_or(soon, |n| n.min(soon)));
        }
        let due = self.gh_next.is_none_or(|n| now >= n);
        if self.want.github && (due || self.new_branch_due(now)) {
            self.ask_github(now);
            // An early call that worked leaves the planned one in place: it may be the one after a push.
            if due || !self.backoff.is_clear() {
                self.gh_next = Some(now + self.backoff.delay());
            }
        }
        self.publish();
    }

    /// A branch GitHub was not asked about yet may be asked about now: the last call worked and is long enough ago.
    fn new_branch_due(&self, now: Instant) -> bool {
        self.backoff.is_clear()
            && self.last_ask.is_none_or(|l| now >= l + NEW_BRANCH_GAP)
            && self
                .repos
                .values()
                .filter_map(|r| r.pr_key.as_ref())
                .any(|k| !self.prs.contains_key(k))
    }

    fn ask_github(&mut self, now: Instant) {
        let keys: Vec<PrKey> = self
            .repos
            .values()
            .filter_map(|r| r.pr_key.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if keys.is_empty() {
            return;
        }
        let (query, vars) = graphql_query(&keys, self.want.news);
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={query}"),
        ];
        for (k, v) in vars {
            args.push("-f".to_string());
            args.push(format!("{k}={v}"));
        }
        self.last_ask = Some(now);
        let text = match self.runner.run("gh", &args, None, GH_TIMEOUT) {
            RunOut::Ok(t) => t,
            // A GraphQL error (a repo not found among others) still answers for the rest.
            RunOut::Failed(t) if t.trim_start().starts_with('{') => t,
            RunOut::Missing => return self.gh_unavailable(GhTrouble::NotFound),
            RunOut::Failed(t) if t.contains("gh auth login") || t.contains("not logged") => {
                return self.gh_unavailable(GhTrouble::SignedOut);
            }
            RunOut::Failed(_) | RunOut::TimedOut => return self.gh_failed(),
        };
        match parse_graphql(&text, keys.len()) {
            Ok(prs) => {
                self.backoff.ok();
                if self.want.news {
                    self.news = keys
                        .iter()
                        .cloned()
                        .zip(pr_news::parse(&text, keys.len()))
                        .filter_map(|(k, a)| Some((k, a?)))
                        .collect();
                }
                self.prs = keys.into_iter().zip(prs).collect();
                self.set_trouble(None);
            }
            Err(GhError::SignedOut) => self.gh_unavailable(GhTrouble::SignedOut),
            Err(GhError::RateLimited | GhError::Bad) => self.gh_failed(),
        }
    }

    /// `gh` cannot answer until the user does something: no pull requests, and the longest wait.
    fn gh_unavailable(&mut self, why: GhTrouble) {
        self.backoff.unavailable();
        self.prs.clear();
        self.news.clear();
        self.set_trouble(Some(why));
    }

    /// A failure that may pass by itself.
    fn gh_failed(&mut self) {
        // The longest wait was for a `gh` that could not answer at all.
        if self.trouble.is_some() {
            self.backoff.ok();
        }
        self.backoff.failed();
        self.set_trouble(None);
    }

    fn set_trouble(&mut self, t: Option<GhTrouble>) {
        if self.trouble != t {
            self.trouble = t;
            (self.post)(News::Gh(t));
        }
    }

    fn publish(&mut self) {
        let snap: Snapshot = self
            .folder_repo
            .iter()
            .filter_map(|(f, top)| {
                let st = self.repos.get(top.as_ref()?)?;
                let found = st
                    .pr_key
                    .as_ref()
                    .filter(|_| self.want.github)
                    .and_then(|k| Some((k, self.prs.get(k)?.as_ref()?)));
                let news = st
                    .pr_key
                    .as_ref()
                    .filter(|_| self.want.github && self.want.news)
                    .and_then(|k| Some((k.clone(), self.news.get(k)?.clone())));
                Some((
                    f.clone(),
                    FolderGit {
                        local: st.local.clone(),
                        pr: found.map(|(_, p)| p.clone()),
                        link: found.map(|(k, p)| PrLink {
                            owner: k.owner.clone(),
                            repo: k.repo.clone(),
                            number: p.number,
                        }),
                        news,
                    },
                ))
            })
            .collect();
        if self.sent.as_ref() != Some(&snap) {
            (self.post)(News::Folders(snap.clone()));
            self.sent = Some(snap);
        }
    }
}

/// The commit checked out, from the same text as [`parse_status_v2`].
fn head_of(status: &str) -> Option<String> {
    let oid = status
        .lines()
        .find_map(|l| l.strip_prefix("# branch.oid "))?;
    Some(oid.trim().to_string())
}

/// The GitHub branch a local branch's pull request comes from: the upstream's remote and branch, else `origin` and the
/// local branch's own name. `None` for a detached HEAD or a remote not on github.com.
fn pr_key(dirs: &RepoDirs, l: &LocalGit) -> Option<PrKey> {
    let branch = l.branch.as_deref()?;
    let (remote, remote_branch) = match l.upstream.as_deref().and_then(|u| u.split_once('/')) {
        Some((r, b)) => (r, b),
        None => ("origin", branch),
    };
    // sync-ok: the git marks worker
    let config = std::fs::read_to_string(dirs.common.join("config")).ok()?;
    let (owner, repo) = github_repo(&remote_url(&config, remote)?)?;
    Some(PrKey {
        owner,
        repo,
        branch: remote_branch.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers `git` and `gh` from what the test set, and counts the calls.
    #[derive(Default)]
    struct Fake {
        git: Mutex<String>,
        gh: Mutex<Option<RunOut>>,
        calls: Mutex<Vec<String>>,
        /// What `gh` was last asked, in one line.
        asked: Mutex<String>,
        /// A file something else writes while the next `git` runs.
        meanwhile: Mutex<Option<PathBuf>>,
    }

    impl Runner for Fake {
        fn run(&self, prog: &str, args: &[String], _: Option<&Path>, _: Duration) -> RunOut {
            self.calls.lock().unwrap().push(prog.to_string());
            // One line each: nothing reaches a program that could be read as a second argument.
            assert!(!args.iter().any(|a| a.contains('\n')), "{args:?}");
            match prog {
                "git" => {
                    if let Some(p) = self.meanwhile.lock().unwrap().take() {
                        std::fs::write(p, "a fetch\n").unwrap();
                    }
                    RunOut::Ok(self.git.lock().unwrap().clone())
                }
                _ => {
                    *self.asked.lock().unwrap() = args.join(" ");
                    self.gh.lock().unwrap().clone().unwrap_or(RunOut::Missing)
                }
            }
        }
    }

    fn repo(dir: &Path, worktree: bool) -> PathBuf {
        let main = dir.join("main");
        let git = main.join(".git");
        std::fs::create_dir_all(git.join("refs/heads/feat")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        std::fs::write(
            git.join("config"),
            "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n",
        )
        .unwrap();
        if !worktree {
            return main;
        }
        let wt_git = git.join("worktrees/wt");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let wt = dir.join("wt");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        wt
    }

    #[test]
    fn a_failed_gh_keeps_its_json_answer_and_anything_else_its_error() {
        let json = "{\"data\":{\"p0\":null}}".to_string();
        let gh_err = "gh: Could not resolve to a Repository".to_string();
        assert_eq!(failed_text(json.clone(), gh_err.clone()), json);
        assert_eq!(failed_text("".into(), gh_err.clone()), gh_err);
        assert_eq!(failed_text("plain".into(), String::new()), "plain");
    }

    #[test]
    fn no_run_is_sent_to_another_repository_or_to_the_network() {
        let args = ["status".to_string()];
        let cmd = ProcRunner::command(Path::new("git"), &args, None, None);
        // `None` is a variable taken away.
        let vars: HashMap<_, _> = cmd.get_envs().collect();
        for name in GIT_PLACE_VARS {
            assert_eq!(vars.get(std::ffi::OsStr::new(name)), Some(&None), "{name}");
        }
        for name in ["GIT_NO_LAZY_FETCH", "GIT_TERMINAL_PROMPT"] {
            let set = vars.get(std::ffi::OsStr::new(name)).copied().flatten();
            assert!(set.is_some(), "{name}");
        }
    }

    /// The Changes view's reads: no more than the limit is kept, and a full answer says it is whole. The program is this
    /// test itself, listing its tests.
    #[test]
    fn a_limited_run_stops_at_its_limit_and_a_plain_one_does_not() {
        let me = std::env::current_exe().unwrap();
        let args = ["--list".to_string()];
        let long = Duration::from_secs(60);
        let RunOut::Ok(all) = ProcRunner::run_at(&me, &args, None, long, None) else {
            panic!("the list failed");
        };
        assert!(all.len() > 2000, "{}", all.len());
        let me = me.to_str().unwrap();
        let BytesOut::Done { out, cut } = ProcRunner.run_bytes(me, &args, None, long, 100) else {
            panic!("the limited list failed");
        };
        assert!(cut);
        assert_eq!(out, &all.as_bytes()[..100]);
        let whole = ProcRunner.run_bytes(me, &args, None, long, all.len());
        let want = BytesOut::Done {
            out: all.into_bytes(),
            cut: false,
        };
        assert!(whole == want);
    }

    #[test]
    fn only_a_silent_exit_1_says_that_there_is_nothing() {
        let ended = |code: Option<i32>, out: &str, err: &str| {
            failed_bytes(&Raw {
                ok: false,
                code,
                out: out.as_bytes().to_vec(),
                err: err.as_bytes().to_vec(),
                cut: false,
            })
        };
        let failed = |why: &str| BytesOut::Failed(why.into());
        assert_eq!(ended(Some(1), "", ""), BytesOut::Nothing);
        // A kill, git's own fatal exit and a crash on Windows, all with no word.
        for code in [None, Some(2), Some(128), Some(-1_073_741_819)] {
            assert_eq!(ended(code, "", ""), failed(""), "{code:?}");
        }
        assert_eq!(ended(Some(1), "", "warning: x"), failed("warning: x"));
        assert_eq!(ended(Some(1), "x", ""), failed("x"));
        assert_eq!(ended(Some(1), "", "\n"), failed(""));
    }

    /// The runners of the other tests answer a limited read from their text.
    #[test]
    fn a_runner_with_text_only_answers_in_bytes() {
        let fake = Fake::default();
        *fake.git.lock().unwrap() = "abcdef".into();
        let ask = |max| fake.run_bytes("git", &[], None, GIT_TIMEOUT, max);
        let done = |out: &str, cut| BytesOut::Done {
            out: out.as_bytes().to_vec(),
            cut,
        };
        assert_eq!(ask(4), done("abcd", true));
        assert_eq!(ask(6), done("abcdef", false));
        let none = NoRunner.run_bytes("git", &[], None, GIT_TIMEOUT, 4);
        assert_eq!(none, BytesOut::Missing);
    }

    #[test]
    fn a_review_read_cannot_fetch_and_takes_no_repo_from_the_environment() {
        let mut cmd = std::process::Command::new("git");
        review_env(&mut cmd);
        let env: HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
                (text(k), v.map(text))
            })
            .collect();
        assert_eq!(env["GIT_ALLOW_PROTOCOL"].as_deref(), Some("none"));
        assert_eq!(env["GIT_NO_LAZY_FETCH"].as_deref(), Some("1"));
        assert_eq!(env["GIT_ASKPASS"].as_deref(), Some(""));
        for gone in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_EXTERNAL_DIFF",
        ] {
            assert_eq!(env[gone], None, "{gone}");
        }
    }

    /// The runner's wall time for a quick program (docs/perf/2026-12-23-app-idle.md):
    /// `cargo test --release -p flare --bin flare bench_proc_runner -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_proc_runner() {
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let status: Vec<String> = ["status", "--porcelain=v2", "--branch", "-uno"]
            .map(String::from)
            .into();
        let median = |what: &str, f: &dyn Fn() -> RunOut| {
            let mut ms: Vec<f64> = (0..31)
                .map(|_| {
                    let t = Instant::now();
                    assert!(matches!(f(), RunOut::Ok(_)), "{what} ran");
                    t.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            ms.sort_by(f64::total_cmp);
            eprintln!("{what}: median {:.2} ms, min {:.2} ms", ms[15], ms[0]);
        };
        median("/bin/echo", &|| {
            ProcRunner::run_at(
                Path::new("/bin/echo"),
                &["x".into()],
                None,
                Duration::from_secs(5),
                None,
            )
        });
        median("git status", &|| {
            ProcRunner.run("git", &status, Some(&here), Duration::from_secs(10))
        });
    }

    /// One real read of this worktree through the real runner (git and gh as installed). Run by hand:
    /// `cargo nextest run -p flare --run-ignored only -E 'test(a_real_read_of_this_repo)'`.
    #[test]
    #[ignore]
    fn a_real_read_of_this_repo() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&got);
        let mut w = Worker::new(
            Arc::new(ProcRunner),
            Arc::new(move |n| {
                if let News::Folders(s) = n {
                    g.lock().unwrap().push(s);
                }
            }),
        );
        let here = env!("CARGO_MANIFEST_DIR").to_string();
        w.set_want(Want {
            folders: [here.clone()].into(),
            github: true,
            news: true,
        });
        w.pass(Instant::now());
        let snap = got.lock().unwrap().last().cloned().expect("a snapshot");
        eprintln!("{:#?}", snap[&here]);
        assert!(
            snap[&here]
                .local
                .as_ref()
                .is_some_and(|l| l.branch.is_some())
        );
    }

    #[test]
    fn a_worktree_finds_its_own_git_dir_and_the_common_one() {
        let t = tempfile::tempdir().unwrap();
        let wt = repo(t.path(), true);
        let d = find_repo(&wt.join("src"), |_| true).unwrap();
        assert_eq!(d.top, wt);
        assert!(d.git_dir.ends_with("worktrees/wt"));
        assert_eq!(
            std::fs::canonicalize(&d.common).unwrap(),
            std::fs::canonicalize(t.path().join("main/.git")).unwrap()
        );
        assert_eq!(
            find_repo(&t.path().join("main"), |_| true).unwrap().top,
            t.path().join("main")
        );
    }

    #[test]
    fn a_folder_outside_any_repo_has_none() {
        let t = tempfile::tempdir().unwrap();
        // The temp folder may itself sit in a repo on some machines: only a match inside it counts.
        if let Some(d) = find_repo(t.path(), |_| true) {
            assert!(!d.top.starts_with(t.path()));
        }
    }

    #[test]
    fn unc_and_verbatim_paths_are_skipped() {
        assert!(!local_folder("\\\\server\\share\\x"));
        assert!(!local_folder("\\\\?\\C:\\x"));
        assert!(!local_folder("//server/share"));
        assert!(!local_folder("/\\server/share"));
        assert!(!local_folder("\\/server/share"));
        assert!(!local_folder(""));
        assert!(local_folder("C:\\Users\\x"));
        assert!(local_folder("/Users/x"));
    }

    const STATUS: &str = "# branch.oid abc\n# branch.head feat/x\n# branch.upstream origin/feat/x\n# branch.ab +2 -0\n";

    fn worker(fake: &Arc<Fake>) -> (Worker, Arc<Mutex<Vec<Snapshot>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&got);
        let runner: Arc<dyn Runner> = Arc::clone(fake) as Arc<dyn Runner>;
        (
            Worker::new(
                runner,
                Arc::new(move |n| {
                    if let News::Folders(s) = n {
                        g.lock().unwrap().push(s);
                    }
                }),
            ),
            got,
        )
    }

    #[test]
    fn two_sessions_in_one_repo_run_git_once_and_a_quiet_repo_not_again() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        std::fs::create_dir_all(main.join("sub")).unwrap();
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        let (mut w, got) = worker(&fake);
        let a = main.display().to_string();
        let b = main.join("sub").display().to_string();
        w.set_want(Want {
            folders: [a.clone(), b.clone()].into(),
            github: false,
            ..Default::default()
        });
        w.pass(Instant::now());
        assert_eq!(fake.calls.lock().unwrap().as_slice(), ["git"]);
        let snap = got.lock().unwrap().last().cloned().unwrap();
        assert_eq!(snap[&a].local.as_ref().unwrap().ahead, 2);
        assert_eq!(snap[&a], snap[&b]);
        // Nothing changed on disk: no process, no new snapshot.
        w.pass(Instant::now());
        assert_eq!(fake.calls.lock().unwrap().len(), 1);
        assert_eq!(got.lock().unwrap().len(), 1);
        // A turn ended: read again.
        w.dirty = true;
        w.pass(Instant::now());
        assert_eq!(fake.calls.lock().unwrap().len(), 2);
    }

    /// Rule 1915: a folder on a network volume is never read, and a turn's end does not change that.
    #[test]
    fn a_folder_on_a_network_volume_runs_no_git() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        let (mut w, got) = worker(&fake);
        w.on_local_volume = |_| false;
        let a = main.display().to_string();
        w.set_want(Want {
            folders: [a.clone()].into(),
            github: true,
            ..Default::default()
        });
        w.pass(Instant::now());
        w.dirty = true;
        w.pass(Instant::now());
        assert!(fake.calls.lock().unwrap().is_empty());
        assert!(got.lock().unwrap().iter().all(|s| !s.contains_key(&a)));
    }

    /// Rules 1911 and 1912 on macOS: a hung program is killed with what it started (the reads would otherwise wait for
    /// the leftover holding the pipes), and every run is niced.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_run_is_niced_and_a_timeout_ends_its_group() {
        let t = tempfile::tempdir().unwrap();
        let pid_file = t.path().join("pid");
        let script = format!("/bin/sleep 30 & echo $! > '{}'; wait", pid_file.display());
        let args = ["-c".to_string(), script];
        // run_at, not run: the program lookup would read this Mac's login shell inside the timed window.
        let sh = Path::new("/bin/sh");
        let start = Instant::now();
        assert_eq!(
            ProcRunner::run_at(sh, &args, None, Duration::from_millis(500), None),
            RunOut::TimedOut
        );
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(flare_proc::wait_for_exit(pid, Duration::from_secs(5)));
        let nice = ["-c".to_string(), "/bin/ps -o nice= -p $$".to_string()];
        let got = ProcRunner::run_at(sh, &nice, None, Duration::from_secs(10), None);
        assert_eq!(got, RunOut::Ok("10\n".into()), "{got:?}");
    }

    /// Rule 1913 (audit 2026-12-23): a program that exits on its own but leaves a job holding its pipes (a login
    /// shell's profile starting `agent &`) does not hang the worker: its group is ended after the read grace.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_leftover_holding_the_pipes_after_a_normal_exit_is_ended() {
        let t = tempfile::tempdir().unwrap();
        let pid_file = t.path().join("pid");
        let script = format!(
            "/bin/sleep 60 & echo $! > '{}'; printf PATH=/x",
            pid_file.display()
        );
        let args = ["-c".to_string(), script];
        let sh = Path::new("/bin/sh");
        let start = Instant::now();
        let got = ProcRunner::run_at(sh, &args, None, Duration::from_secs(5), None);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(got, RunOut::Ok("PATH=/x".into()), "{got:?}");
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(flare_proc::wait_for_exit(pid, Duration::from_secs(5)));
    }

    /// Issue 478: on Windows too, what a program leaves behind with its pipes never keeps the worker waiting.
    #[cfg(windows)]
    #[test]
    fn a_leftover_holding_the_pipes_does_not_keep_a_windows_run_waiting() {
        let args = ["/c", "echo done& start /b ping -n 20 127.0.0.1"].map(str::to_string);
        let start = Instant::now();
        let long = Duration::from_secs(60);
        let got = ProcRunner::run_at(Path::new("cmd.exe"), &args, None, long, None);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        assert!(
            matches!(&got, RunOut::Ok(s) if s.contains("done")),
            "{got:?}"
        );
    }

    /// Issue 478: a change while git ran may not be in its answer, so the next pass reads again, once.
    #[test]
    fn a_change_while_git_runs_is_read_at_the_next_pass() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        fake.set_git(STATUS);
        *fake.meanwhile.lock().unwrap() = Some(main.join(".git/FETCH_HEAD"));
        let (mut w, _got) = worker(&fake);
        w.set_want(Want {
            folders: [main.display().to_string()].into(),
            ..Default::default()
        });
        for runs in [1, 2, 2] {
            w.pass(Instant::now());
            assert_eq!(fake.calls.lock().unwrap().len(), runs);
        }
    }

    /// Issue 478, rule 1915: a worktree on this disk whose own or common git folder is on a network volume runs no git.
    #[test]
    fn a_worktree_whose_git_folder_is_on_a_network_volume_runs_no_git() {
        let t = tempfile::tempdir().unwrap();
        let wt = repo(t.path(), true);
        let git_calls = |on_local_volume: fn(&Path) -> bool| {
            let fake = Arc::new(Fake::default());
            fake.set_git(STATUS);
            let (mut w, _got) = worker(&fake);
            w.on_local_volume = on_local_volume;
            w.set_want(Want {
                folders: [wt.display().to_string()].into(),
                ..Default::default()
            });
            w.pass(Instant::now());
            fake.calls.lock().unwrap().len()
        };
        assert_eq!(git_calls(|_| true), 1);
        assert_eq!(git_calls(|p| !p.ends_with("worktrees/wt")), 0, "its own");
        // The common folder is `<own>/../..`, as `commondir` names it.
        assert_eq!(git_calls(|p| !p.ends_with("..")), 0, "the common one");
    }

    /// Rule 2065: git reads a `commondir` as bytes, so one that is no text can still name a folder on the network.
    #[test]
    fn a_commondir_that_cannot_be_read_is_no_repo() {
        let t = tempfile::tempdir().unwrap();
        let wt = repo(t.path(), true);
        let own = t.path().join("main/.git/worktrees/wt");
        std::fs::write(own.join("commondir"), b"//server/share/\xff\n").unwrap();
        assert_eq!(find_repo(&wt, |_| true), None, "not text");
        std::fs::remove_file(own.join("commondir")).unwrap();
        assert_eq!(find_repo(&wt, |_| true).unwrap().common, own, "none there");
    }

    /// Issue 478: a `HEAD` that names a path instead of a ref never sends the stats out of the git folder.
    #[test]
    fn a_head_that_names_a_path_is_not_followed() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let dirs = find_repo(&main, |_| true).unwrap();
        let refs = stat_paths(&dirs, None);
        assert_eq!(refs.last(), Some(&dirs.common.join("refs/heads/feat/x")));
        for head in ["//server/share/x", "/Volumes/share/x", "refs/../../../x"] {
            std::fs::write(main.join(".git/HEAD"), format!("ref: {head}\n")).unwrap();
            assert_eq!(stat_paths(&dirs, None), refs[..refs.len() - 1], "{head}");
        }
    }

    #[test]
    fn a_folder_made_a_repo_is_found_after_a_turn_ends() {
        let t = tempfile::tempdir().unwrap();
        let plain = t.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        let (mut w, got) = worker(&fake);
        let a = plain.display().to_string();
        w.set_want(Want {
            folders: [a.clone()].into(),
            github: false,
            ..Default::default()
        });
        w.pass(Instant::now());
        // The temp folder may sit in a repo on some machines: only then can git have run.
        let outside = find_repo(&plain, |_| true).is_none();
        if outside {
            assert!(fake.calls.lock().unwrap().is_empty());
        }
        // `git init` in place, then the agent's turn ends.
        let git = plain.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        w.dirty = true;
        w.pass(Instant::now());
        let snap = got.lock().unwrap().last().cloned().unwrap();
        assert_eq!(snap[&a].local.as_ref().map(|l| l.ahead), Some(2));
    }

    #[test]
    fn github_is_asked_once_for_every_branch_and_backs_off_on_failure() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        *fake.gh.lock().unwrap() = Some(RunOut::Ok(
            r#"{"data":{"p0":{"pullRequests":{"nodes":[{"number":386,"title":"Fix the sidebar","state":"OPEN","isDraft":false,"isCrossRepository":false,"commits":{"nodes":[]}}]}}}}"#.into(),
        ));
        let (mut w, got) = worker(&fake);
        let a = main.display().to_string();
        w.set_want(Want {
            folders: [a.clone()].into(),
            github: true,
            ..Default::default()
        });
        let now = Instant::now();
        w.pass(now);
        let snap = got.lock().unwrap().last().cloned().unwrap();
        let pr = snap[&a].pr.as_ref().unwrap();
        assert_eq!((pr.number, pr.title.as_str()), (386, "Fix the sidebar"));
        assert_eq!(
            snap[&a].link,
            Some(PrLink {
                owner: "o".into(),
                repo: "r".into(),
                number: 386
            })
        );
        assert_eq!(fake.calls.lock().unwrap().as_slice(), ["git", "gh"]);
        // Not again before the poll.
        w.pass(now + Duration::from_secs(10));
        assert_eq!(fake.calls.lock().unwrap().len(), 2);
        // Rate limited: the next wait doubles.
        *fake.gh.lock().unwrap() = Some(RunOut::Failed("HTTP 429".into()));
        w.gh_next = Some(now);
        w.pass(now);
        assert_eq!(w.backoff.delay(), crate::git_marks::GH_POLL * 2);
        // The PR seen before is kept through a failure.
        let kept = &w.sent.as_ref().unwrap()[&a];
        assert_eq!(kept.pr.as_ref().map(|p| p.number), Some(386));
    }

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    /// One open pull request with failed checks, as both blocks of the call name it.
    fn failed_pr() -> RunOut {
        let checks =
            r#""commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"FAILURE"}}}]}"#;
        RunOut::Ok(format!(
            r#"{{"data":{{"p0":{{"pullRequests":{{"nodes":[{{"number":386,"state":"OPEN","isDraft":false,"isCrossRepository":false,{checks}}}]}}}},"w0":{{"pullRequests":{{"nodes":[{{"number":386,"isDraft":false,"isCrossRepository":false,"headRefOid":"{HEAD}","mergeable":"MERGEABLE",{checks},"reviews":{{"nodes":[]}},"comments":{{"nodes":[]}}}}]}}}}}}}}"#
        ))
    }

    /// Rule 1532: the messages about a pull request ride on the one call of the marks, with its pace and its back-off.
    #[test]
    fn news_uses_the_same_call_and_back_off() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        *fake.gh.lock().unwrap() = Some(failed_pr());
        let (mut w, _got) = worker(&fake);
        let a = main.display().to_string();
        let gh_calls = || {
            let calls = fake.calls.lock().unwrap();
            calls.iter().filter(|c| *c == "gh").count()
        };
        let want = |news| Want {
            folders: [a.clone()].into(),
            github: true,
            news,
        };
        let head = |w: &Worker| {
            let (key, answer) = w.sent.as_ref().unwrap()[&a].news.clone()?;
            assert_eq!(key.branch, "feat/x");
            answer.pr.map(|p| p.head)
        };
        // Off: not asked for, and not shown though the answer has it.
        w.set_want(want(false));
        w.pass(Instant::now());
        assert_eq!((gh_calls(), head(&w)), (1, None));
        assert!(!fake.asked.lock().unwrap().contains("w0:"));
        // On: asked at once, both blocks in one call.
        w.set_want(want(true));
        let now = Instant::now();
        w.pass(now);
        assert_eq!((gh_calls(), head(&w).as_deref()), (2, Some(HEAD)));
        {
            let asked = fake.asked.lock().unwrap();
            assert!(asked.contains("p0:") && asked.contains("w0:"), "{asked}");
        }
        // Not again before the poll.
        assert_eq!(w.gh_next, Some(now + crate::git_marks::GH_POLL));
        w.pass(now + Duration::from_secs(10));
        assert_eq!(gh_calls(), 2);
        // A failed call changes nothing, and the next wait doubles.
        *fake.gh.lock().unwrap() = Some(RunOut::Failed("HTTP 429".into()));
        w.gh_next = Some(now);
        w.pass(now);
        assert_eq!((gh_calls(), head(&w).as_deref()), (3, Some(HEAD)));
        assert_eq!(w.gh_next, Some(now + crate::git_marks::GH_POLL * 2));
        // An answer with no news block is not known.
        *fake.gh.lock().unwrap() = Some(RunOut::Ok(r#"{"data":{"p0":null,"w0":null}}"#.into()));
        w.gh_next = Some(now);
        w.pass(now);
        assert_eq!((gh_calls(), head(&w)), (4, None));
        // Logged out: nothing is known any more.
        *fake.gh.lock().unwrap() = Some(failed_pr());
        w.gh_next = Some(now);
        w.pass(now);
        assert!(head(&w).is_some());
        *fake.gh.lock().unwrap() = Some(RunOut::Missing);
        w.gh_next = Some(now);
        w.pass(now);
        assert_eq!((gh_calls(), head(&w)), (6, None));
        // Off again: no call, and nothing kept.
        w.set_want(want(false));
        w.pass(now);
        assert_eq!(gh_calls(), 6);
        assert!(w.news.is_empty());
    }

    /// Failed checks of a commit that was replaced are never told: after a new commit or a push the news is not known
    /// until GitHub answers again. The marks keep what they had.
    #[test]
    fn a_new_commit_or_a_push_drops_the_old_news() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let a = main.display().to_string();
        for changed in [
            STATUS.replace("oid abc", "oid def"),
            STATUS.replace("+2", "+0"),
        ] {
            let fake = Arc::new(Fake::default());
            *fake.git.lock().unwrap() = STATUS.to_string();
            *fake.gh.lock().unwrap() = Some(failed_pr());
            let (mut w, _got) = worker(&fake);
            w.set_want(Want {
                folders: [a.clone()].into(),
                github: true,
                news: true,
            });
            let now = Instant::now();
            w.pass(now);
            // A turn that changed nothing keeps it.
            w.dirty = true;
            w.pass(now);
            assert!(w.sent.as_ref().unwrap()[&a].news.is_some());
            *fake.git.lock().unwrap() = changed;
            w.dirty = true;
            w.pass(now);
            let shown = w.sent.as_ref().unwrap()[&a].clone();
            assert_eq!(shown.news, None);
            assert_eq!(shown.pr.map(|p| p.number), Some(386));
            // The next answer brings it back.
            w.gh_next = Some(now);
            w.pass(now);
            assert!(w.sent.as_ref().unwrap()[&a].news.is_some());
        }
    }

    #[test]
    fn gh_missing_shows_no_pr_and_waits_the_longest() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        let (mut w, got) = worker(&fake);
        let a = main.display().to_string();
        w.set_want(Want {
            folders: [a.clone()].into(),
            github: true,
            ..Default::default()
        });
        w.pass(Instant::now());
        let snap = got.lock().unwrap().last().cloned().unwrap();
        assert_eq!((&snap[&a].pr, &snap[&a].link), (&None, &None));
        assert!(snap[&a].local.is_some());
        assert_eq!(w.backoff.delay(), crate::git_marks::GH_MAX_WAIT);
    }

    #[test]
    fn a_push_asks_github_again_soon() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let fake = Arc::new(Fake::default());
        *fake.git.lock().unwrap() = STATUS.to_string();
        *fake.gh.lock().unwrap() = Some(RunOut::Ok(r#"{"data":{"p0":null}}"#.into()));
        let (mut w, _got) = worker(&fake);
        w.set_want(Want {
            folders: [main.display().to_string()].into(),
            github: true,
            ..Default::default()
        });
        let now = Instant::now();
        w.pass(now);
        let far = w.gh_next.unwrap();
        assert!(far >= now + crate::git_marks::GH_POLL - Duration::from_secs(1));
        *fake.git.lock().unwrap() = STATUS.replace("+2", "+0");
        w.dirty = true;
        w.pass(now);
        assert!(w.gh_next.unwrap() <= now + AFTER_PUSH);
    }

    /// An answer with no pull request for any number of branches.
    const NO_PRS: &str = r#"{"data":{}}"#;

    impl Fake {
        fn set_git(&self, out: &str) {
            *self.git.lock().unwrap() = out.to_string();
        }

        fn gh_calls(&self) -> usize {
            let calls = self.calls.lock().unwrap();
            calls.iter().filter(|c| *c == "gh").count()
        }
    }

    /// A worker that wants pull requests for one repo on `feat/x`, not run yet.
    fn asking(dir: &Path, gh: Option<RunOut>) -> (Worker, Arc<Fake>) {
        let main = repo(dir, false);
        let fake = Arc::new(Fake::default());
        fake.set_git(STATUS);
        *fake.gh.lock().unwrap() = gh;
        let (mut w, _got) = worker(&fake);
        w.set_want(Want {
            folders: [main.display().to_string()].into(),
            github: true,
            ..Default::default()
        });
        (w, fake)
    }

    #[test]
    fn a_new_branch_is_asked_about_at_once() {
        let t = tempfile::tempdir().unwrap();
        let (mut w, fake) = asking(t.path(), Some(RunOut::Ok(NO_PRS.into())));
        let now = Instant::now();
        // A detached HEAD has nothing to ask about: `gh` does not run, so it starts no gap.
        fake.set_git("# branch.oid abc\n# branch.head (detached)\n");
        w.pass(now);
        assert_eq!(fake.gh_calls(), 0);
        fake.set_git(STATUS);
        w.dirty = true;
        w.pass(now + Duration::from_secs(3));
        assert_eq!(fake.gh_calls(), 1);
        fake.set_git(&STATUS.replace("feat/x", "feat/y"));
        w.dirty = true;
        w.pass(now + Duration::from_secs(33));
        assert_eq!(fake.gh_calls(), 2);
        let asked: Vec<&str> = w.prs.keys().map(|k| k.branch.as_str()).collect();
        assert_eq!(asked, ["feat/y"]);
    }

    #[test]
    fn a_new_branch_keeps_the_call_after_a_push_unless_it_fails() {
        for (answer, works) in [
            (RunOut::Ok(NO_PRS.into()), true),
            (RunOut::Failed("HTTP 502".into()), false),
        ] {
            let t = tempfile::tempdir().unwrap();
            let (mut w, fake) = asking(t.path(), Some(RunOut::Ok(NO_PRS.into())));
            let now = Instant::now();
            w.pass(now);
            let pushed = now + Duration::from_secs(25);
            let even = STATUS.replace("+2", "+0");
            fake.set_git(&even);
            w.dirty = true;
            w.pass(pushed);
            assert_eq!(fake.gh_calls(), 1);
            fake.set_git(&even.replace("feat/x", "feat/y"));
            *fake.gh.lock().unwrap() = Some(answer);
            let moved = pushed + Duration::from_secs(5);
            w.dirty = true;
            w.pass(moved);
            assert_eq!(fake.gh_calls(), 2);
            let next = if works {
                pushed + AFTER_PUSH
            } else {
                moved + w.backoff.delay()
            };
            assert_eq!(w.gh_next, Some(next));
        }
    }

    #[test]
    fn new_branches_inside_the_gap_share_one_call() {
        let t = tempfile::tempdir().unwrap();
        let (mut w, fake) = asking(t.path(), Some(RunOut::Ok(NO_PRS.into())));
        let now = Instant::now();
        w.pass(now);
        assert_eq!(fake.gh_calls(), 1);
        let mut want = w.want.clone();
        for name in ["two", "three"] {
            let main = repo(&t.path().join(name), false);
            std::fs::write(
                main.join(".git/config"),
                format!("[remote \"origin\"]\n\turl = git@github.com:o/{name}.git\n"),
            )
            .unwrap();
            want.folders.insert(main.display().to_string());
        }
        w.set_want(want);
        w.pass(now + Duration::from_secs(5));
        w.pass(now + NEW_BRANCH_GAP - Duration::from_secs(1));
        assert_eq!(fake.gh_calls(), 1);
        w.pass(now + NEW_BRANCH_GAP);
        assert_eq!(fake.gh_calls(), 2);
        assert_eq!(w.prs.len(), 3);
        w.pass(now + NEW_BRANCH_GAP * 2);
        assert_eq!(fake.gh_calls(), 2);
    }

    #[test]
    fn a_known_branch_is_not_asked_early() {
        // With a pull request, and answered with none.
        let with_pr = r#"{"data":{"p0":{"pullRequests":{"nodes":[{"number":7,"title":"","state":"OPEN","isDraft":false,"isCrossRepository":false,"commits":{"nodes":[]}}]}}}}"#;
        for answer in [with_pr, NO_PRS] {
            let t = tempfile::tempdir().unwrap();
            let (mut w, fake) = asking(t.path(), Some(RunOut::Ok(answer.into())));
            let now = Instant::now();
            w.pass(now);
            assert_eq!(fake.gh_calls(), 1);
            // Away to a new branch and back inside the gap: nothing new is left to ask about.
            for (secs, status) in [
                (5, STATUS.replace("feat/x", "feat/y")),
                (10, STATUS.to_string()),
                (30, STATUS.replace("+2", "+3")),
            ] {
                fake.set_git(&status);
                w.dirty = true;
                w.pass(now + Duration::from_secs(secs));
                assert_eq!(fake.gh_calls(), 1, "{answer} at {secs} s");
            }
        }
    }

    #[test]
    fn a_new_branch_waits_while_a_failure_backs_off() {
        let limited = r#"{"errors":[{"type":"RATE_LIMITED"}]}"#;
        for answer in [
            RunOut::Failed("HTTP 502".into()),
            RunOut::Ok(limited.into()),
            RunOut::TimedOut,
            RunOut::Missing,
        ] {
            let t = tempfile::tempdir().unwrap();
            let (mut w, fake) = asking(t.path(), Some(answer.clone()));
            let now = Instant::now();
            w.pass(now);
            assert_eq!(fake.gh_calls(), 1, "{answer:?}");
            fake.set_git(&STATUS.replace("feat/x", "feat/y"));
            w.dirty = true;
            w.pass(now + Duration::from_secs(60));
            assert_eq!(fake.gh_calls(), 1, "{answer:?}");
            // It is asked about when the back-off is over.
            let next = w.gh_next.unwrap();
            assert_eq!(next, now + w.backoff.delay());
            w.pass(next);
            assert_eq!(fake.gh_calls(), 2, "{answer:?}");
        }
    }

    /// Every reason the worker tells from now on.
    fn reasons(w: &mut Worker) -> Arc<Mutex<Vec<Option<GhTrouble>>>> {
        let told = Arc::new(Mutex::new(Vec::new()));
        let t = Arc::clone(&told);
        w.post = Arc::new(move |n| {
            if let News::Gh(why) = n {
                t.lock().unwrap().push(why);
            }
        });
        told
    }

    /// Runs `gh` again at once and lets it say `answer`; `None` for a `gh` that is not installed.
    fn ask_again(w: &mut Worker, fake: &Fake, now: Instant, answer: Option<RunOut>) {
        *fake.gh.lock().unwrap() = answer;
        w.gh_next = Some(now);
        w.pass(now);
    }

    const SIGNED_OUT: &str =
        "To get started with GitHub CLI, please run:  gh auth login\nAlternatively, set GH_TOKEN";
    const EXPIRED: &str = r#"{"message":"Bad credentials","status":"401"}"#;

    #[test]
    fn a_missing_or_signed_out_gh_names_the_reason_once_and_a_call_that_works_clears_it() {
        let t = tempfile::tempdir().unwrap();
        let (mut w, fake) = asking(t.path(), None);
        let told = reasons(&mut w);
        let now = Instant::now();
        w.pass(now);
        ask_again(&mut w, &fake, now, None);
        let missing = Some(GhTrouble::NotFound);
        assert_eq!(told.lock().unwrap().as_slice(), [missing]);
        for text in [SIGNED_OUT, EXPIRED] {
            ask_again(&mut w, &fake, now, Some(RunOut::Failed(text.into())));
            assert_eq!(w.backoff.delay(), crate::git_marks::GH_MAX_WAIT);
        }
        let out = Some(GhTrouble::SignedOut);
        assert_eq!(told.lock().unwrap().as_slice(), [missing, out]);
        for _ in 0..2 {
            ask_again(&mut w, &fake, now, Some(RunOut::Ok(NO_PRS.into())));
        }
        assert_eq!(told.lock().unwrap().as_slice(), [missing, out, None]);
    }

    #[test]
    fn a_title_that_says_bad_credentials_is_no_trouble() {
        let t = tempfile::tempdir().unwrap();
        let answer = r#"{"data":{"p0":{"pullRequests":{"nodes":[{"number":7,"title":"Bad credentials: run gh auth login","state":"OPEN","isDraft":false,"isCrossRepository":false,"commits":{"nodes":[]}}]}}},"errors":[{"type":"NOT_FOUND"}]}"#;
        let (mut w, _fake) = asking(t.path(), Some(RunOut::Failed(answer.into())));
        let told = reasons(&mut w);
        w.pass(Instant::now());
        assert!(told.lock().unwrap().is_empty());
        assert!(w.prs.values().flatten().any(|p| p.number == 7));
    }

    #[test]
    fn another_failure_names_no_reason_and_starts_its_own_back_off() {
        let limited = r#"{"errors":[{"type":"RATE_LIMITED"}]}"#;
        for answer in [
            RunOut::Failed("HTTP 502".into()),
            RunOut::Failed(limited.into()),
            RunOut::TimedOut,
        ] {
            let t = tempfile::tempdir().unwrap();
            let (mut w, fake) = asking(t.path(), Some(answer.clone()));
            let told = reasons(&mut w);
            let now = Instant::now();
            w.pass(now);
            assert!(told.lock().unwrap().is_empty(), "{answer:?}");
            ask_again(&mut w, &fake, now, None);
            // The reason goes, and the long wait of the missing `gh` with it.
            ask_again(&mut w, &fake, now, Some(answer.clone()));
            let want = [Some(GhTrouble::NotFound), None];
            assert_eq!(told.lock().unwrap().as_slice(), want, "{answer:?}");
            assert_eq!(w.backoff.delay(), crate::git_marks::GH_POLL * 2);
        }
    }

    #[test]
    fn looking_again_asks_only_while_there_is_a_reason_and_keeps_the_gap() {
        let secs = Duration::from_secs;
        let t = tempfile::tempdir().unwrap();
        let (mut w, fake) = asking(t.path(), None);
        let now = Instant::now();
        w.pass(now);
        w.look_again(now + secs(5));
        w.pass(now + secs(5));
        assert_eq!(fake.gh_calls(), 1);
        w.pass(now + NEW_BRANCH_GAP);
        assert_eq!(fake.gh_calls(), 2);
        // Long after the last call: at once.
        *fake.gh.lock().unwrap() = Some(RunOut::Failed("HTTP 502".into()));
        w.look_again(now + secs(100));
        w.pass(now + secs(100));
        assert_eq!(fake.gh_calls(), 3);
        // A failure with no reason to name keeps its back-off.
        w.look_again(now + secs(200));
        w.pass(now + secs(200));
        assert_eq!(fake.gh_calls(), 3);
    }

    #[test]
    fn the_pr_key_follows_the_upstream_or_falls_back_to_origin() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let d = find_repo(&main, |_| true).unwrap();
        let l = parse_status_v2(STATUS).unwrap();
        assert_eq!(
            pr_key(&d, &l),
            Some(PrKey {
                owner: "o".into(),
                repo: "r".into(),
                branch: "feat/x".into()
            })
        );
        let no_up = LocalGit {
            upstream: None,
            counted: false,
            ..l.clone()
        };
        assert_eq!(pr_key(&d, &no_up).unwrap().branch, "feat/x");
        let detached = LocalGit { branch: None, ..l };
        assert_eq!(pr_key(&d, &detached), None);
    }
}
