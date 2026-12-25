//! Git worktree tabs, the pure part: what `git worktree list` and `git status` say, the names and places of a new
//! worktree, and every reason not to remove one. No process and no disk here: the worker does the reading. Anything
//! that is not understood or not known is `None`, and [`refusal`] turns that into a refusal, so a removal is offered
//! only when every answer is there and good.

use std::path::PathBuf;

use flare_ctl::remote::is_device_name;
use flare_ctl::text::clean_text;

use crate::menus_ui::open_folder_key;

/// A worktree folder's name is cut after this many letters.
const FOLDER_MAX: usize = 60;
/// A base's label is cut to this many letters, so two of them fit the sheet's segmented control.
const LABEL_MAX: usize = 18;
/// A name in a sentence (an ignored file, a lock's reason) is cut after this many letters.
const NAME_MAX: usize = 80;
/// How many ignored files the question names; the rest are counted.
const IGNORED_NAMED: usize = 2;

/// One worktree of `git worktree list --porcelain -z`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeRecord {
    /// The folder, as git writes it (`/` on Windows too).
    pub path: String,
    /// The commit it is at. Empty for a bare repository.
    pub head: String,
    /// The full ref (`refs/heads/feat/x`). `None` when detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    /// Locked, with the reason ("" when none was given).
    pub locked: Option<String>,
    /// Its folder is gone.
    pub prunable: bool,
}

/// A commit a new branch can start from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub label: String,
    /// A full ref or a commit id.
    pub rev: String,
}

/// Where a new worktree goes: `dir/<prefix><name>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub dir: PathBuf,
    /// Empty in `.claude/worktrees`, `<repo>-` beside the main checkout.
    pub prefix: String,
    /// The names already in `dir`, whole.
    pub taken: Vec<String>,
}

/// What the new worktree sheet knows about a folder's repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub folder: PathBuf,
    /// The main checkout's top.
    pub main: PathBuf,
    /// The git folder every worktree shares.
    pub common: PathBuf,
    pub repo: String,
    /// The default branch first, then the current one. Never empty.
    pub bases: Vec<Base>,
    /// Local branches, without `refs/heads/`.
    pub branches: Vec<String>,
    /// Remote branches, without `refs/remotes/`.
    pub remotes: Vec<String>,
    pub place: Place,
}

/// What is in a worktree. [`parse_state`] fills the counts; the last three come from other reads and stay `None` until
/// they are known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Tracked files that differ from the last commit, conflicts too.
    pub changed: usize,
    pub untracked: usize,
    pub ignored: Vec<String>,
    pub detached: bool,
    /// Commits on no other local or remote branch.
    pub only_here: Option<u64>,
    /// A merge, rebase, cherry-pick, revert or bisect is not finished.
    pub under_way: Option<bool>,
    /// Files marked so that git does not look at them (`--assume-unchanged`, `--skip-worktree`): the status is silent
    /// about their changes.
    pub hidden: Option<usize>,
}

/// What a walk through a worktree's files found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub bytes: u64,
    /// Windows: a folder link or junction that leads out of the worktree.
    pub links_out: bool,
    /// Another repository or worktree sits inside.
    pub repo_inside: bool,
    /// Something could not be read, or the walk did not end in time.
    pub unreadable: bool,
}

/// Everything known about a worktree before it is removed. The default knows nothing, and is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// Its record in a fresh list. `None`: git does not list it.
    pub record: Option<TreeRecord>,
    pub is_main: Option<bool>,
    /// The folder is on disk.
    pub exists: Option<bool>,
    /// The folder is itself a link or junction.
    pub is_link: Option<bool>,
    /// Its `.git` points to the repository that lists it.
    pub right_repo: Option<bool>,
    /// A tab, an agent or a hidden session is in it.
    pub open_here: Option<bool>,
    pub state: Option<State>,
    pub walk: Option<Walk>,
}

/// Why a worktree is not removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotListed,
    Main,
    Gone,
    /// With the lock's reason, "" when none was given.
    Locked(String),
    Link,
    OtherRepo,
    Open,
    /// How many files are changed or untracked.
    Unsaved(usize),
    /// How many files git was told not to look at.
    Hidden(usize),
    UnderWay,
    OnlyHere(u64),
    RepoInside,
    LinksOut,
    NotRead,
}

impl Refusal {
    /// The sentence in the sheet.
    pub fn words(&self) -> String {
        match self {
            Self::NotListed => "Git does not list this folder as a worktree.".into(),
            Self::Main => "This is the main checkout. Flare never removes it.".into(),
            Self::Gone => "The folder is gone.".into(),
            Self::Locked(why) => match clean_text(why, NAME_MAX) {
                w if w.is_empty() => "This worktree is locked.".into(),
                w => format!("This worktree is locked: {w}"),
            },
            Self::Link => "The folder is a link to another place.".into(),
            Self::OtherRepo => "The folder does not belong to this repository.".into(),
            Self::Open => "A tab or an agent is open there. Close it first.".into(),
            Self::Unsaved(1) => "1 file is changed or new and not committed.".into(),
            Self::Unsaved(n) => format!("{n} files are changed or new and not committed."),
            Self::Hidden(1) => "1 file is marked so that git does not see changes in it.".into(),
            Self::Hidden(n) => {
                format!("{n} files are marked so that git does not see changes in them.")
            }
            Self::UnderWay => "A merge or rebase is not finished there.".into(),
            Self::OnlyHere(1) => "1 commit is on no other branch or remote.".into(),
            Self::OnlyHere(n) => format!("{n} commits are on no other branch or remote."),
            Self::RepoInside => "Another repository is inside the folder.".into(),
            Self::LinksOut => "A folder link inside leads out of the worktree.".into(),
            Self::NotRead => "Flare could not check everything there. Nothing was removed.".into(),
        }
    }

    /// The few words in the Settings row.
    pub fn short(&self) -> String {
        match self {
            Self::NotListed => "not a worktree".into(),
            Self::Main => "main checkout".into(),
            Self::Gone => "folder is gone".into(),
            Self::Locked(_) => "locked".into(),
            Self::Link => "folder is a link".into(),
            Self::OtherRepo => "other repository".into(),
            Self::Open => "open in a tab".into(),
            Self::Unsaved(1) => "1 unsaved file".into(),
            Self::Unsaved(n) => format!("{n} unsaved files"),
            Self::Hidden(1) => "1 file git does not watch".into(),
            Self::Hidden(n) => format!("{n} files git does not watch"),
            Self::UnderWay => "merge or rebase not finished".into(),
            Self::OnlyHere(1) => "1 commit only here".into(),
            Self::OnlyHere(n) => format!("{n} commits only here"),
            Self::RepoInside => "repository inside".into(),
            Self::LinksOut => "link leads out".into(),
            Self::NotRead => "could not be checked".into(),
        }
    }
}

/// The first reason not to remove a worktree. A reason that is known comes before "could not be checked", and `None`
/// comes only when every answer is there and good.
pub fn refusal(c: &Checked) -> Option<Refusal> {
    let yes = |b: Option<bool>| b == Some(true);
    let no = |b: Option<bool>| b == Some(false);
    if yes(c.is_main) {
        return Some(Refusal::Main);
    }
    let Some(record) = &c.record else {
        return Some(Refusal::NotListed);
    };
    if record.bare {
        return Some(Refusal::Main);
    }
    if record.prunable || no(c.exists) {
        return Some(Refusal::Gone);
    }
    if let Some(why) = &record.locked {
        return Some(Refusal::Locked(why.clone()));
    }
    if yes(c.is_link) {
        return Some(Refusal::Link);
    }
    if no(c.right_repo) {
        return Some(Refusal::OtherRepo);
    }
    if yes(c.open_here) {
        return Some(Refusal::Open);
    }
    if let Some(s) = &c.state {
        let unsaved = s.changed + s.untracked;
        if unsaved > 0 {
            return Some(Refusal::Unsaved(unsaved));
        }
        if let Some(n @ 1..) = s.hidden {
            return Some(Refusal::Hidden(n));
        }
        if yes(s.under_way) {
            return Some(Refusal::UnderWay);
        }
        if let Some(n @ 1..) = s.only_here {
            return Some(Refusal::OnlyHere(n));
        }
    }
    if let Some(w) = &c.walk {
        if w.repo_inside {
            return Some(Refusal::RepoInside);
        }
        if w.links_out {
            return Some(Refusal::LinksOut);
        }
    }
    let places_known = no(c.is_main)
        && yes(c.exists)
        && no(c.is_link)
        && yes(c.right_repo)
        && no(c.open_here)
        && record.branch.is_none() == record.detached;
    let state_known = c.state.as_ref().is_some_and(|s| {
        s.only_here == Some(0)
            && no(s.under_way)
            && s.hidden == Some(0)
            && s.detached == record.detached
    });
    let walk_known = c.walk.is_some_and(|w| !w.unreadable);
    (!(places_known && state_known && walk_known)).then_some(Refusal::NotRead)
}

/// What the question says under the path: what is deleted, what stays, and the ignored files that go too.
pub fn removal_words(c: &Checked) -> String {
    let branch = c.record.as_ref().and_then(|r| r.branch.as_deref());
    let mut words = match branch {
        Some(b) => format!(
            "The folder is deleted from disk. The branch {} stays.",
            clean_text(short_ref(b), NAME_MAX)
        ),
        None => "The folder is deleted from disk. Its commits stay on their other branches.".into(),
    };
    if let Some(s) = c.state.as_ref().filter(|s| !s.ignored.is_empty()) {
        words.push_str("\nIgnored files go too: ");
        words.push_str(&some_of(&s.ignored));
    }
    words
}

/// "target", "target and .env", "target, .env and 3 more".
fn some_of(names: &[String]) -> String {
    let named: Vec<String> = names
        .iter()
        .take(IGNORED_NAMED)
        .map(|n| clean_text(n.trim_end_matches('/'), NAME_MAX))
        .collect();
    match names.len() - named.len() {
        0 => named.join(" and "),
        rest => format!("{} and {rest} more", named.join(", ")),
    }
}

/// The records of `git worktree list --porcelain -z`, the main checkout first. `None` on anything not understood, on a
/// cut answer, and on a path or branch that is not UTF-8 (the runner reads such bytes as U+FFFD).
pub fn parse_list(out: &str) -> Option<Vec<TreeRecord>> {
    // Every field ends with a NUL and every record with one more.
    let body = out.strip_suffix("\0\0")?;
    body.split("\0\0").map(parse_record).collect()
}

fn parse_record(text: &str) -> Option<TreeRecord> {
    let mut fields = text.split('\0');
    let path = fields.next()?.strip_prefix("worktree ")?;
    if path.is_empty() || path.contains('\u{FFFD}') {
        return None;
    }
    let mut r = TreeRecord {
        path: path.to_string(),
        ..TreeRecord::default()
    };
    for f in fields {
        let (key, value) = match f.split_once(' ') {
            Some((k, v)) => (k, Some(v)),
            None => (f, None),
        };
        match (key, value) {
            ("HEAD", Some(id)) if is_commit_id(id) => r.head = id.to_string(),
            ("branch", Some(b)) if !b.is_empty() && !b.contains('\u{FFFD}') => {
                r.branch = Some(b.to_string());
            }
            ("bare", None) => r.bare = true,
            ("detached", None) => r.detached = true,
            ("locked", why) => r.locked = Some(why.unwrap_or_default().to_string()),
            ("prunable", _) => r.prunable = true,
            _ => return None,
        }
    }
    let whole = r.bare || !r.head.is_empty();
    (whole && !(r.detached && r.branch.is_some())).then_some(r)
}

/// A whole commit id, SHA-1 or SHA-256.
fn is_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What `git status --porcelain=v2 -z --branch --untracked-files=all --ignored=matching` says. It must be `matching`:
/// with a plain `--ignored` git then names every file of a build folder one by one, not the folder. `None` on anything not understood, on an answer
/// without its branch lines (an empty one is no clean worktree), and on a name that is not UTF-8.
pub fn parse_state(out: &str) -> Option<State> {
    if out.contains('\u{FFFD}') {
        return None;
    }
    let mut s = State::default();
    let (mut oid, mut head) = (false, false);
    let mut fields = out.strip_suffix('\0')?.split('\0');
    while let Some(f) = fields.next() {
        let (kind, rest) = f.split_once(' ')?;
        // How many fields stand before the path.
        let before = match kind {
            "#" => {
                // Git may add header lines; only these two are needed.
                if rest.starts_with("branch.oid ") {
                    oid = true;
                } else if let Some(name) = rest.strip_prefix("branch.head ") {
                    head = true;
                    s.detached = name == "(detached)";
                }
                continue;
            }
            "1" => 7,
            "2" => 8,
            "u" => 9,
            "?" | "!" => 0,
            _ => return None,
        };
        let path = rest.splitn(before + 1, ' ').nth(before)?;
        if path.is_empty() {
            return None;
        }
        match kind {
            "?" => s.untracked += 1,
            "!" => s.ignored.push(path.to_string()),
            _ => s.changed += 1,
        }
        // A rename's old path is a field of its own.
        if kind == "2" && fields.next()?.is_empty() {
            return None;
        }
    }
    (oid && head).then_some(s)
}

/// The branch a new branch of this name cannot stand beside: the same name, the same but for letter case (one file on
/// Windows and macOS), or one that is a folder of the other (`a` against `a/b`).
pub fn branch_clash<'a>(name: &str, branches: &'a [String]) -> Option<&'a str> {
    let below = |child: &str, parent: &str| {
        child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    let name = name.to_lowercase();
    branches.iter().map(String::as_str).find(|b| {
        let b = b.to_lowercase();
        b == name || below(&b, &name) || below(&name, &b)
    })
}

/// Why a new branch cannot have this name: what [`branch_clash`] found.
pub fn clash_words(name: &str, other: &str) -> String {
    if other == name {
        "A branch with this name exists already.".into()
    } else {
        format!("The branch {} is in the way.", clean_text(other, NAME_MAX))
    }
}

/// A branch's name as one safe folder name: letters, digits, `.`, `_` and `-` stay and all else is a `-`, with no dot
/// or dash at either end, no Windows device name and at most [`FOLDER_MAX`] letters.
pub fn folder_name(branch: &str) -> String {
    let edge = ['.', '-'];
    let safe: String = branch
        .chars()
        .map(|c| match c {
            '.' | '_' | '-' => c,
            c if c.is_ascii_digit() || c.is_alphabetic() => c,
            _ => '-',
        })
        .collect();
    let cut: String = safe
        .trim_matches(edge)
        .chars()
        .take(FOLDER_MAX)
        .collect::<String>()
        .trim_end_matches(edge)
        .to_string();
    if cut.is_empty() {
        "worktree".into()
    } else if is_device_name(&cut) {
        format!("w-{cut}")
    } else {
        cut
    }
}

/// The folder a new worktree for `branch` gets: a taken name gets `-2`, `-3` and so on.
pub fn free_folder(place: &Place, branch: &str) -> PathBuf {
    let first = format!("{}{}", place.prefix, folder_name(branch));
    let mut name = first.clone();
    let mut n = 1u32;
    while is_taken(place, &name) {
        n += 1;
        name = format!("{first}-{n}");
    }
    place.dir.join(name)
}

fn is_taken(place: &Place, name: &str) -> bool {
    let name = name.to_lowercase();
    place.taken.iter().any(|t| t.to_lowercase() == name)
}

/// The branch name the sheet starts with: `work-1`, or the first number free as a branch and as a folder.
pub fn default_branch(branches: &[String], place: &Place) -> String {
    let mut n = 1u32;
    loop {
        let name = format!("work-{n}");
        let folder = format!("{}{name}", place.prefix);
        if branch_clash(&name, branches).is_none() && !is_taken(place, &folder) {
            return name;
        }
        n += 1;
    }
}

/// A ref as it is read: `main`, `origin/main`, or the first seven letters of a commit id.
pub fn short_ref(rev: &str) -> &str {
    match rev
        .strip_prefix("refs/heads/")
        .or_else(|| rev.strip_prefix("refs/remotes/"))
    {
        Some(name) => name,
        // Ascii only, so the cut is between letters.
        None if is_commit_id(rev) => &rev[..7],
        None => rev,
    }
}

/// A base's label for the segmented control: a long name loses its middle, as the ends tell two branches apart.
pub fn segment_label(name: &str) -> String {
    let name = clean_text(name, crate::git_marks::BRANCH_MAX);
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= LABEL_MAX {
        return name;
    }
    let tail = (LABEL_MAX - 1) / 2;
    let head = LABEL_MAX - 1 - tail;
    let head: String = letters[..head].iter().collect();
    let tail: String = letters[letters.len() - tail..].iter().collect();
    format!("{head}\u{2026}{tail}")
}

/// Whether `child` is `parent` or below it, by the text alone: any letter case, either slash, with or without
/// `\\?\`, `.` and `..` worked out. Case never tells two folders apart, on macOS and Linux too: a tab in `/r/Work`
/// then guards `/r/work` as well, which is the safe way round.
pub fn is_inside(child: &str, parent: &str) -> bool {
    let parent = parts(parent);
    !parent.is_empty() && parts(child).starts_with(&parent)
}

/// A path's parts for comparing. A `..` never goes above the drive or the root.
fn parts(path: &str) -> Vec<String> {
    let key = open_folder_key(path).to_lowercase();
    let mut out: Vec<String> = Vec::new();
    if key.starts_with('/') {
        out.push("/".into());
    }
    for p in key.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| l != "/" && !l.ends_with(':')) {
                    out.pop();
                }
            }
            p => out.push(p.to_string()),
        }
    }
    out
}

/// Whether a Windows link or junction that holds `target` leads out of `root`, by the text alone. `link_dir` is the
/// folder the link is in, not the link itself: a relative target starts there. A form that is
/// not known (a volume id, `C:name`, a space at an end) counts as out.
#[cfg_attr(not(windows), allow(dead_code))] // only Windows' git goes through a link when it deletes
pub fn link_leads_out(link_dir: &str, target: &str, root: &str) -> bool {
    let target = target.replace('/', r"\");
    if target.is_empty() || target.trim() != target {
        return true;
    }
    let on_drive = |t: &str| {
        let b = t.as_bytes();
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
    };
    let plain = target
        .strip_prefix(r"\\?\")
        .or_else(|| target.strip_prefix(r"\??\"));
    let place = match plain {
        Some(p) if on_drive(p) => p.to_string(),
        Some(p) => match p.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => return true,
        },
        None if on_drive(&target) || target.starts_with('\\') => target.clone(),
        None if target.contains(':') => return true,
        None => format!(r"{link_dir}\{target}"),
    };
    !is_inside(&place, root)
}

/// The repository's folder name for a path at or below `<repo>/.claude/worktrees/<name>`, from the text alone. In a
/// worktree of a worktree the outer repository counts.
pub fn worktree_of(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    parts.windows(4).find_map(|w| {
        let ours = w[1].eq_ignore_ascii_case(".claude") && w[2].eq_ignore_ascii_case("worktrees");
        (ours && !w[0].ends_with(':') && w[0] != "?").then_some(w[0])
    })
}

/// A folder's size: "1.2 GB", "340 MB", "under 1 MB".
pub fn size_words(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    let mb = bytes.saturating_add(MB / 2) / MB;
    if bytes < MB {
        "under 1 MB".into()
    } else if mb < 1000 {
        format!("{mb} MB")
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

/// When a worktree was last used, from the seconds since then: "used 3 days ago".
pub fn age_words(secs: u64) -> String {
    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;
    let ago = |n: u64, one: &str| {
        let s = if n == 1 { "" } else { "s" };
        format!("used {n} {one}{s} ago")
    };
    match secs {
        0..HOUR => "used just now".into(),
        HOUR..DAY => ago(secs / HOUR, "hour"),
        _ => match secs / DAY {
            d @ 0..60 => ago(d, "day"),
            d @ 60..730 => ago(d / 30, "month"),
            d => ago(d / 365, "year"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "9711d5d7f10006fbb9c2c01dccb5f21eceb12628";

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    fn place(prefix: &str, taken: &[&str]) -> Place {
        Place {
            dir: PathBuf::from("trees"),
            prefix: prefix.into(),
            taken: strings(taken),
        }
    }

    // ---- git worktree list ----

    #[test]
    fn the_list_is_read_with_the_main_checkout_first() {
        let out = format!(
            "worktree C:/r\0HEAD {ID}\0branch refs/heads/main\0\0\
             worktree C:/r/a b\0HEAD {ID}\0branch refs/heads/feat/x\0locked why\ntwo\0\0\
             worktree C:/r/w2\0HEAD {ID}\0detached\0locked\0\0\
             worktree C:/r/w3\0HEAD {ID}\0detached\0prunable gitdir file points to nowhere\0\0"
        );
        let l = parse_list(&out).unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!(
            l[0],
            TreeRecord {
                path: "C:/r".into(),
                head: ID.into(),
                branch: Some("refs/heads/main".into()),
                ..TreeRecord::default()
            }
        );
        assert_eq!(l[1].path, "C:/r/a b");
        assert_eq!(l[1].locked.as_deref(), Some("why\ntwo"));
        assert!(l[2].detached && l[2].branch.is_none());
        assert_eq!(l[2].locked.as_deref(), Some(""));
        assert!(l[3].prunable && l[3].locked.is_none());
    }

    #[test]
    fn a_bare_main_repository_is_read() {
        let l = parse_list("worktree /r.git\0bare\0\0").unwrap();
        assert!(l[0].bare && l[0].head.is_empty());
    }

    #[test]
    fn a_list_that_is_not_understood_is_no_list() {
        let good = format!("worktree /r\0HEAD {ID}\0detached\0\0");
        assert!(parse_list(&good).is_some());
        for bad in [
            String::new(),
            "junk".into(),
            // Cut short, or lines instead of NULs.
            good[..good.len() - 1].to_string(),
            good.replace('\0', "\n"),
            "worktree /r\0\0".into(),
            "worktree \0bare\0\0".into(),
            good.replace("detached", "novel thing"),
            good.replace(ID, "12ab"),
            good.replace("detached", "detached\0branch refs/heads/a"),
            good.replace("/r", "/r\u{FFFD}"),
            good.replace("detached", "branch refs/heads/\u{FFFD}"),
        ] {
            assert_eq!(parse_list(&bad), None, "{bad:?}");
        }
    }

    // ---- git status ----

    const HEADERS: &str = "# branch.oid 9711d5d7\0# branch.head main\0";

    fn state(entries: &str) -> Option<State> {
        parse_state(&format!("{HEADERS}{entries}"))
    }

    #[test]
    fn every_kind_of_entry_is_counted() {
        let s = state(
            "1 .M N... 100644 100644 100644 1111 1111 a file\0\
             2 R. N... 100644 100644 100644 1111 1111 R100 new name\0old name\0\
             u UU N... 100644 100644 100644 100644 1111 2222 3333 both\0\
             ? new one\0! target/\0! a b/.env\0",
        )
        .unwrap();
        assert_eq!((s.changed, s.untracked), (3, 1));
        assert_eq!(s.ignored, ["target/", "a b/.env"]);
        assert!(!s.detached);
        // The other reads fill these; until then nothing is claimed.
        assert_eq!((s.only_here, s.under_way, s.hidden), (None, None, None));
    }

    #[test]
    fn a_renames_old_name_is_never_read_as_an_entry() {
        let two = "2 R. N... 100644 100644 100644 1111 1111 R100 new\0? old\0";
        let s = state(two).unwrap();
        assert_eq!((s.changed, s.untracked), (1, 0));
        // Without its old name the answer is cut.
        assert_eq!(state(&two.replace("? old\0", "")), None);
    }

    #[test]
    fn a_clean_and_a_detached_worktree_are_read() {
        assert_eq!(state(""), Some(State::default()));
        let s = parse_state("# branch.oid 97\0# branch.head (detached)\0# stash 2\0").unwrap();
        assert!(s.detached);
    }

    #[test]
    fn a_status_that_is_not_understood_is_never_a_clean_one() {
        for bad in [
            "",
            "\0",
            "# branch.head main\0",
            "# branch.oid 97\0",
            "fatal: not a git repository\0",
        ] {
            assert_eq!(parse_state(bad), None, "{bad:?}");
        }
        for bad in [
            "x what\0",
            "? \0",
            "?\0",
            "1 .M N... 100644 a\0",
            "? cut",
            "? a\u{FFFD}\0",
            "\0",
        ] {
            assert_eq!(state(bad), None, "{bad:?}");
        }
    }

    // ---- refusals ----

    fn good() -> Checked {
        Checked {
            record: Some(TreeRecord {
                path: "/r/w".into(),
                head: ID.into(),
                branch: Some("refs/heads/feat/x".into()),
                ..TreeRecord::default()
            }),
            is_main: Some(false),
            exists: Some(true),
            is_link: Some(false),
            right_repo: Some(true),
            open_here: Some(false),
            state: Some(State {
                only_here: Some(0),
                under_way: Some(false),
                hidden: Some(0),
                ..State::default()
            }),
            walk: Some(Walk::default()),
        }
    }

    fn after(change: impl FnOnce(&mut Checked)) -> Option<Refusal> {
        let mut c = good();
        change(&mut c);
        refusal(&c)
    }

    fn rec(c: &mut Checked) -> &mut TreeRecord {
        c.record.as_mut().unwrap()
    }

    fn st(c: &mut Checked) -> &mut State {
        c.state.as_mut().unwrap()
    }

    fn wk(c: &mut Checked) -> &mut Walk {
        c.walk.as_mut().unwrap()
    }

    #[test]
    fn each_reason_alone_refuses() {
        assert_eq!(refusal(&good()), None);
        let cases: [(Option<Refusal>, Refusal); 17] = [
            (after(|c| c.record = None), Refusal::NotListed),
            (after(|c| c.is_main = Some(true)), Refusal::Main),
            (after(|c| rec(c).bare = true), Refusal::Main),
            (after(|c| rec(c).prunable = true), Refusal::Gone),
            (after(|c| c.exists = Some(false)), Refusal::Gone),
            (
                after(|c| rec(c).locked = Some("usb".into())),
                Refusal::Locked("usb".into()),
            ),
            (after(|c| c.is_link = Some(true)), Refusal::Link),
            (after(|c| c.right_repo = Some(false)), Refusal::OtherRepo),
            (after(|c| c.open_here = Some(true)), Refusal::Open),
            (after(|c| st(c).changed = 1), Refusal::Unsaved(1)),
            (after(|c| st(c).untracked = 2), Refusal::Unsaved(2)),
            (after(|c| st(c).hidden = Some(2)), Refusal::Hidden(2)),
            (after(|c| st(c).under_way = Some(true)), Refusal::UnderWay),
            (after(|c| st(c).only_here = Some(3)), Refusal::OnlyHere(3)),
            (after(|c| wk(c).repo_inside = true), Refusal::RepoInside),
            (after(|c| wk(c).links_out = true), Refusal::LinksOut),
            (after(|c| wk(c).unreadable = true), Refusal::NotRead),
        ];
        for (got, want) in cases {
            assert_eq!(got, Some(want));
        }
    }

    #[test]
    fn anything_unknown_refuses() {
        assert_eq!(refusal(&Checked::default()), Some(Refusal::NotListed));
        let unread = [
            after(|c| c.is_main = None),
            after(|c| c.exists = None),
            after(|c| c.is_link = None),
            after(|c| c.right_repo = None),
            after(|c| c.open_here = None),
            after(|c| c.state = None),
            after(|c| st(c).under_way = None),
            after(|c| st(c).only_here = None),
            after(|c| st(c).hidden = None),
            after(|c| c.walk = None),
            // The list and the status do not agree, or the list named neither a branch nor a detached HEAD.
            after(|c| st(c).detached = true),
            after(|c| rec(c).branch = None),
        ];
        for (i, got) in unread.into_iter().enumerate() {
            assert_eq!(got, Some(Refusal::NotRead), "case {i}");
        }
    }

    #[test]
    fn a_known_reason_comes_before_an_unread_one() {
        let got = after(|c| {
            c.state = None;
            c.open_here = Some(true);
        });
        assert_eq!(got, Some(Refusal::Open));
        let got = after(|c| {
            c.walk = None;
            st(c).untracked = 1;
        });
        assert_eq!(got, Some(Refusal::Unsaved(1)));
    }

    #[test]
    fn a_clean_detached_worktree_and_ignored_files_do_not_refuse() {
        let got = after(|c| {
            rec(c).branch = None;
            rec(c).detached = true;
            st(c).detached = true;
            st(c).ignored = strings(&["target/"]);
        });
        assert_eq!(got, None);
    }

    #[test]
    fn a_refusal_says_why() {
        assert_eq!(
            Refusal::Unsaved(1).words(),
            "1 file is changed or new and not committed."
        );
        assert_eq!(Refusal::Unsaved(2).short(), "2 unsaved files");
        assert_eq!(
            Refusal::Hidden(2).words(),
            "2 files are marked so that git does not see changes in them."
        );
        assert_eq!(Refusal::Hidden(1).short(), "1 file git does not watch");
        assert_eq!(Refusal::OnlyHere(1).short(), "1 commit only here");
        assert_eq!(
            Refusal::Locked(String::new()).words(),
            "This worktree is locked."
        );
        assert_eq!(
            Refusal::Locked("on a\nstick".into()).words(),
            "This worktree is locked: on a stick"
        );
    }

    // ---- the question ----

    #[test]
    fn the_question_names_the_branch_and_the_ignored_files() {
        let words = |ignored: &[&str]| {
            let mut c = good();
            st(&mut c).ignored = strings(ignored);
            removal_words(&c)
        };
        let plain = "The folder is deleted from disk. The branch feat/x stays.";
        assert_eq!(words(&[]), plain);
        let with = |tail: &str| format!("{plain}\nIgnored files go too: {tail}");
        assert_eq!(words(&["target/"]), with("target"));
        assert_eq!(words(&["target/", ".env"]), with("target and .env"));
        assert_eq!(
            words(&["target/", ".env", "a", "b", "c"]),
            with("target, .env and 3 more")
        );
        // A name with a line break or a hidden letter cannot change what the question says.
        assert_eq!(words(&["a\nb\u{202e}c"]), with("a bc"));
    }

    #[test]
    fn a_detached_worktrees_question_names_no_branch() {
        let mut c = good();
        rec(&mut c).branch = None;
        assert_eq!(
            removal_words(&c),
            "The folder is deleted from disk. Its commits stay on their other branches."
        );
    }

    // ---- names ----

    #[test]
    fn a_branch_clashes_with_its_like_and_with_its_folders() {
        let b = strings(&["main", "feat/x", "Fix"]);
        assert_eq!(branch_clash("main", &b), Some("main"));
        assert_eq!(branch_clash("fix", &b), Some("Fix"));
        assert_eq!(branch_clash("feat", &b), Some("feat/x"));
        assert_eq!(branch_clash("feat/x/y", &b), Some("feat/x"));
        assert_eq!(branch_clash("MAIN/a", &b), Some("main"));
        for free in ["feat/y", "mainline", "feat/xy", "fea"] {
            assert_eq!(branch_clash(free, &b), None, "{free}");
        }
    }

    #[test]
    fn a_folder_name_is_one_safe_part() {
        for (branch, folder) in [
            ("feat/x", "feat-x"),
            ("work-1", "work-1"),
            ("CON", "w-CON"),
            ("con.txt", "w-con.txt"),
            ("../../up", "up"),
            (".git", "git"),
            ("v1.2.", "v1.2"),
            ("a b:c*d%e", "a-b-c-d-e"),
            ("bl\u{e5}b\u{e6}r/\u{f8}l", "bl\u{e5}b\u{e6}r-\u{f8}l"),
            ("\u{1f525}", "worktree"),
            ("", "worktree"),
        ] {
            assert_eq!(folder_name(branch), folder, "{branch}");
        }
        assert_eq!(folder_name(&"a".repeat(90)), "a".repeat(FOLDER_MAX));
        // The cut leaves no dash at the end.
        let long = format!("{}/{}", "a".repeat(FOLDER_MAX - 1), "b".repeat(9));
        assert_eq!(folder_name(&long), "a".repeat(FOLDER_MAX - 1));
    }

    #[test]
    fn a_taken_folder_gets_a_number() {
        let at = |p: &Place, b: &str| free_folder(p, b);
        let dir = PathBuf::from("trees");
        assert_eq!(at(&place("", &["other"]), "feat/x"), dir.join("feat-x"));
        assert_eq!(
            at(&place("", &["Feat-X", "feat-x-2"]), "feat/x"),
            dir.join("feat-x-3")
        );
        assert_eq!(at(&place("app-", &["x"]), "x"), dir.join("app-x"));
        assert_eq!(at(&place("app-", &["app-x"]), "x"), dir.join("app-x-2"));
    }

    #[test]
    fn the_first_name_is_free_as_a_branch_and_as_a_folder() {
        assert_eq!(default_branch(&[], &place("", &[])), "work-1");
        let b = strings(&["work-1", "work-3/a"]);
        assert_eq!(default_branch(&b, &place("", &["Work-2"])), "work-4");
        assert_eq!(default_branch(&[], &place("app-", &["work-1"])), "work-1");
        assert_eq!(
            default_branch(&[], &place("app-", &["app-work-1"])),
            "work-2"
        );
    }

    #[test]
    fn refs_and_labels_are_short() {
        assert_eq!(short_ref("refs/heads/feat/x"), "feat/x");
        assert_eq!(short_ref("refs/remotes/origin/main"), "origin/main");
        assert_eq!(short_ref(ID), "9711d5d");
        assert_eq!(short_ref("odd"), "odd");
        assert_eq!(segment_label("origin/main"), "origin/main");
        let long = segment_label("feature/very-long-branch-name-7");
        assert_eq!(long, "feature/v\u{2026}h-name-7");
        assert_eq!(long.chars().count(), LABEL_MAX);
    }

    // ---- places ----

    #[test]
    fn inside_is_told_from_beside() {
        for (child, parent) in [
            (r"C:\r\w", "C:/r/w"),
            (r"C:\R\W\src", "c:/r/w/"),
            (r"\\?\C:\r\w\src", r"C:\r\w"),
            (r"C:\r\x\..\w", r"C:\r\w"),
            ("/r/w/a", "/r/w"),
            ("/r/w", "/"),
            (r"C:\r", r"C:\"),
        ] {
            assert!(is_inside(child, parent), "{child} in {parent}");
        }
        for (child, parent) in [
            (r"C:\r\w2", r"C:\r\w"),
            (r"C:\r", r"C:\r\w"),
            (r"D:\r\w", r"C:\r\w"),
            ("/r/w/../x", "/r/w"),
            ("r/w", "/r/w"),
            ("/r/w", ""),
            ("", "/r/w"),
        ] {
            assert!(!is_inside(child, parent), "{child} in {parent}");
        }
    }

    #[test]
    fn a_link_that_leads_out_is_told() {
        let out = |target: &str| link_leads_out(r"C:\r\w\node", target, r"C:\r\w");
        for target in [
            r"C:\r\w\lib",
            r"\\?\C:\r\w\lib",
            r"\??\C:\r\w\lib",
            r"c:\R\W\lib\",
            r"..\lib",
            "../lib",
            "lib",
            r"C:\r\w",
        ] {
            assert!(!out(target), "{target}");
        }
        for target in [
            r"C:\r\w2",
            r"C:\r",
            r"\??\D:\r\w\lib",
            r"..\..\other",
            r"C:\r\w\..\other",
            r"\??\UNC\pc\share",
            r"\\pc\share",
            r"\??\Volume{1b3b1146-0000-0000-0000-100000000000}\",
            r"\\?\Volume{1b3b1146-0000-0000-0000-100000000000}\r\w",
            r"\r\w\lib",
            "C:lib",
            "lib:stream",
            r"C:\r\w ",
            "",
        ] {
            assert!(out(target), "{target}");
        }
        assert!(!link_leads_out("/r/w/a", "/r/w/b", "/r/w"));
        assert!(link_leads_out("/r/w/a", "/etc", "/r/w"));
    }

    #[test]
    fn a_worktree_folder_names_its_repository() {
        for path in [
            r"C:\code\App\.claude\worktrees\x",
            r"\\?\C:\code\App\.claude\worktrees\x\src",
            "/code/App/.claude/worktrees/x/",
            "/code/App/.claude/worktrees/x/.claude/worktrees/y",
        ] {
            assert_eq!(worktree_of(path), Some("App"), "{path}");
        }
        for path in [
            r"C:\code\App",
            "/code/App/.claude/worktrees",
            "/code/App/worktrees/x",
            r"C:\.claude\worktrees\x",
            "/.claude/worktrees/x",
            "",
        ] {
            assert_eq!(worktree_of(path), None, "{path}");
        }
    }

    // ---- words ----

    #[test]
    fn sizes_and_ages_read_plainly() {
        assert_eq!(size_words(0), "under 1 MB");
        assert_eq!(size_words(340_400_000), "340 MB");
        assert_eq!(size_words(999_600_000), "1.0 GB");
        assert_eq!(size_words(1_234_000_000), "1.2 GB");
        const DAY: u64 = 86_400;
        assert_eq!(age_words(59 * 60), "used just now");
        assert_eq!(age_words(3600), "used 1 hour ago");
        assert_eq!(age_words(DAY - 1), "used 23 hours ago");
        assert_eq!(age_words(DAY), "used 1 day ago");
        assert_eq!(age_words(59 * DAY), "used 59 days ago");
        assert_eq!(age_words(60 * DAY), "used 2 months ago");
        assert_eq!(age_words(729 * DAY), "used 24 months ago");
        assert_eq!(age_words(730 * DAY), "used 2 years ago");
    }
}
