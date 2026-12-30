//! The git side of the Changes view: what changed in a tab's folder, whoever changed it. "Not committed" is the work
//! tree against the last commit; "This branch" is the work tree against where the branch left the default branch, as
//! known here (Flare never fetches). A read gives the list of files with their counts, or one file's diff as rows.
//!
//! Read only, and git runs nothing for the repo it reads: no hook, no file watcher, no external diff or text conversion,
//! and no filter that the repo's own config names ([`base_args`]). The index is never written: that would run a hook and
//! take the lock an agent's `git add` needs. A path comes after `--` and is never a pattern. New files are read by Flare
//! itself. Every call has a time and a size limit, and a binary or very large file is only named. What comes back is the
//! file's own text: [`shown_text`] makes it safe to draw.
//!
//! BLOCKING: [`read_list`] and [`read_file`] run on a worker, never on the UI thread (rule 34). The program runner is
//! the git marks' own (`git_watch`, rules 1911 to 1915).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flare_convo::view::{FileDiff, LINE_CHARS, MAX_ROWS, RowKind, push, row};
use flare_ctl::text::invisible;

use crate::git_watch::{BytesOut, ON_LOCAL_VOLUME, Runner, find_repo, local_folder};

/// The longest one git call may take, and the longest a whole read (the list and the picked file) may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// The most a list call may print, and one file's diff (bytes).
const LIST_MAX: usize = 4 * 1024 * 1024;
const DIFF_MAX: usize = 2 * 1024 * 1024;
/// The largest file whose lines are read (git's `core.bigFileThreshold` says the same for the files git reads), and the
/// most that is read of all the new files of one list.
const FILE_MAX: u64 = 2 * 1024 * 1024;
const NEW_MAX: u64 = 16 * 1024 * 1024;
/// The most files a list holds.
pub const MAX_FILES: usize = 2000;
/// A NUL in this many first bytes makes a file binary, as git has it.
const BINARY_LOOK: usize = 8000;
/// The most filters, and the most hooks, of a repo's own config that are switched off; more are refused (each is on the
/// command line).
const MAX_OWN: usize = 64;

/// What the list says when nothing changed.
pub const NO_CHANGES: &str = "No changes.";
const NO_LINES: &str = "No changed lines to show.";
const NO_NEWLINE: &str = "No newline at the end of the file.";
const EMPTY_FILE: &str = "This file is empty.";
const NOT_LISTED: &str = "This file is not in the list any more.";
const DIFF_CUT: &str = "Only the first 2 MB of these changes are shown.";

/// Every diff call: no colour, no program of the repo's choice, no renames, and a submodule is only its commit (its own
/// changes would be read by a git that starts with its own config).
const DIFF: [&str; 8] = [
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--submodule=short",
    "--ignore-submodules=dirty",
    "--no-abbrev",
];

/// Where the default branch is looked for, in this order.
const DEFAULT_REFS: [&str; 5] = [
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

/// What the work tree is compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitSource {
    /// The last commit.
    Uncommitted,
    /// Where the branch left the default branch.
    Branch,
}

/// Why there is no list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NoGit,
    NotRepo,
    Network,
    Slow,
    NoMain,
    NoShared,
    /// The repo's config names a program in a way that cannot be switched off.
    Filters,
    Failed,
}

impl Reason {
    pub fn words(self) -> &'static str {
        match self {
            Self::NoGit => "Git was not found on this computer.",
            Self::NotRepo => "This folder is not in a git repository.",
            Self::Network => "Flare does not read git on a network drive.",
            Self::Slow => "Git took too long to answer.",
            Self::NoMain => "No main branch was found here.",
            Self::NoShared => "This branch shares no commit with the main branch.",
            Self::Filters => "This repository has a filter that Flare cannot switch off.",
            Self::Failed => "Git could not read this folder.",
        }
    }
}

/// How a file differs, as one word on its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    New,
    Deleted,
    Staged,
    PartlyStaged,
    NotStaged,
    Conflict,
    /// Changed on this branch: nothing more to say.
    Changed,
}

impl State {
    /// "" for a plain change on the branch.
    pub fn word(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Deleted => "deleted",
            Self::Staged => "staged",
            Self::PartlyStaged => "partly staged",
            Self::NotStaged => "not staged",
            Self::Conflict => "conflict",
            Self::Changed => "",
        }
    }
}

/// Why a file is named and its lines are not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Binary,
    /// A folder with a repository of its own.
    Folder,
    /// A link, or another thing that is no plain file.
    NotAFile,
    /// The name is not UTF-8, so the text of it is not the file's real name.
    Name,
    Unread,
}

impl Skip {
    pub fn words(self) -> &'static str {
        match self {
            Self::Binary => "This file is binary or larger than 2 MB, so its lines are not shown.",
            Self::Folder => {
                "This folder has a git repository of its own, so its files are not shown."
            }
            Self::NotAFile => "This is not a plain file, so its lines are not shown.",
            Self::Name => "Flare cannot read the name of this file, so its lines are not shown.",
            Self::Unread => "Flare could not read this file.",
        }
    }
}

/// One changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFile {
    /// From the repo's top, with `/`, as git names it. Raw: draw it through [`shown_text`].
    pub path: String,
    pub state: State,
    /// Lines added and removed; `None` when not known (binary, or more new files than one list reads).
    pub added: Option<u32>,
    pub removed: Option<u32>,
    /// Git holds no older text of it to compare: Flare reads the file itself.
    pub on_disk: bool,
    pub skip: Option<Skip>,
}

/// What changed, by path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitList {
    pub top: PathBuf,
    /// The commit the files are compared with; `None` in a repo with no commit yet.
    pub base: Option<String>,
    pub files: Vec<GitFile>,
    /// Files found, listed or not.
    pub total: usize,
    /// Git had more to say than was read: `total` is the least there are.
    pub cut: bool,
}

impl GitList {
    /// The file on disk behind one of its paths; `None` for a path that is not its own or would leave the repo.
    pub fn real_path(&self, path: &str) -> Option<String> {
        let own = |f: &GitFile| f.path == path && f.skip != Some(Skip::Name);
        if !self.files.iter().any(own) || !safe_rel(path) {
            return None;
        }
        let full = path
            .split('/')
            .fold(self.top.clone(), |at, part| at.join(part));
        Some(full.to_string_lossy().into_owned())
    }
}

/// What a repo's own config names that would run a program.
#[derive(Debug, Default, PartialEq, Eq)]
struct Own {
    filters: Vec<String>,
    hooks: Vec<String>,
}

/// The options before every git command. The repo's own filters are each made empty, and its own hooks switched off.
fn base_args(own: &Own) -> Vec<String> {
    let mut v: Vec<String> = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.bigFileThreshold=2m",
        // A diff would write the index anew, also with `--no-optional-locks`, and a hook of the config runs then.
        "-c",
        "diff.autoRefreshIndex=false",
    ]
    .map(str::to_string)
    .to_vec();
    for f in &own.filters {
        for off in ["clean=", "smudge=", "process=", "required=false"] {
            v.push("-c".to_string());
            v.push(format!("filter.{f}.{off}"));
        }
    }
    for h in &own.hooks {
        v.push("-c".to_string());
        v.push(format!("hook.{h}.enabled=false"));
    }
    // The work tree is the folder git runs in, whatever `core.worktree` says.
    v.extend(
        [
            "--no-optional-locks",
            "--literal-pathspecs",
            "--work-tree=.",
        ]
        .map(str::to_string),
    );
    v
}

/// The records of a `-z` answer. One that a cut left half is dropped.
fn records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let end = bytes.iter().rposition(|b| *b == 0);
    end.map(|e| bytes[..e].split(|b| *b == 0))
        .into_iter()
        .flatten()
}

/// The filters and hooks that the repo's own config names, from `config --show-scope --name-only -z` (a scope, then a
/// key). The person's own and the system's (git-lfs) are left alone. A name that `-c` would read as another key is
/// refused, and so is an extension of git-lfs: the person's own lfs filter would run it, and with that filter off every
/// LFS file would show as changed.
fn parse_own(bytes: &[u8]) -> Result<Own, Reason> {
    let mut own = Own::default();
    let mut it = records(bytes);
    while let (Some(scope), Some(key)) = (it.next(), it.next()) {
        if scope != b"local" && scope != b"worktree" {
            continue;
        }
        let names = if key.starts_with(b"filter.") {
            &mut own.filters
        } else if key.starts_with(b"hook.") {
            &mut own.hooks
        } else if key.starts_with(b"lfs.extension.") {
            return Err(Reason::Filters);
        } else {
            continue;
        };
        let key = std::str::from_utf8(key).map_err(|_| Reason::Filters)?;
        let rest = key.split_once('.').map_or("", |(_, rest)| rest);
        let Some((name, _)) = rest.rsplit_once('.') else {
            continue; // `filter.clean`, `hook.jobs`: no filter or hook has that name
        };
        if name.contains('=') || name.contains(char::is_control) {
            return Err(Reason::Filters);
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
        if names.len() > MAX_OWN {
            return Err(Reason::Filters);
        }
    }
    Ok(own)
}

/// A path as git gave it: its text, and whether that is the whole truth.
fn path_text(raw: &[u8]) -> (String, bool) {
    match std::str::from_utf8(raw) {
        Ok(s) => (s.to_string(), true),
        Err(_) => (String::from_utf8_lossy(raw).into_owned(), false),
    }
}

/// What `git status --porcelain=v2 -z --branch` says.
#[derive(Debug, Default, PartialEq, Eq)]
struct Status<'a> {
    /// The commit checked out; `(initial)` before the first one.
    oid: Option<String>,
    tracked: Vec<(&'a [u8], State)>,
    /// Files git does not know.
    new: Vec<&'a [u8]>,
}

/// The part of `rec` after its first `n` fields.
fn after(rec: &[u8], n: usize) -> Option<&[u8]> {
    rec.splitn(n + 1, |b| *b == b' ')
        .nth(n)
        .filter(|p| !p.is_empty())
}

/// The state of a tracked file from git's two letters: the index, then the work tree.
fn state_of(x: u8, y: u8) -> State {
    match (x, y) {
        (b'D', _) | (_, b'D') => State::Deleted,
        (b'A', _) | (_, b'A') => State::New,
        (b'.', _) => State::NotStaged,
        (_, b'.') => State::Staged,
        _ => State::PartlyStaged,
    }
}

fn parse_status(bytes: &[u8]) -> Status<'_> {
    let mut s = Status::default();
    let mut it = records(bytes);
    while let Some(rec) = it.next() {
        if let Some(oid) = rec.strip_prefix(b"# branch.oid ") {
            s.oid = Some(String::from_utf8_lossy(oid).into_owned());
            continue;
        }
        let letters = (rec.get(2).copied(), rec.get(3).copied());
        match (rec.first(), letters) {
            (Some(b'1'), (Some(x), Some(y))) => {
                s.tracked.extend(after(rec, 8).map(|p| (p, state_of(x, y))));
            }
            // A renamed file's older name is a record of its own. Flare asks for no renames.
            (Some(b'2'), (Some(x), Some(y))) => {
                s.tracked.extend(after(rec, 9).map(|p| (p, state_of(x, y))));
                it.next();
            }
            (Some(b'u'), _) => s
                .tracked
                .extend(after(rec, 10).map(|p| (p, State::Conflict))),
            (Some(b'?'), _) => s.new.extend(after(rec, 1)),
            _ => {}
        }
    }
    s
}

/// One file of `git diff --raw --numstat`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Changed {
    /// `A`, `D`, `M`, `T` or `U`.
    letter: u8,
    added: Option<u32>,
    removed: Option<u32>,
    binary: bool,
}

/// Reads `git diff --raw --numstat -z`: first every file (`:... M`, then its path), then the counts with the path after
/// two tabs. A cut leaves the counts it lost unknown.
fn parse_raw_numstat(bytes: &[u8]) -> BTreeMap<&[u8], Changed> {
    let mut out: BTreeMap<&[u8], Changed> = BTreeMap::new();
    let mut it = records(bytes);
    while let Some(rec) = it.next() {
        if rec.starts_with(b":") {
            let letter = after(rec, 4).and_then(|l| l.first().copied());
            let (Some(letter), Some(path)) = (letter, it.next()) else {
                continue;
            };
            // A conflict has a second record for the same path, which says how the file differs.
            let c = out.entry(path).or_default();
            if letter != b'U' || c.letter == 0 {
                c.letter = letter;
            }
            continue;
        }
        let mut f = rec.splitn(3, |b| *b == b'\t');
        let (Some(add), Some(rem), Some(path)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let no = |b: &[u8]| std::str::from_utf8(b).ok()?.parse::<u32>().ok();
        let c = out.entry(path).or_default();
        c.added = no(add);
        c.removed = no(rem);
        c.binary = add == b"-";
    }
    out
}

/// Whether the diff may name this file for its new time only: a diff that may not write the index looks no further. Git's
/// status, which does look, says that the file is as it is in the last commit.
fn may_be_same(tracked: &BTreeSet<&[u8]>, path: &[u8], c: &Changed) -> bool {
    c.letter == b'M' && !tracked.contains(path)
}

/// The commit of the default branch, from `for-each-ref` (`refname NUL objectname` a line, in git's own order).
fn pick_default(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let refs: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('\0')).collect();
    DEFAULT_REFS.iter().find_map(|want| {
        refs.iter()
            .find(|(name, oid)| name == want && valid_oid(oid))
            .map(|(_, oid)| (*oid).to_string())
    })
}

/// A whole commit id (SHA-1 or SHA-256) and nothing else: only such a text is ever put where git takes a revision.
fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A path that stays under the folder it is joined to.
fn safe_rel(rel: &str) -> bool {
    let windows = cfg!(windows);
    !(windows && rel.contains(['\\', ':']))
        && rel.split('/').all(|part| {
            // Windows drops dots and spaces at a name's end, so ".. " is ".." there.
            let bare = if windows {
                part.trim_end_matches(['.', ' '])
            } else {
                part
            };
            !bare.is_empty() && part != "." && part != ".."
        })
}

/// A file git does not know, as Flare reads it.
#[derive(Debug, PartialEq, Eq)]
enum NewFile {
    Text(Vec<u8>),
    Skip(Skip),
    /// It does not fit in what is left to read for this list.
    Later,
}

/// The marks of a file whose content is not on this computer, only its name (OneDrive, iCloud): to open it would fetch
/// it. Windows: OFFLINE, RECALL_ON_OPEN and RECALL_ON_DATA_ACCESS. macOS: SF_DATALESS.
const AWAY: u32 = if cfg!(windows) {
    0x1000 | 0x4_0000 | 0x40_0000
} else {
    0x4000_0000
};

fn away(marks: u32) -> bool {
    marks & AWAY != 0
}

/// The marks of a file as its system keeps them.
// sync-ok: a type, not a call
fn file_marks(meta: &std::fs::Metadata) -> u32 {
    #[cfg(windows)]
    let marks = std::os::windows::fs::MetadataExt::file_attributes(meta);
    #[cfg(target_os = "macos")]
    let marks = std::os::macos::fs::MetadataExt::st_flags(meta);
    #[cfg(not(any(windows, target_os = "macos")))]
    let marks = {
        let _ = meta;
        0
    };
    marks
}

/// BLOCKING. Reads a plain file of at most [`FILE_MAX`] bytes and takes its size from `left`.
fn read_new(top: &Path, rel: &str, left: &mut u64) -> NewFile {
    use std::io::Read;
    if rel.ends_with('/') {
        return NewFile::Skip(Skip::Folder);
    }
    if !safe_rel(rel) {
        return NewFile::Skip(Skip::Unread);
    }
    let path = top.join(rel);
    // The link itself, never what it points at.
    // sync-ok: the review worker
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return NewFile::Skip(Skip::Unread);
    };
    if !meta.is_file() {
        return NewFile::Skip(Skip::NotAFile);
    }
    if away(file_marks(&meta)) {
        return NewFile::Skip(Skip::Unread);
    }
    if meta.len() > FILE_MAX {
        return NewFile::Skip(Skip::Binary);
    }
    if meta.len() > *left {
        return NewFile::Later;
    }
    let mut bytes = Vec::new();
    // sync-ok: the review worker
    let Ok(file) = std::fs::File::open(&path) else {
        return NewFile::Skip(Skip::Unread);
    };
    if file.take(FILE_MAX + 1).read_to_end(&mut bytes).is_err() {
        return NewFile::Skip(Skip::Unread);
    }
    let len = bytes.len() as u64;
    *left = left.saturating_sub(len);
    if len > FILE_MAX || bytes.iter().take(BINARY_LOOK).any(|b| *b == 0) {
        return NewFile::Skip(Skip::Binary);
    }
    NewFile::Text(bytes)
}

/// Lines as git counts them: a last one with no newline is one too.
fn count_lines(bytes: &[u8]) -> usize {
    let open = bytes.last().is_some_and(|b| *b != b'\n');
    bytes.iter().filter(|b| **b == b'\n').count() + usize::from(open)
}

/// One git at work: the repo, what its config names, and when the whole read must be over.
struct Git<'a> {
    runner: &'a dyn Runner,
    top: &'a Path,
    own: Own,
    end: Instant,
}

impl<'a> Git<'a> {
    /// Reads the repo's own filters and hooks first, so that every later call has them off.
    fn open(runner: &'a dyn Runner, top: &'a Path, end: Instant) -> Result<Self, Reason> {
        let mut git = Self {
            runner,
            top,
            own: Own::default(),
            end,
        };
        let ask = [
            "config",
            "--show-scope",
            "--name-only",
            "-z",
            "--get-regexp",
            "^(filter|hook|lfs\\.extension)\\.",
        ];
        git.own = match git.run(&ask, LIST_MAX) {
            BytesOut::Done { out, cut: false } => parse_own(&out)?,
            BytesOut::Done { cut: true, .. } => return Err(Reason::Filters),
            // None of them anywhere: git says nothing and exits 1.
            BytesOut::Nothing => Own::default(),
            // Any other failure: what the config names is not known, so nothing is read.
            other => return Err(reason_of(&other)),
        };
        Ok(git)
    }

    fn run(&self, args: &[&str], max: usize) -> BytesOut {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return BytesOut::TimedOut;
        }
        let mut all = base_args(&self.own);
        all.extend(args.iter().map(|a| (*a).to_string()));
        self.runner
            .run_bytes("git", &all, Some(self.top), left.min(CALL_TIMEOUT), max)
    }

    /// What git printed, and whether that was cut.
    fn ask(&self, args: &[&str], max: usize) -> Result<(Vec<u8>, bool), Reason> {
        match self.run(args, max) {
            BytesOut::Done { out, cut } => Ok((out, cut)),
            other => Err(reason_of(&other)),
        }
    }

    /// The commit where the branch left the default branch, as known here.
    fn merge_base(&self, head: &str) -> Result<String, Reason> {
        let mut args = vec!["for-each-ref", "--format=%(refname)%00%(objectname)"];
        args.extend(DEFAULT_REFS);
        let (out, _) = self.ask(&args, LIST_MAX)?;
        let main = pick_default(&out).ok_or(Reason::NoMain)?;
        let out = match self.run(&["merge-base", &main, head], LIST_MAX) {
            BytesOut::Done { out, .. } => out,
            // Nothing in common: git says nothing and exits 1.
            BytesOut::Nothing => return Err(Reason::NoShared),
            other => return Err(reason_of(&other)),
        };
        let text = String::from_utf8_lossy(&out);
        let oid = text.lines().next().unwrap_or_default().trim();
        valid_oid(oid)
            .then(|| oid.to_string())
            .ok_or(Reason::Failed)
    }

    /// Takes the files out of `changed` whose content is as in `base` and whose time alone is new.
    fn drop_same(
        &self,
        changed: &mut BTreeMap<&[u8], Changed>,
        status: &Status<'_>,
        source: GitSource,
        base: &str,
    ) {
        let tracked: BTreeSet<&[u8]> = status.tracked.iter().map(|(path, _)| *path).collect();
        if source == GitSource::Uncommitted {
            changed.retain(|path, c| !may_be_same(&tracked, path, c));
            return;
        }
        // A file that differs from the branch's start has counts, `0 0` for a new mode alone.
        changed.retain(|path, c| c.binary || c.added.is_some() || !may_be_same(&tracked, path, c));
        // A binary file never has counts. The index holds its content, as status said, so the index can tell.
        if !changed
            .iter()
            .any(|(path, c)| c.binary && may_be_same(&tracked, path, c))
        {
            return;
        }
        let mut args = DIFF.to_vec();
        args.extend(["--cached", "--raw", "-z", base, "--"]);
        // With no whole answer they stay: one file too many is better than one too few.
        if let Ok((out, false)) = self.ask(&args, LIST_MAX) {
            let real = parse_raw_numstat(&out);
            changed.retain(|path, c| {
                !c.binary || real.contains_key(path) || !may_be_same(&tracked, path, c)
            });
        }
    }
}

fn reason_of(out: &BytesOut) -> Reason {
    match out {
        BytesOut::Missing => Reason::NoGit,
        BytesOut::TimedOut => Reason::Slow,
        BytesOut::Done { .. } | BytesOut::Nothing | BytesOut::Failed(_) => Reason::Failed,
    }
}

/// BLOCKING. What changed in the repo that `folder` is in, against `source`'s commit. `end` is when git must be done.
pub fn read_list(
    runner: &dyn Runner,
    folder: &str,
    source: GitSource,
    end: Instant,
) -> Result<GitList, Reason> {
    if folder.is_empty() {
        return Err(Reason::NotRepo);
    }
    if !local_folder(folder) || !ON_LOCAL_VOLUME(Path::new(folder)) {
        return Err(Reason::Network);
    }
    let top = find_repo(Path::new(folder), ON_LOCAL_VOLUME)
        .ok_or(Reason::NotRepo)?
        .top;
    let git = Git::open(runner, &top, end)?;
    let ask = [
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--no-ahead-behind",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
        "--no-renames",
    ];
    let (said, mut cut) = git.ask(&ask, LIST_MAX)?;
    let status = parse_status(&said);
    let head = status.oid.as_deref().ok_or(Reason::Failed)?;
    let mut base = None;
    let mut diff = Vec::new();
    if head != "(initial)" {
        if !valid_oid(head) {
            return Err(Reason::Failed);
        }
        let oid = match source {
            GitSource::Uncommitted => head.to_string(),
            GitSource::Branch => git.merge_base(head)?,
        };
        let mut args = DIFF.to_vec();
        args.extend(["--raw", "--numstat", "-z", oid.as_str(), "--"]);
        let (out, more) = git.ask(&args, LIST_MAX)?;
        diff = out;
        cut |= more;
        base = Some(oid);
    }
    let mut changed = parse_raw_numstat(&diff);
    // A cut answer cannot say that a file is not in it.
    if let (false, Some(base)) = (cut, &base) {
        git.drop_same(&mut changed, &status, source, base);
    }
    let mut files = gather(&status, &changed, source, base.is_some());
    let total = files.len();
    files.truncate(MAX_FILES);
    let mut left = NEW_MAX;
    for f in files.iter_mut().filter(|f| f.on_disk && f.skip.is_none()) {
        // Out of time: the rest is listed without a count.
        if Instant::now() >= git.end {
            break;
        }
        match read_new(&top, &f.path, &mut left) {
            NewFile::Text(bytes) => {
                f.added = u32::try_from(count_lines(&bytes)).ok();
                f.removed = Some(0);
            }
            NewFile::Skip(why) => f.skip = Some(why),
            NewFile::Later => {}
        }
    }
    Ok(GitList {
        top,
        base,
        files,
        total,
        cut,
    })
}

/// One entry a path, by path. A file taken out of git but still there (`git rm --cached`) is both deleted and new to
/// git: it is shown once, as new.
fn gather(
    status: &Status<'_>,
    changed: &BTreeMap<&[u8], Changed>,
    source: GitSource,
    has_base: bool,
) -> Vec<GitFile> {
    let mut by_path: BTreeMap<&[u8], GitFile> = BTreeMap::new();
    let file = |raw: &[u8], state, on_disk| {
        let (path, whole) = path_text(raw);
        GitFile {
            path,
            state,
            added: None,
            removed: None,
            on_disk,
            skip: (!whole).then_some(Skip::Name),
        }
    };
    if source == GitSource::Uncommitted || !has_base {
        for (path, state) in &status.tracked {
            let state = if has_base { *state } else { State::New };
            by_path.insert(path, file(path, state, !has_base));
        }
    }
    for (path, c) in changed {
        let f = by_path.entry(path).or_insert_with(|| {
            let state = match (c.letter, source) {
                (b'A', _) => State::New,
                (b'D', _) => State::Deleted,
                (_, GitSource::Uncommitted) => State::NotStaged,
                (_, GitSource::Branch) => State::Changed,
            };
            file(path, state, false)
        });
        f.added = c.added;
        f.removed = c.removed;
        if c.binary && f.skip.is_none() {
            f.skip = Some(Skip::Binary);
        }
    }
    for path in &status.new {
        by_path.insert(path, file(path, State::New, true));
    }
    by_path.into_values().collect()
}

/// BLOCKING. The diff of one file of `list`. What cannot be shown is one row that says why. `end` is when git must be
/// done.
pub fn read_file(runner: &dyn Runner, list: &GitList, path: &str, end: Instant) -> FileDiff {
    let Some(f) = list.files.iter().find(|f| f.path == path) else {
        return note(NOT_LISTED);
    };
    if let Some(why) = f.skip {
        return note(why.words());
    }
    if f.on_disk {
        return match read_new(&list.top, path, &mut { FILE_MAX }) {
            NewFile::Text(bytes) => new_rows(&bytes),
            NewFile::Skip(why) => note(why.words()),
            NewFile::Later => note(Skip::Binary.words()),
        };
    }
    let Some(base) = list.base.as_deref().filter(|b| valid_oid(b)) else {
        return note(Reason::Failed.words());
    };
    let mut args = DIFF.to_vec();
    args.extend(["-U3", base, "--", path]);
    match Git::open(runner, &list.top, end).and_then(|git| git.ask(&args, DIFF_MAX)) {
        Ok((out, cut)) => parse_file_diff(&out, cut),
        Err(why) => note(why.words()),
    }
}

fn note(text: &str) -> FileDiff {
    let mut d = FileDiff::default();
    push(&mut d, row(RowKind::Note, 0, 0, text));
    d
}

/// A line of a diff before it is a row.
struct Line<'a> {
    kind: RowKind,
    old: usize,
    new: usize,
    text: Cow<'a, [u8]>,
    /// The file ends here with no newline, so a CR is no part of a line ending.
    open: bool,
}

impl<'a> Line<'a> {
    fn new(kind: RowKind, old: usize, new: usize, text: &'a [u8]) -> Self {
        Self {
            kind,
            old,
            new,
            text: Cow::Borrowed(text),
            open: false,
        }
    }

    /// "Lines 4 to 9", before the lines themselves.
    fn header(from: usize, count: usize) -> Self {
        let text = if count > 1 {
            format!("Lines {from} to {}", from + count - 1)
        } else {
            format!("Line {from}")
        };
        Self {
            text: Cow::Owned(text.into_bytes()),
            ..Self::new(RowKind::Header, 0, 0, b"")
        }
    }

    fn ends_in_cr(&self) -> bool {
        self.text.ends_with(b"\r")
    }

    fn counts_for_cr(&self) -> bool {
        !self.open && !matches!(self.kind, RowKind::Header | RowKind::Note)
    }
}

/// Marks the last line as the file's end with no newline, and says so.
fn no_newline(lines: &mut Vec<Line<'_>>) {
    if let Some(l) = lines.last_mut() {
        l.open = true;
        lines.push(Line::new(RowKind::Note, 0, 0, NO_NEWLINE.as_bytes()));
    }
}

/// Lines as rows, with the caps of the Changes view. When every line ends in a CR that is the file's line ending and is
/// dropped; else a CR is a change to see and stays.
fn rows_of(lines: Vec<Line<'_>>) -> FileDiff {
    let mut content = lines.iter().filter(|l| l.counts_for_cr()).peekable();
    let crlf = content.peek().is_some() && content.all(Line::ends_in_cr);
    let mut out = FileDiff::default();
    for l in &lines {
        let mut text: &[u8] = &l.text;
        if crlf && l.counts_for_cr() {
            text = text.strip_suffix(b"\r").unwrap_or(text);
        }
        if !push(
            &mut out,
            row(l.kind, l.old, l.new, String::from_utf8_lossy(text)),
        ) {
            break;
        }
    }
    out
}

/// A new file: every line is an added one.
fn new_rows(bytes: &[u8]) -> FileDiff {
    let count = count_lines(bytes);
    if count == 0 {
        return note(EMPTY_FILE);
    }
    let mut lines = vec![Line::header(1, count)];
    // One more than fits, so the cap is seen and said.
    let shown = count.min(MAX_ROWS + 1);
    for (i, text) in bytes.split(|b| *b == b'\n').take(shown).enumerate() {
        lines.push(Line::new(RowKind::Added, 0, i + 1, text));
    }
    if shown == count && !bytes.ends_with(b"\n") {
        no_newline(&mut lines);
    }
    rows_of(lines)
}

/// `-4,6` or `+4`: the first line and how many.
fn side(word: Option<&str>, sign: char) -> Option<(usize, usize)> {
    let s = word?.strip_prefix(sign)?;
    let (from, count) = s.split_once(',').unwrap_or((s, "1"));
    let no = |t: &str| t.parse::<u32>().ok().map(|n| n as usize);
    Some((no(from)?, no(count)?))
}

/// `@@ -1,3 +1,4 @@ anything`.
fn hunk(line: &[u8]) -> Option<((usize, usize), (usize, usize))> {
    let text = String::from_utf8_lossy(line.strip_prefix(b"@@ ")?);
    let mut words = text.split(' ');
    Some((side(words.next(), '-')?, side(words.next(), '+')?))
}

/// One file of `git diff` as rows with the real line numbers. The hunk's own counts say what is a line of the file, so a
/// removed `-- x` (`--- x`) is never read as a header. Another file's section ends it: a path that was a file and is a
/// folder now matches the files in it too. A file that became a link has two sections under one header, and both count.
fn parse_file_diff(bytes: &[u8], cut: bool) -> FileDiff {
    let mut body = bytes;
    if cut {
        // The last line is half a line. The newline before it goes too: an empty line after it would be read as one of
        // the file.
        let end = body.iter().rposition(|b| *b == b'\n').unwrap_or(0);
        body = &body[..end];
    }
    let mut lines: Vec<Line<'_>> = Vec::new();
    let mut head: Option<&[u8]> = None;
    let mut binary = false;
    let (mut old, mut new) = (0, 0);
    let (mut old_left, mut new_left) = (0usize, 0usize);
    for raw in body.split(|b| *b == b'\n') {
        if lines.len() > MAX_ROWS {
            break;
        }
        let text = raw.get(1..).unwrap_or_default();
        match raw.first() {
            Some(b'\\') => no_newline(&mut lines),
            Some(b'-') if old_left > 0 => {
                lines.push(Line::new(RowKind::Removed, old, 0, text));
                old += 1;
                old_left -= 1;
            }
            Some(b'+') if new_left > 0 => {
                lines.push(Line::new(RowKind::Added, 0, new, text));
                new += 1;
                new_left -= 1;
            }
            // `diff.suppressBlankEmpty` leaves the space of an empty line out.
            Some(b' ') | None if old_left > 0 && new_left > 0 => {
                lines.push(Line::new(RowKind::Context, old, new, text));
                old += 1;
                new += 1;
                old_left -= 1;
                new_left -= 1;
            }
            _ => {
                (old_left, new_left) = (0, 0);
                if let Some((o, n)) = hunk(raw) {
                    (old, old_left) = o;
                    (new, new_left) = n;
                    let (from, count) = if new_left > 0 { n } else { o };
                    lines.push(Line::header(from, count));
                } else if raw.starts_with(b"diff --git ") {
                    if head.is_some_and(|h| h != raw) {
                        break;
                    }
                    head = Some(raw);
                } else if raw.starts_with(b"Binary files ") {
                    binary = true;
                }
            }
        }
    }
    let mut out = rows_of(lines);
    if cut {
        push(&mut out, row(RowKind::Note, 0, 0, DIFF_CUT));
    }
    if out.rows.is_empty() {
        return note(if binary {
            Skip::Binary.words()
        } else {
            NO_LINES
        });
    }
    out
}

/// What stands for a character that is not drawn as it is; `None` for one that is.
fn mark(c: char) -> Option<String> {
    let u = u32::from(c);
    match u {
        9 => Some("    ".to_string()),
        0..=8 | 0x0A..=0x1F => char::from_u32(0x2400 + u).map(String::from),
        0x7F => Some('\u{2421}'.to_string()),
        // C1, and the two separators that break a line.
        0x80..=0x9F | 0x2028 | 0x2029 => Some(format!("<U+{u:04X}>")),
        _ if invisible(c) => Some(format!("<U+{u:04X}>")),
        _ => None,
    }
}

/// A file's text as it is drawn, spoken and quoted: a tab is four spaces, a control its picture, and a character that
/// prints nothing or turns the direction of the text is `<U+202E>`. At most [`LINE_CHARS`] characters, a longer one ends
/// in an ellipsis. Borrowed when there is nothing to change.
pub fn shown_text(s: &str) -> Cow<'_, str> {
    let long = s.chars().nth(LINE_CHARS).is_some();
    if !long && !s.chars().any(|c| mark(c).is_some()) {
        return Cow::Borrowed(s);
    }
    let mut out = String::new();
    let mut count = 0;
    // Where the text is cut if it turns out too long: the ellipsis needs a place, and a mark is never cut in half.
    let mut keep = 0;
    for c in s.chars() {
        match mark(c) {
            Some(m) => {
                count += m.chars().count();
                out.push_str(&m);
            }
            None => {
                count += 1;
                out.push(c);
            }
        }
        if count > LINE_CHARS {
            out.truncate(keep);
            out.push('\u{2026}');
            break;
        }
        if count < LINE_CHARS {
            keep = out.len();
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
#[path = "git_review_tests.rs"]
mod tests;
