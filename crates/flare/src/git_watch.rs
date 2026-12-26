//! Git marks in the sidebar (rule 1532): the worker that reads them. One thread, started only while the Settings switch
//! is on or the rows' second line shows the branch (rule 1819). It finds each folder's repo by walking up to its `.git` (no process), stats a few named files of the repo
//! every few seconds (no process either) and runs `git --no-optional-locks status --porcelain=v2 --branch -uno` only when
//! one changed, when asked (an agent's turn ended) or when a folder is new. Repos are read once however many sessions
//! sit in them. With a pull request tick on, one `gh api graphql` call every [`GH_POLL`] asks GitHub about every branch
//! of a github.com remote at once, and once more soon after a push is seen. Flare never holds the token: `gh` does.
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
    Backoff, GhError, LocalGit, PrInfo, PrKey, github_repo, graphql_query, parse_graphql,
    parse_status_v2, remote_url,
};

/// How often the repo files are statted.
pub const STAT_EVERY: Duration = Duration::from_secs(3);
/// The longest a `git status` may take before it is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest the GitHub call may take before it is killed.
const GH_TIMEOUT: Duration = Duration::from_secs(30);
/// After a push is seen, GitHub is asked this soon (its PR may have just been opened or merged).
const AFTER_PUSH: Duration = Duration::from_secs(20);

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

/// Runs a program. The real one spawns; the tests' one answers from a table.
pub trait Runner: Send + Sync {
    fn run(&self, prog: &str, args: &[String], cwd: Option<&Path>, timeout: Duration) -> RunOut;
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
        // macOS: found in the login shell's PATH or Homebrew, never Apple's git shim without the tools (rules 1913,
        // 1914), and run with that PATH.
        #[cfg(target_os = "macos")]
        let (prog, path) = match macos::program(prog) {
            Some(found) => (found, std::env::join_paths(macos::path()).ok()),
            None => return RunOut::Missing,
        };
        #[cfg(not(target_os = "macos"))]
        let (prog, path) = (PathBuf::from(prog), None);
        Self::run_at(&prog, args, cwd, timeout, path)
    }
}

/// How long the output of a program that ended is waited for before what it left behind is ended (macOS).
#[cfg(target_os = "macos")]
const READ_GRACE: Duration = Duration::from_secs(2);

impl ProcRunner {
    /// Runs `prog` as it is named, with `path` as its PATH when given.
    fn run_at(
        prog: &Path,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        path: Option<std::ffi::OsString>,
    ) -> RunOut {
        use std::io::Read;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(prog); // sync-ok: the git marks worker, never the UI thread
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1");
        if let Some(d) = cwd {
            cmd.current_dir(d);
        }
        if let Some(p) = path {
            cmd.env("PATH", p);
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RunOut::Missing,
            Err(e) => return RunOut::Failed(e.to_string()),
        };
        // Git for Windows' `git.exe` is a launcher that starts the real one: a kill-on-close job ends the whole tree
        // when it is dropped (at a timeout, before the pipes are read, or when this call returns), so a hung program
        // never outlives its timeout.
        #[cfg(windows)]
        let mut tree = flare_proc::job::guard_child(&child).ok();
        // Both pipes drain on threads of their own, so a chatty program never blocks on a full pipe.
        // Each reader hands its text over a channel, so a read that never ends can be given up on (macOS below).
        let drain = |r: Option<Box<dyn Read + Send>>| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut s = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut s);
                }
                let _ = tx.send(String::from_utf8_lossy(&s).into_owned());
            });
            rx
        };
        let out = drain(
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
        );
        let err = drain(
            child
                .stderr
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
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
        // macOS (audit 2026-12-23): a program that ended on its own can leave something in its group holding the
        // pipes (a login shell's `agent &` from the profile), and the reads would wait for it for good. After
        // READ_GRACE the group is killed; a leftover that left the group too is given up on (timed out).
        #[cfg(target_os = "macos")]
        let read = |rx: &std::sync::mpsc::Receiver<String>| {
            use std::sync::mpsc::RecvTimeoutError;
            match rx.recv_timeout(READ_GRACE) {
                // sync-ok: the git marks worker, bounded by READ_GRACE
                Ok(s) => Some(s),
                Err(RecvTimeoutError::Disconnected) => Some(String::new()),
                Err(RecvTimeoutError::Timeout) => {
                    flare_proc::signal_group(child.id(), flare_proc::Signal::Kill);
                    rx.recv_timeout(READ_GRACE).ok() // sync-ok: the git marks worker, bounded by READ_GRACE
                }
            }
        };
        #[cfg(not(target_os = "macos"))]
        let read = |rx: &std::sync::mpsc::Receiver<String>| Some(rx.recv().unwrap_or_default()); // sync-ok: the git marks worker
        let (Some(out), Some(err)) = (read(&out), read(&err)) else {
            return RunOut::TimedOut;
        };
        match status {
            None => RunOut::TimedOut,
            Some(s) if s.success() => RunOut::Ok(out),
            Some(_) => RunOut::Failed(failed_text(out, err)),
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

/// Where a repo keeps its files: the work tree's top, its git dir (a worktree's own), and the common dir (refs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoDirs {
    pub top: PathBuf,
    pub git_dir: PathBuf,
    pub common: PathBuf,
}

/// The repo a folder sits in, found by walking up to a `.git` folder or a worktree's `.git` file. No process.
pub fn find_repo(folder: &Path) -> Option<RepoDirs> {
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
        if !git_dir.join("HEAD").is_file() {
            return None;
        }
        // sync-ok: the git marks worker
        let common = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|c| {
                let p = PathBuf::from(c.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            })
            .unwrap_or_else(|| git_dir.clone());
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
    !f.is_empty() && !f.starts_with("\\\\") && !f.starts_with("//")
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
}

/// Every folder the worker knows, by the folder as the UI named it.
pub type Snapshot = HashMap<String, FolderGit>;

/// What the UI wants read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Want {
    pub folders: BTreeSet<String>,
    /// Ask GitHub (a pull request tick is on).
    pub github: bool,
}

enum Cmd {
    Want(Want),
    /// An agent's turn ended: read every repo again now.
    Nudge,
}

/// The worker's handle. Dropping it ends the thread at its next wake.
pub struct GitWatch {
    tx: Sender<Cmd>,
}

impl GitWatch {
    /// Starts the worker. `post` hands each new snapshot to the UI thread.
    pub fn start(
        runner: Arc<dyn Runner>,
        post: Arc<dyn Fn(Snapshot) + Send + Sync>,
    ) -> Option<Self> {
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
}

struct RepoState {
    dirs: RepoDirs,
    sig: Option<Sig>,
    local: Option<LocalGit>,
    /// The GitHub repo of the branch's remote, read from the config.
    pr_key: Option<PrKey>,
}

struct Worker {
    runner: Arc<dyn Runner>,
    post: Arc<dyn Fn(Snapshot) + Send + Sync>,
    want: Want,
    /// Folder to its repo's top (`None`: not in a repo).
    folder_repo: HashMap<String, Option<PathBuf>>,
    repos: HashMap<PathBuf, RepoState>,
    prs: HashMap<PrKey, Option<PrInfo>>,
    gh_next: Option<Instant>,
    backoff: Backoff,
    sent: Option<Snapshot>,
    dirty: bool,
    /// BLOCKING: whether a folder is on a local volume (macOS `statfs`; always yes elsewhere, where UNC paths are
    /// turned away by [`local_folder`]).
    on_local_volume: fn(&Path) -> bool,
}

#[cfg(target_os = "macos")]
const ON_LOCAL_VOLUME: fn(&Path) -> bool = macos::on_local_volume;
#[cfg(not(target_os = "macos"))]
const ON_LOCAL_VOLUME: fn(&Path) -> bool = |_| true;

impl Worker {
    fn new(runner: Arc<dyn Runner>, post: Arc<dyn Fn(Snapshot) + Send + Sync>) -> Self {
        Self {
            runner,
            post,
            want: Want::default(),
            folder_repo: HashMap::new(),
            repos: HashMap::new(),
            prs: HashMap::new(),
            gh_next: None,
            backoff: Backoff::default(),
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
                Ok(Cmd::Want(w)) => self.set_want(w),
                Ok(Cmd::Nudge) => self.dirty = true,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Take every waiting message before working, so a burst of changes is one pass.
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Want(w) => self.set_want(w),
                    Cmd::Nudge => self.dirty = true,
                }
            }
            self.pass(Instant::now());
        }
    }

    fn set_want(&mut self, w: Want) {
        if w.github && !self.want.github {
            self.gh_next = Some(Instant::now());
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
                    .and_then(find_repo);
                let top = dirs.as_ref().map(|d| d.top.clone());
                if let Some(d) = dirs {
                    self.repos.entry(d.top.clone()).or_insert(RepoState {
                        dirs: d,
                        sig: None,
                        local: None,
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
            let sig = signature(&stat_paths(&st.dirs, st.local.as_ref()));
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
            let local = match self
                .runner
                .run("git", &args, Some(&st.dirs.top), GIT_TIMEOUT)
            {
                RunOut::Ok(out) => parse_status_v2(&out),
                _ => None,
            };
            let was_ahead = st.local.as_ref().is_some_and(|l| l.counted && l.ahead > 0);
            let now_even = local.as_ref().is_some_and(|l| l.counted && l.ahead == 0);
            pushed |= was_ahead && now_even;
            st.pr_key = local.as_ref().and_then(|l| pr_key(&st.dirs, l));
            st.local = local;
            // Taken after the read, so the upstream's ref is in it.
            st.sig = Some(signature(&stat_paths(&st.dirs, st.local.as_ref())));
        }
        if pushed && self.want.github {
            let soon = now + AFTER_PUSH;
            self.gh_next = Some(self.gh_next.map_or(soon, |n| n.min(soon)));
        }
        if self.want.github && self.gh_next.is_none_or(|n| now >= n) {
            self.ask_github();
            self.gh_next = Some(now + self.backoff.delay());
        }
        self.publish();
    }

    fn ask_github(&mut self) {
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
        let (query, vars) = graphql_query(&keys);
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
        let text = match self.runner.run("gh", &args, None, GH_TIMEOUT) {
            RunOut::Ok(t) => t,
            // A GraphQL error (a repo not found among others) still answers for the rest.
            RunOut::Failed(t) if t.trim_start().starts_with('{') => t,
            RunOut::Missing => {
                self.backoff.unavailable();
                self.prs.clear();
                return;
            }
            RunOut::Failed(t) => {
                if t.contains("gh auth login") || t.contains("not logged") {
                    self.backoff.unavailable();
                    self.prs.clear();
                } else {
                    self.backoff.failed();
                }
                return;
            }
            RunOut::TimedOut => {
                self.backoff.failed();
                return;
            }
        };
        match parse_graphql(&text, keys.len()) {
            Ok(prs) => {
                self.backoff.ok();
                self.prs = keys.into_iter().zip(prs).collect();
            }
            Err(GhError::RateLimited | GhError::Bad) => self.backoff.failed(),
        }
    }

    fn publish(&mut self) {
        let snap: Snapshot = self
            .folder_repo
            .iter()
            .filter_map(|(f, top)| {
                let st = self.repos.get(top.as_ref()?)?;
                let pr = st
                    .pr_key
                    .as_ref()
                    .filter(|_| self.want.github)
                    .and_then(|k| self.prs.get(k).copied().flatten());
                Some((
                    f.clone(),
                    FolderGit {
                        local: st.local.clone(),
                        pr,
                    },
                ))
            })
            .collect();
        if self.sent.as_ref() != Some(&snap) {
            (self.post)(snap.clone());
            self.sent = Some(snap);
        }
    }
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
    }

    impl Runner for Fake {
        fn run(&self, prog: &str, args: &[String], _: Option<&Path>, _: Duration) -> RunOut {
            self.calls.lock().unwrap().push(prog.to_string());
            // One line each: nothing reaches a program that could be read as a second argument.
            assert!(!args.iter().any(|a| a.contains('\n')), "{args:?}");
            match prog {
                "git" => RunOut::Ok(self.git.lock().unwrap().clone()),
                _ => self.gh.lock().unwrap().clone().unwrap_or(RunOut::Missing),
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
            Arc::new(move |s| g.lock().unwrap().push(s)),
        );
        let here = env!("CARGO_MANIFEST_DIR").to_string();
        w.set_want(Want {
            folders: [here.clone()].into(),
            github: true,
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
        let d = find_repo(&wt.join("src")).unwrap();
        assert_eq!(d.top, wt);
        assert!(d.git_dir.ends_with("worktrees/wt"));
        assert_eq!(
            std::fs::canonicalize(&d.common).unwrap(),
            std::fs::canonicalize(t.path().join("main/.git")).unwrap()
        );
        assert_eq!(
            find_repo(&t.path().join("main")).unwrap().top,
            t.path().join("main")
        );
    }

    #[test]
    fn a_folder_outside_any_repo_has_none() {
        let t = tempfile::tempdir().unwrap();
        // The temp folder may itself sit in a repo on some machines: only a match inside it counts.
        if let Some(d) = find_repo(t.path()) {
            assert!(!d.top.starts_with(t.path()));
        }
    }

    #[test]
    fn unc_and_verbatim_paths_are_skipped() {
        assert!(!local_folder("\\\\server\\share\\x"));
        assert!(!local_folder("\\\\?\\C:\\x"));
        assert!(!local_folder("//server/share"));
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
            Worker::new(runner, Arc::new(move |s| g.lock().unwrap().push(s))),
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
        });
        w.pass(Instant::now());
        // The temp folder may sit in a repo on some machines: only then can git have run.
        let outside = find_repo(&plain).is_none();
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
            r#"{"data":{"p0":{"pullRequests":{"nodes":[{"number":386,"state":"OPEN","isDraft":false,"isCrossRepository":false,"commits":{"nodes":[]}}]}}}}"#.into(),
        ));
        let (mut w, got) = worker(&fake);
        let a = main.display().to_string();
        w.set_want(Want {
            folders: [a.clone()].into(),
            github: true,
        });
        let now = Instant::now();
        w.pass(now);
        let snap = got.lock().unwrap().last().cloned().unwrap();
        assert_eq!(snap[&a].pr.map(|p| p.number), Some(386));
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
        assert_eq!(w.sent.as_ref().unwrap()[&a].pr.map(|p| p.number), Some(386));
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
        });
        w.pass(Instant::now());
        let snap = got.lock().unwrap().last().cloned().unwrap();
        assert_eq!(snap[&a].pr, None);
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

    #[test]
    fn the_pr_key_follows_the_upstream_or_falls_back_to_origin() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(t.path(), false);
        let d = find_repo(&main).unwrap();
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
