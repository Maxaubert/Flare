//! Git worktree tabs, the working part: every git run and every look at the disk. All of it blocks, so it runs on a
//! named thread of its own ([`start`]), never on the UI thread and never on the git marks worker. [`git`] is the only
//! way to start git here: it starts no hook, asks nothing, fetches nothing and never forces. What it learns goes to the
//! pure rules in [`crate::trees`]. An answer that is late, cut or not understood is `None` or an error, never a good
//! one, so a removal is refused when anything is not known.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use flare_ctl::text::clean_text;

use crate::git_watch::{ON_LOCAL_VOLUME, RepoDirs, RunOut, Runner, find_repo, local_folder};
use crate::remote_files::is_reparse;
use crate::trees::{
    Base, Checked, Facts, Place, Refusal, State, TreeRecord, Walk, branch_clash, clash_words,
    free_folder, is_inside, parse_list, parse_state, refusal, segment_label, short_ref,
};

/// The longest a small read may take.
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest a whole `git status` may take: it looks at every file, new ones too.
const STATUS_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest git may take to write a new worktree.
const ADD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The longest git may take to delete one.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The longest the walk before a removal may take. Past it the removal is refused.
const WALK_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// The hooks that a new worktree, a removed one or a status can start. `core.hooksPath` keeps out the files in a hooks
/// folder but not the hooks set in git's config, so each event is switched off as well (checked with git 2.55).
const HOOK_EVENTS: [&str; 3] = [
    "post-checkout",
    "reference-transaction",
    "post-index-change",
];

/// Git's own words are cut after this many letters.
const SAID_MAX: usize = 200;

const NO_GIT: &str = "Git is not installed.";
const OLD_GIT: &str = "Git 2.36 or newer is needed for worktrees.";
const TOO_LONG: &str = "Git took too long and was stopped.";
const NOT_LOCAL: &str = "Worktrees work only in a folder on this computer.";
const NO_REPO: &str = "This folder is not in a git repository.";
const NOT_ORDINARY: &str = "Not supported for a bare repository or a submodule.";
const NO_COMMITS: &str = "This repository has no commits yet.";
const BAD_LIST: &str = "The list of worktrees could not be read.";
const BAD_NAME: &str = "A folder name here could not be read.";

/// What the workers and the Settings page tell the UI thread. An answer for the sheet carries the sheet's `seq`, one
/// for the list its `run`, so an old one can be dropped.
#[derive(Clone, Debug)]
pub enum TreesMsg {
    /// What the new worktree sheet starts with, or why there can be none.
    Facts {
        seq: u64,
        facts: Result<Box<Facts>, String>,
    },
    /// The new worktree's folder, or why there is none.
    Made {
        seq: u64,
        made: Result<PathBuf, String>,
    },
    /// Every repository that has a linked worktree. `trouble` is the first thing that went wrong.
    Listed {
        run: u64,
        repos: Vec<RepoList>,
        trouble: Option<String>,
    },
    /// More about one worktree of the list, named as its [`TreeRecord::path`].
    Row {
        run: u64,
        path: String,
        news: RowNews,
    },
    /// A worktree as it is now, for the question or for the look after the yes.
    Checked {
        seq: u64,
        checked: Result<Box<Checked>, String>,
    },
    Removed {
        seq: u64,
        removed: Result<Removed, String>,
    },
    /// The list is on the screen, or no longer.
    Page(bool),
    /// Remove was pressed on this worktree's row.
    Press(String),
}

/// A repository in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoList {
    pub repo: String,
    pub main: PathBuf,
    /// The linked worktrees. The main checkout is not among them.
    pub trees: Vec<TreeRecord>,
}

/// What a list row learns after it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowNews {
    /// Everything but the walk and the open tabs, which stay `None`, and when the worktree was last used.
    State {
        checked: Box<Checked>,
        used: Option<SystemTime>,
    },
    Walked(Walk),
}

/// A worktree that git has removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removed {
    /// Its folder is still there with some files in it. Flare does not delete it.
    pub left: bool,
}

/// Stops a job when a newer one took its place: the job goes on only while `live` still holds its number.
#[derive(Clone, Debug)]
pub struct Cancel {
    pub live: Arc<AtomicU64>,
    pub run: u64,
}

impl Cancel {
    /// For a job that nothing stops.
    fn never() -> Self {
        Self {
            live: Arc::new(AtomicU64::new(0)),
            run: 0,
        }
    }

    fn stopped(&self) -> bool {
        self.live.load(Ordering::SeqCst) != self.run
    }
}

/// Runs one job on a thread of its own. False when the thread could not be started: the job then never answers.
pub fn start(name: &str, job: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(job)
        .map_err(|e| log::warn!("could not start the worktree worker: {e}"))
        .is_ok()
}

// ---- git ----

/// BLOCKING. The one way to start git for worktrees, in `at`. `common` is the git folder all worktrees share: its
/// `HEAD` is a file, so git looks for hooks below something that is no folder and finds none.
fn git(runner: &dyn Runner, at: &Path, common: &Path, args: &[&str], timeout: Duration) -> RunOut {
    let Some(no_hooks) = common.join("HEAD").to_str().map(str::to_string) else {
        return RunOut::Failed(BAD_NAME.into());
    };
    let mut all = vec![
        "-c".to_string(),
        "core.fsmonitor=false".to_string(),
        "-c".to_string(),
        format!("core.hooksPath={no_hooks}"),
    ];
    for event in HOOK_EVENTS {
        all.push("-c".into());
        all.push(format!("hook.{event}.enabled=false"));
    }
    all.push("--no-optional-locks".into());
    all.extend(args.iter().map(ToString::to_string));
    runner.run("git", &all, Some(at), timeout)
}

/// A line of what git said that is an error, without its `fatal:`.
fn error_line(line: &str) -> Option<&str> {
    line.strip_prefix("fatal: ")
        .or_else(|| line.strip_prefix("error: "))
}

/// Git's own error as one plain sentence: the line that names it, else the last line.
fn said(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines().rev().find_map(error_line).or(lines().next_back());
    match clean_text(line.unwrap_or_default(), SAID_MAX).trim_end_matches([';', '.']) {
        "" => "Git failed and did not say why.".into(),
        words => format!("{words}."),
    }
}

/// The answer of a run that must work, or why there is none.
fn answer(out: RunOut) -> Result<String, String> {
    match out {
        RunOut::Ok(text) => Ok(text),
        RunOut::Failed(text) => Err(said(&text)),
        RunOut::Missing => Err(NO_GIT.into()),
        RunOut::TimedOut => Err(TOO_LONG.into()),
    }
}

/// The answer of a quiet question, where failing without an error means no.
fn maybe(out: RunOut) -> Result<Option<String>, String> {
    match out {
        RunOut::Failed(text) if !text.lines().any(|l| error_line(l.trim()).is_some()) => Ok(None),
        out => answer(out).map(Some),
    }
}

fn read_list(runner: &dyn Runner, at: &Path, common: &Path) -> Result<Vec<TreeRecord>, String> {
    let args = ["worktree", "list", "--porcelain", "-z"];
    match git(runner, at, common, &args, READ_TIMEOUT) {
        // A git without `-z` here prints how the command is used.
        RunOut::Failed(text) if text.contains("git worktree list") => Err(OLD_GIT.into()),
        out => parse_list(&answer(out)?).ok_or_else(|| BAD_LIST.into()),
    }
}

/// The local and the remote branches, without `refs/heads/` and `refs/remotes/`.
fn read_branches(
    runner: &dyn Runner,
    at: &Path,
    common: &Path,
) -> Result<(Vec<String>, Vec<String>), String> {
    let args = [
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ];
    let out = answer(git(runner, at, common, &args, READ_TIMEOUT))?;
    let below = |lead: &str| -> Vec<String> {
        out.lines()
            .filter_map(|l| l.trim_end().strip_prefix(lead))
            .map(str::to_string)
            .collect()
    };
    let mut remotes = below("refs/remotes/");
    // The remote's default branch by another name.
    remotes.retain(|r| !r.ends_with("/HEAD"));
    Ok((below("refs/heads/"), remotes))
}

/// The commit a ref is at. `None` when there is none.
fn commit_of(
    runner: &dyn Runner,
    at: &Path,
    common: &Path,
    rev: &str,
) -> Result<Option<String>, String> {
    let commit = format!("{rev}^{{commit}}");
    let args = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        commit.as_str(),
    ];
    let out = maybe(git(runner, at, common, &args, READ_TIMEOUT))?;
    Ok(out
        .map(|o| o.trim().to_string())
        .filter(|id| !id.is_empty()))
}

/// The branch a symbolic ref names.
fn symbolic(
    runner: &dyn Runner,
    at: &Path,
    common: &Path,
    name: &str,
) -> Result<Option<String>, String> {
    let args = ["symbolic-ref", "--quiet", name];
    let out = maybe(git(runner, at, common, &args, READ_TIMEOUT))?;
    Ok(out.map(|o| o.trim().to_string()))
}

// ---- places ----

/// Git's own text of a path as this system writes it.
pub(crate) fn native(text: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(text.replace('/', "\\"))
    } else {
        PathBuf::from(text)
    }
}

/// A folder git may be run in: whole, on a local disk, no network share (the rule of the git marks).
fn local(folder: &str) -> Option<PathBuf> {
    let p = PathBuf::from(folder);
    let here = local_folder(folder) && p.is_absolute() && ON_LOCAL_VOLUME(&p);
    (here && !on_network_drive(&p)).then_some(p)
}

/// Whether a whole path is on a drive letter that stands for a network folder. The git marks do read such a drive; the
/// long reads and the delete of this file stay off it. Anything but a plain drive letter counts as the network.
#[cfg(windows)]
fn on_network_drive(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let Some(Component::Prefix(prefix)) = p.components().next() else {
        return true;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return true;
    };
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: a NUL-terminated wide string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// macOS asks the volume itself ([`ON_LOCAL_VOLUME`]).
#[cfg(not(windows))]
fn on_network_drive(_: &Path) -> bool {
    false
}

fn is_local(p: &Path) -> bool {
    p.to_str().and_then(local).is_some()
}

/// Whether two paths are one place on the disk. `None` when one of them cannot be read.
fn same_place(a: &Path, b: &Path) -> Option<bool> {
    // sync-ok: the worktree worker
    let (a, b) = (std::fs::canonicalize(a).ok()?, std::fs::canonicalize(b));
    Some(a == b.ok()?)
}

fn same_text(a: &str, b: &str) -> bool {
    is_inside(a, b) && is_inside(b, a)
}

/// What is at a path, a link itself and not what it leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Nothing,
    Folder,
    Link,
    Other,
    /// It could not be asked.
    Unknown,
}

fn what_is_at(p: &Path) -> At {
    // sync-ok: the worktree worker
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() || is_reparse(&m) => At::Link,
        Ok(m) if m.is_dir() => At::Folder,
        Ok(_) => At::Other,
        Err(e) if e.kind() == ErrorKind::NotFound => At::Nothing,
        Err(_) => At::Unknown,
    }
}

/// The main checkout, the first record: an ordinary one, whose `.git` is the folder that all worktrees share. `None`
/// for a bare repository, a submodule and a git folder kept elsewhere.
fn main_of(records: &[TreeRecord], common: &Path) -> Option<PathBuf> {
    let first = records.first().filter(|r| !r.bare)?;
    let main = native(&first.path);
    same_place(&main.join(".git"), common)?.then_some(main)
}

fn repo_name(main: &Path) -> String {
    main.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Where a new worktree goes. `.claude/worktrees` in the main checkout when it is there, or when git ignores it; else
/// beside the main checkout. A link is never used: git would write to where it leads.
fn place_of(
    runner: &dyn Runner,
    main: &Path,
    common: &Path,
    records: &[TreeRecord],
) -> Result<Place, String> {
    let claude = main.join(".claude");
    let trees = claude.join("worktrees");
    let inside = match (what_is_at(&claude), what_is_at(&trees)) {
        (At::Folder, At::Folder) => true,
        (At::Folder | At::Nothing, At::Nothing) => {
            let args = ["check-ignore", "-q", "--", ".claude/worktrees/x"];
            maybe(git(runner, main, common, &args, READ_TIMEOUT))?.is_some()
        }
        _ => false,
    };
    let (dir, prefix) = if inside {
        (trees, String::new())
    } else {
        let beside = main
            .parent()
            .ok_or("There is no folder beside this repository.")?;
        (beside.to_path_buf(), format!("{}-", repo_name(main)))
    };
    let mut taken = Vec::new();
    // sync-ok: the worktree worker
    if let Ok(rd) = std::fs::read_dir(&dir) {
        taken.extend(rd.flatten().map(|e| e.file_name()));
    }
    // Git still holds the place of a worktree whose folder is gone, and would refuse it.
    taken.extend(records.iter().map(|r| native(&r.path)).filter_map(|p| {
        let here = same_text(p.parent()?.to_str()?, dir.to_str()?);
        here.then(|| p.file_name().map(ToOwned::to_owned)).flatten()
    }));
    let mut taken: Vec<String> = taken
        .iter()
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    taken.sort();
    taken.dedup();
    Ok(Place { dir, prefix, taken })
}

// ---- a new worktree ----

/// BLOCKING. What the new worktree sheet shows for a folder, or the line that says why it cannot make one.
pub fn facts(runner: &dyn Runner, folder: &str) -> Result<Facts, String> {
    let folder = local(folder).ok_or(NOT_LOCAL)?;
    let dirs = find_repo(&folder, ON_LOCAL_VOLUME).ok_or(NO_REPO)?;
    let records = read_list(runner, &dirs.top, &dirs.common)?;
    let main = main_of(&records, &dirs.common).ok_or(NOT_ORDINARY)?;
    if !is_local(&main) {
        return Err(NOT_LOCAL.into());
    }
    let common = main.join(".git");
    let mut revs: Vec<String> = Vec::new();
    // The default branch as it was at the last fetch, else a local branch of the usual name.
    let origin = symbolic(runner, &main, &common, "refs/remotes/origin/HEAD")?;
    let usual = ["refs/heads/main", "refs/heads/master"].map(str::to_string);
    let named = origin.filter(|r| r.starts_with("refs/remotes/"));
    for rev in named.into_iter().chain(usual) {
        if commit_of(runner, &main, &common, &rev)?.is_some() {
            revs.push(rev);
            break;
        }
    }
    // What this folder is on now, which is not what the main checkout is on.
    let current = match symbolic(runner, &dirs.top, &common, "HEAD")? {
        Some(branch) => commit_of(runner, &dirs.top, &common, &branch)?
            .filter(|_| branch.starts_with("refs/heads/"))
            .map(|_| branch),
        None => commit_of(runner, &dirs.top, &common, "HEAD")?,
    };
    if let Some(rev) = current.filter(|r| !revs.contains(r)) {
        revs.push(rev);
    }
    if revs.is_empty() {
        return Err(NO_COMMITS.into());
    }
    let (branches, remotes) = read_branches(runner, &main, &common)?;
    Ok(Facts {
        folder,
        repo: repo_name(&main),
        bases: revs
            .into_iter()
            .map(|rev| Base {
                label: segment_label(short_ref(&rev)),
                rev,
            })
            .collect(),
        branches,
        remotes,
        place: place_of(runner, &main, &common, &records)?,
        main,
        common,
    })
}

/// BLOCKING. Makes the worktree the sheet showed: `branch` as a new branch from `base` (the [`Base::rev`] of one of the
/// sheet's bases), in the folder [`free_folder`] gave the sheet. Everything is looked at again first. Nothing is
/// cleaned up after a failure; the line names what may be left.
pub fn create(
    runner: &dyn Runner,
    facts: &Facts,
    branch: &str,
    base: &str,
) -> Result<PathBuf, String> {
    let (main, common) = (facts.main.as_path(), facts.common.as_path());
    let path = free_folder(&facts.place, branch);
    let shown = path.display();
    let target = path.to_str().ok_or(BAD_NAME)?;
    if !is_local(main) {
        return Err(NOT_LOCAL.into());
    }
    if what_is_at(&path) != At::Nothing {
        return Err(format!("There is something at {shown} already."));
    }
    if !facts.bases.iter().any(|b| b.rev == base) {
        return Err("This base is not known.".into());
    }
    // Git's own rules for a name. It also turns `@{-1}` into another branch's name, so its answer must be the name.
    let args = ["check-ref-format", "--branch", branch];
    match git(runner, main, common, &args, READ_TIMEOUT) {
        RunOut::Ok(name) if name.trim_end_matches(['\r', '\n']) == branch => {}
        RunOut::Ok(_) | RunOut::Failed(_) => {
            return Err("Git does not allow this branch name.".into());
        }
        out => return answer(out).map(|_| path.clone()),
    }
    let (branches, _) = read_branches(runner, main, common)?;
    if let Some(other) = branch_clash(branch, &branches) {
        return Err(clash_words(branch, other));
    }
    let records = read_list(runner, main, common)?;
    if records.iter().any(|r| same_text(&r.path, target)) {
        return Err(format!("Git still has a worktree at {shown}."));
    }
    // A link may have come since the sheet looked.
    let place = place_of(runner, main, common, &records)?;
    if (&place.dir, &place.prefix) != (&facts.place.dir, &facts.place.prefix) {
        return Err("The place for new worktrees has changed. Open this again.".into());
    }
    let args = [
        "worktree",
        "add",
        "--no-track",
        "-b",
        branch,
        "--",
        target,
        base,
    ];
    if let Err(mut words) = answer(git(runner, main, common, &args, ADD_TIMEOUT)) {
        // Git makes the branch first and keeps it when the rest fails.
        if read_branches(runner, main, common).is_ok_and(|(b, _)| b.iter().any(|b| b == branch)) {
            words.push_str(" The new branch was made and is still there.");
        }
        if what_is_at(&path) != At::Nothing {
            words.push_str(&format!(" Some files may be in {shown}."));
        }
        return Err(words);
    }
    let made = find_repo(&path, ON_LOCAL_VOLUME).filter(|d| d.top == path);
    if made.and_then(|d| same_place(&d.common, common)) != Some(true) {
        return Err(format!("Git made no worktree in {shown}."));
    }
    Ok(path)
}

// ---- what is in a worktree ----

/// BLOCKING. The places of a worktree: everything in [`Checked`] but `open_here`, `state` and `walk`. The second
/// answer is its git folder, there when the worktree belongs to this repository.
fn look(main: &Path, common: &Path, record: &TreeRecord) -> (Checked, Option<RepoDirs>) {
    let mut c = Checked {
        record: Some(record.clone()),
        ..Checked::default()
    };
    let path = native(&record.path);
    if !is_local(&path) {
        return (c, None);
    }
    let at = what_is_at(&path);
    (c.exists, c.is_link) = match at {
        At::Nothing => (Some(false), None),
        At::Unknown => (None, None),
        at => (Some(true), Some(at == At::Link)),
    };
    if at != At::Folder {
        return (c, None);
    }
    c.is_main = same_place(&path, main);
    let dirs = find_repo(&path, ON_LOCAL_VOLUME).filter(|d| d.top == path);
    c.right_repo = match &dirs {
        Some(d) => points_back(d, common),
        None => Some(false),
    };
    let dirs = dirs.filter(|_| c.right_repo == Some(true));
    (c, dirs)
}

/// Whether a worktree is this repository's and its git folder names it back. A folder that was copied or moved has a
/// `.git` file that belongs to another place.
fn points_back(d: &RepoDirs, common: &Path) -> Option<bool> {
    if !same_place(&d.common, common)? {
        return Some(false);
    }
    if d.git_dir == d.common {
        // The main checkout, which has no such file.
        return Some(true);
    }
    // sync-ok: the worktree worker
    let back = std::fs::read_to_string(d.git_dir.join("gitdir")).ok()?;
    same_place(
        &d.git_dir.join(back.trim_end_matches(['\r', '\n'])),
        &d.top.join(".git"),
    )
}

/// BLOCKING. What is not saved in a worktree. `None` when git's answer is late, cut or not understood; a part that
/// could not be read is `None` in it.
fn state_of(runner: &dyn Runner, record: &TreeRecord, d: &RepoDirs) -> Option<State> {
    let args = [
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=all",
        "--ignored=matching",
        "--ignore-submodules=none",
    ];
    let out = git(runner, &d.top, &d.common, &args, STATUS_TIMEOUT);
    let mut s = parse_state(&answer(out).ok()?)?;
    s.only_here = only_here(runner, record, d);
    s.under_way = under_way(&d.git_dir);
    s.hidden = hidden(runner, d);
    Some(s)
}

/// How many files the status says nothing about because they are marked so. One with `--skip-worktree` counts only when
/// it is on the disk: a sparse checkout marks all that it leaves out.
fn hidden(runner: &dyn Runner, d: &RepoDirs) -> Option<usize> {
    let args = ["ls-files", "-v", "-z"];
    let out = answer(git(runner, &d.top, &d.common, &args, STATUS_TIMEOUT)).ok()?;
    if out.is_empty() {
        return Some(0);
    }
    let mut n = 0;
    for entry in out.strip_suffix('\0')?.split('\0') {
        let (tag, path) = entry.split_once(' ')?;
        match tag {
            // A lower-case letter is `--assume-unchanged`.
            "h" | "s" | "m" | "r" | "c" | "k" => n += 1,
            // A name that is not UTF-8 cannot be looked for.
            "S" if path.contains('\u{FFFD}') => return None,
            "S" if what_is_at(&d.top.join(path)) != At::Nothing => n += 1,
            "S" | "H" | "M" | "R" | "C" | "K" => {}
            _ => return None,
        }
    }
    Some(n)
}

/// How many commits are on no other local branch and on no remote one. Tags do not count.
fn only_here(runner: &dyn Runner, record: &TreeRecord, d: &RepoDirs) -> Option<u64> {
    // The short name: `--exclude` before `--branches` is matched without `refs/heads/`, and with it the branch would
    // hide its own commits.
    let own = match &record.branch {
        Some(b) => Some(format!("--exclude={}", b.strip_prefix("refs/heads/")?)),
        None if record.detached => None,
        None => return None,
    };
    let mut args = vec!["rev-list", "--count", "HEAD", "--not"];
    args.extend(own.as_deref());
    args.extend(["--branches", "--remotes"]);
    let out = git(runner, &d.top, &d.common, &args, READ_TIMEOUT);
    answer(out).ok()?.trim().parse().ok()
}

/// Whether a merge, rebase, cherry-pick, revert or bisect is not finished, from the files git keeps while it runs.
fn under_way(git_dir: &Path) -> Option<bool> {
    const FILES: [&str; 7] = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ];
    if what_is_at(git_dir) != At::Folder {
        return None;
    }
    let mut known = true;
    for f in FILES {
        match what_is_at(&git_dir.join(f)) {
            At::Nothing => {}
            At::Unknown => known = false,
            _ => return Some(true),
        }
    }
    known.then_some(false)
}

/// When a worktree was last used: the newest change of its HEAD, its index and its HEAD log.
fn last_use(git_dir: &Path) -> Option<SystemTime> {
    ["HEAD", "index", "logs/HEAD"]
        .iter()
        .filter_map(|f| {
            // sync-ok: the worktree worker
            std::fs::metadata(git_dir.join(f)).ok()?.modified().ok()
        })
        .max()
}

/// BLOCKING. A worktree's size and what git's delete could reach. No link or junction is entered.
fn walk(root: &Path, limit: Duration, cancel: &Cancel) -> Walk {
    let start = Instant::now();
    let mut w = Walk::default();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        if cancel.stopped() || start.elapsed() >= limit {
            w.unreadable = true;
            return w;
        }
        // sync-ok: the worktree worker
        let Ok(entries) = std::fs::read_dir(&dir) else {
            w.unreadable = true;
            continue;
        };
        for e in entries {
            // The entry's own metadata: a link is never followed for it.
            let Some((e, m)) = e.ok().and_then(|e| e.metadata().ok().map(|m| (e, m))) else {
                w.unreadable = true;
                continue;
            };
            // The worktree's own `.git` file is in the root itself.
            if e.file_name().eq_ignore_ascii_case(".git") && dir != root {
                w.repo_inside = true;
            }
            if m.file_type().is_symlink() || is_reparse(&m) {
                w.links_out |= folder_link_leads_out(&dir, &e.path(), &m, root);
            } else if m.is_dir() {
                todo.push(e.path());
            } else {
                w.bytes += m.len();
            }
        }
    }
    w
}

/// Whether a link is one to a folder outside the worktree. Windows only: git may go through a junction when it deletes,
/// while elsewhere it deletes the link itself. A link that cannot be read counts as one that leads out.
#[cfg(windows)]
fn folder_link_leads_out(dir: &Path, link: &Path, m: &std::fs::Metadata, root: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    if m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return false;
    }
    // sync-ok: the worktree worker
    let target = std::fs::read_link(link).ok();
    match (dir.to_str(), target.as_deref().and_then(Path::to_str)) {
        (Some(dir), Some(target)) => root
            .to_str()
            .is_none_or(|r| crate::trees::link_leads_out(dir, target, r)),
        _ => true,
    }
}

#[cfg(not(windows))]
fn folder_link_leads_out(_: &Path, _: &Path, _: &std::fs::Metadata, _: &Path) -> bool {
    false
}

// ---- the list ----

/// BLOCKING. The worktrees of the repositories these folders are in: first the rows, then each row's state, then the
/// sizes, which take the longest. Stops soon after `cancel` says so.
pub fn list(
    runner: &dyn Runner,
    folders: &[String],
    cancel: &Cancel,
    emit: &(dyn Fn(TreesMsg) + Send + Sync),
) {
    let run = cancel.run;
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut repos: Vec<RepoList> = Vec::new();
    let mut trouble = None;
    for f in folders {
        if cancel.stopped() {
            return;
        }
        let Some(dirs) = local(f).and_then(|f| find_repo(&f, ON_LOCAL_VOLUME)) else {
            continue;
        };
        // sync-ok: the worktree worker
        let Ok(real) = std::fs::canonicalize(&dirs.common) else {
            continue;
        };
        if seen.contains(&real) {
            continue;
        }
        seen.push(real);
        let records = match read_list(runner, &dirs.top, &dirs.common) {
            Ok(r) => r,
            Err(why) => {
                trouble.get_or_insert(why);
                continue;
            }
        };
        let main = main_of(&records, &dirs.common).filter(|m| is_local(m));
        if let Some(main) = main
            && records.len() > 1
        {
            repos.push(RepoList {
                repo: repo_name(&main),
                main,
                trees: records[1..].to_vec(),
            });
        }
    }
    if cancel.stopped() {
        return;
    }
    emit(TreesMsg::Listed {
        run,
        repos: repos.clone(),
        trouble,
    });
    let mut to_walk = Vec::new();
    for repo in &repos {
        let common = repo.main.join(".git");
        for record in &repo.trees {
            if cancel.stopped() {
                return;
            }
            let (mut checked, dirs) = look(&repo.main, &common, record);
            let mut used = None;
            if let Some(d) = dirs {
                checked.state = state_of(runner, record, &d);
                used = last_use(&d.git_dir);
                to_walk.push((record.path.clone(), d.top));
            }
            emit(TreesMsg::Row {
                run,
                path: record.path.clone(),
                news: RowNews::State {
                    checked: Box::new(checked),
                    used,
                },
            });
        }
    }
    for (path, top) in to_walk {
        let walked = walk(&top, Duration::MAX, cancel);
        if cancel.stopped() {
            return;
        }
        emit(TreesMsg::Row {
            run,
            path,
            news: RowNews::Walked(walked),
        });
    }
}

// ---- a removal ----

/// BLOCKING. Everything about one worktree, read now: a fresh list, its places, its files and its commits. `path` is
/// its [`TreeRecord::path`]; `open` are the folders of the tabs, agents and hidden sessions on this computer. The slow
/// reads are left out once there is a reason not to remove it.
pub fn check(
    runner: &dyn Runner,
    main: &Path,
    path: &str,
    open: &[String],
) -> Result<Checked, String> {
    if !is_local(main) {
        return Err(NOT_LOCAL.into());
    }
    let common = main.join(".git");
    let records = read_list(runner, main, &common)?;
    main_of(&records, &common).ok_or(NOT_ORDINARY)?;
    let at = records
        .iter()
        .position(|r| r.path == path)
        .or_else(|| records.iter().position(|r| same_text(&r.path, path)));
    let Some(at) = at else {
        return Ok(Checked::default());
    };
    let record = &records[at];
    let (mut c, dirs) = look(main, &common, record);
    if at == 0 {
        c.is_main = Some(true);
    }
    c.open_here = open_in(open, &record.path);
    let Some(d) = dirs.filter(|_| refusal(&c) == Some(Refusal::NotRead)) else {
        return Ok(c);
    };
    c.state = state_of(runner, record, &d);
    if refusal(&c) == Some(Refusal::NotRead) {
        c.walk = Some(walk(&d.top, WALK_TIMEOUT, &Cancel::never()));
    }
    Ok(c)
}

/// Whether one of the folders is the worktree or below it, by the text and by the real place (a tab may have come there
/// through a link). `None` when that cannot be said.
fn open_in(open: &[String], path: &str) -> Option<bool> {
    if open.iter().any(|f| is_inside(f, path)) {
        return Some(true);
    }
    // sync-ok: the worktree worker
    let real = std::fs::canonicalize(native(path)).ok()?;
    let real = real.to_str()?;
    for f in open.iter().filter_map(|f| local(f)) {
        // sync-ok: the worktree worker
        match std::fs::canonicalize(&f) {
            Ok(f) if is_inside(f.to_str()?, real) => return Some(true),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(false)
}

/// BLOCKING. Lets git remove a worktree, never by force. It takes what [`check`] just read and refuses anything but a
/// clean answer, so no removal can go round the check. `release` ends Flare's own spare shells in the folder first.
/// Flare deletes nothing itself: what git leaves behind stays.
pub fn remove(
    runner: &dyn Runner,
    main: &Path,
    checked: &Checked,
    release: &dyn Fn(&str),
) -> Result<Removed, String> {
    if let Some(why) = refusal(checked) {
        return Err(why.words());
    }
    let record = checked.record.as_ref().ok_or(BAD_LIST)?;
    let path = native(&record.path);
    let common = main.join(".git");
    release(&record.path);
    let args = ["worktree", "remove", "--", record.path.as_str()];
    let out = git(runner, main, &common, &args, REMOVE_TIMEOUT);
    let late = out == RunOut::TimedOut;
    let left = || what_is_at(&path) != At::Nothing;
    let Err(words) = answer(out) else {
        // Git can answer that all went well and still leave a folder behind.
        return Ok(Removed { left: left() });
    };
    if late {
        return Err(format!(
            "{words} Some files in {} may be gone.",
            path.display()
        ));
    }
    // When a file could not be deleted, git still forgets the worktree: what is left is only a folder.
    match read_list(runner, main, &common) {
        Ok(l) if !l.iter().any(|r| r.path == record.path) => Ok(Removed { left: left() }),
        _ => Err(words),
    }
}

#[cfg(test)]
#[path = "trees_work_tests.rs"]
pub(crate) mod tests;
