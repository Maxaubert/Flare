//! The Files view's data: one folder's names at a time, the tree made of them, what git ignores in it, and the search
//! by name. No window, no process and no thread: every function that touches the disk is for a worker (rule 34).
//!
//! A place in the tree is a `rel`: the path from the root with `/` between the names on every system, `""` for the root
//! itself. [`place`] makes the real path of one. No link and no junction is ever opened as a folder, and a level is read
//! only where the file system says it lies under the root. The caller refuses a network folder before it comes here.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The most names read of one folder.
pub const LEVEL_MAX: usize = 5_000;
/// The most names one search looks at.
pub const WALK_MAX: usize = 200_000;
/// The longest one search takes.
pub const WALK_TIME: Duration = Duration::from_secs(10);
/// The most files one search shows.
pub const FOUND_MAX: usize = 500;
/// The most names kept of what git ignores. The ones past it are drawn as plain rows.
pub const IGNORED_MAX: usize = 200_000;

/// The closing row of a folder over [`LEVEL_MAX`].
pub const MORE_FILES: &str = "More files are in this folder but not shown.";

/// Why a folder's names could not be read: plain words for the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Gone,
    Denied,
    /// The folder is a link or a junction now.
    Link,
    Outside,
    /// A Mac: another disk (or a server) is mounted there.
    OtherDisk,
    Other(String),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Gone => f.write_str("The folder is gone."),
            Reason::Denied => f.write_str(if cfg!(target_os = "macos") {
                "Flare is not allowed to read this folder."
            } else {
                "Windows will not let Flare read this folder."
            }),
            Reason::Link => f.write_str("Flare does not open links to folders."),
            Reason::Outside => f.write_str("This folder is outside the folder of the tab."),
            Reason::OtherDisk => f.write_str("This folder is on another disk."),
            Reason::Other(m) => write!(f, "The folder could not be read ({m})."),
        }
    }
}

fn io_reason(e: &std::io::Error) -> Reason {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Reason::Gone,
        ErrorKind::PermissionDenied => Reason::Denied,
        other => Reason::Other(other.to_string()),
    }
}

/// One name in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// A real folder. A link to one is not.
    pub dir: bool,
    /// A link or a junction, whatever it points at.
    pub link: bool,
    /// The real name is not valid text, so `name` is not it: nothing can be done with this one.
    pub odd: bool,
}

/// The names of one folder: folders first, then by name without case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub entries: Vec<Entry>,
    /// The folder holds more than `entries`.
    pub more: bool,
    /// When the folder last changed, from before it was read: a change while it was read is seen by the next look.
    pub modified: Option<SystemTime>,
}

/// The real path of `rel` under `root`.
pub fn place(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    p.extend(rel.split('/').filter(|s| !s.is_empty()));
    p
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

/// The folder a place lies in and its own name.
pub fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

/// Git's own folder (or the file that stands for it in a worktree) is never listed or searched.
fn is_git(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
}

/// The disk a folder is on. Windows has no other disk below a folder without a junction, which is never opened.
#[cfg(unix)]
fn disk_of(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.dev()
}

#[cfg(not(unix))]
fn disk_of(_: &std::fs::Metadata) -> u64 {
    0
}

/// When the folder `rel` last changed, for the look that decides whether to read it again.
pub fn modified_at(root: &Path, rel: &str) -> Option<SystemTime> {
    let at = place(root, rel);
    let m = if rel.is_empty() {
        // The tab's folder itself may be a link.
        std::fs::metadata(at) // sync-ok: runs on a worker thread only
    } else {
        std::fs::symlink_metadata(at) // sync-ok: runs on a worker thread only
    };
    m.ok()?.modified().ok()
}

/// Reads the names of the folder `rel` under `root`. Refused when it is a link, or when the file system places it
/// outside the root: a folder that was changed for a junction since its row was made shows nothing.
pub fn list_level(root: &Path, rel: &str) -> Result<Level, Reason> {
    list_capped(root, rel, LEVEL_MAX)
}

fn list_capped(root: &Path, rel: &str, max: usize) -> Result<Level, Reason> {
    // sync-ok: runs on a worker thread only
    let root = std::fs::canonicalize(root).map_err(|e| io_reason(&e))?;
    let named = place(&root, rel);
    // sync-ok: runs on a worker thread only
    let meta = std::fs::symlink_metadata(&named).map_err(|e| io_reason(&e))?;
    if meta.file_type().is_symlink() {
        return Err(Reason::Link);
    }
    if !meta.is_dir() {
        return Err(Reason::Gone);
    }
    // sync-ok: runs on a worker thread only
    let dir = std::fs::canonicalize(&named).map_err(|e| io_reason(&e))?;
    if !dir.starts_with(&root) {
        return Err(Reason::Outside);
    }
    // sync-ok: runs on a worker thread only
    let top = std::fs::metadata(&root).map_err(|e| io_reason(&e))?;
    if disk_of(&top) != disk_of(&meta) {
        return Err(Reason::OtherDisk);
    }
    // sync-ok: runs on a worker thread only
    let names = std::fs::read_dir(&dir).map_err(|e| io_reason(&e))?;
    let mut entries: Vec<Entry> = Vec::new();
    let mut more = false;
    for e in names {
        // A folder that stops answering says so for ever: what came before it is shown.
        let Ok(e) = e else {
            more = true;
            break;
        };
        let raw = e.file_name();
        let name = raw.to_string_lossy();
        if is_git(&name) {
            continue;
        }
        if entries.len() >= max {
            more = true;
            break;
        }
        let kind = e.file_type().ok();
        entries.push(Entry {
            dir: kind.is_some_and(|t| t.is_dir()),
            link: kind.is_some_and(|t| t.is_symlink()),
            odd: raw.to_str().is_none(),
            name: name.into_owned(),
        });
    }
    entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase(), e.name.clone()));
    // Two odd names can read the same, and a row is known by its name: one row stands for them.
    let all = entries.len();
    let mut known = HashSet::new();
    entries.retain(|e| known.insert(e.name.clone()));
    more |= entries.len() < all;
    Ok(Level {
        entries,
        more,
        modified: meta.modified().ok(),
    })
}

/// What git ignores under the root ([`parse_ignored`]). A clone is cheap: each search takes one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ignored(Arc<HashSet<String>>);

impl Ignored {
    /// This place, or a folder above it, is ignored.
    pub fn has(&self, rel: &str) -> bool {
        let mut at = rel;
        while !at.is_empty() {
            if self.0.contains(at) {
                return true;
            }
            at = split(at).0;
        }
        false
    }

    /// This place itself is named. Enough where the folder above it is known not to be ignored.
    fn names(&self, rel: &str) -> bool {
        self.0.contains(rel)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Reads `git ls-files -z --others --ignored --exclude-standard --directory`, run in the root: places from the root with
/// a NUL after each, a folder with a `/` at its end. `./` says the root itself is ignored: that dims nothing.
pub fn parse_ignored(out: &str) -> Ignored {
    let names = out
        .split('\0')
        .map(|p| p.strip_suffix('/').unwrap_or(p))
        .filter(|p| !p.is_empty() && *p != ".")
        .take(IGNORED_MAX)
        .map(str::to_string)
        .collect();
    Ignored(Arc::new(names))
}

/// One row of the list: a file, a folder, or a line of plain words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The place. A note has the place of the folder it is about.
    pub rel: String,
    /// The name, or a note's words.
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub open: bool,
    pub link: bool,
    pub odd: bool,
    pub ignored: bool,
    /// Plain words, never picked: the folder holds more, or could not be read.
    pub note: bool,
}

/// The row of `selected`. When it has none (its folder is closed, the file is gone or hidden), the nearest folder above
/// it that has one.
pub fn row_of(rows: &[Row], selected: Option<&str>) -> Option<usize> {
    let mut at = selected?;
    while !at.is_empty() {
        if let Some(i) = rows.iter().position(|r| !r.note && r.rel == at) {
            return Some(i);
        }
        at = split(at).0;
    }
    None
}

/// The place `by` rows from `selected`, notes passed over, stopping at both ends. With nothing selected, the end the
/// step comes from. None for a list with no row to pick. Also for the rows of a search.
pub fn step_from(rows: &[Row], selected: Option<&str>, by: isize) -> Option<String> {
    let live: Vec<usize> = (0..rows.len()).filter(|i| !rows[*i].note).collect();
    let last = live.len().checked_sub(1)?;
    let now = row_of(rows, selected).and_then(|i| live.iter().position(|l| *l == i));
    let to = match now {
        Some(n) => n.saturating_add_signed(by).min(last),
        None if by < 0 => last,
        None => 0,
    };
    Some(rows[live[to]].rel.clone())
}

/// What Right or Left did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turn {
    Nothing,
    /// Another row is selected.
    Moved,
    /// This folder is open now: its names are to be read.
    Opened(String),
    /// The selected folder is closed now.
    Closed,
}

/// The tree of one tab's folder: the levels read so far, the open folders and the selected place. The selection is a
/// place, never a row number, so a level that is read again keeps it.
#[derive(Debug, Default)]
pub struct Tree {
    levels: HashMap<String, Result<Level, Reason>>,
    open: BTreeSet<String>,
    ignored: Ignored,
    selected: Option<String>,
}

impl Tree {
    /// A folder's names have been read (`""` is the root). What was open in a folder that is no longer there is
    /// forgotten. An answer for a folder that has gone since is dropped.
    pub fn set_level(&mut self, rel: &str, level: Result<Level, Reason>) {
        if !rel.is_empty() && !self.can_open(rel) {
            return;
        }
        if let Ok(l) = &level
            && !l.more
        {
            let dirs: HashSet<&str> = l
                .entries
                .iter()
                .filter(|e| e.dir)
                .map(|e| e.name.as_str())
                .collect();
            let gone: Vec<String> = self
                .levels
                .keys()
                .chain(&self.open)
                .filter(|k| {
                    let (up, name) = split(k);
                    !k.is_empty() && up == rel && !dirs.contains(name)
                })
                .cloned()
                .collect();
            for g in gone {
                self.forget(&g);
            }
        }
        self.levels.insert(rel.to_string(), level);
    }

    fn forget(&mut self, rel: &str) {
        let below = format!("{rel}/");
        let stays = |k: &String| k != rel && !k.starts_with(&below);
        self.levels.retain(|k, _| stays(k));
        self.open.retain(stays);
    }

    pub fn set_ignored(&mut self, ignored: Ignored) {
        self.ignored = ignored;
    }

    pub fn ignored(&self) -> &Ignored {
        &self.ignored
    }

    fn entry(&self, rel: &str) -> Option<&Entry> {
        let (up, name) = split(rel);
        let level = self.levels.get(up)?.as_ref().ok()?;
        level.entries.iter().find(|e| e.name == name)
    }

    fn can_open(&self, rel: &str) -> bool {
        self.entry(rel).is_some_and(|e| e.dir && !e.odd)
    }

    /// Opens a folder. True when it was closed: its names are to be read, also when they were read before (a closed
    /// folder is not looked at). False for a file, a link and a folder that is open.
    pub fn open(&mut self, rel: &str) -> bool {
        self.can_open(rel) && self.open.insert(rel.to_string())
    }

    /// Closes a folder. What was open inside it stays so for the next time; a selection inside it moves to it.
    pub fn close(&mut self, rel: &str) -> bool {
        if !self.open.remove(rel) {
            return false;
        }
        let below = format!("{rel}/");
        if self
            .selected
            .as_ref()
            .is_some_and(|s| s.starts_with(&below))
        {
            self.selected = Some(rel.to_string());
        }
        true
    }

    /// The root and every open folder whose rows show, each with its time when it was read (None: not read yet, or it
    /// could not be). These are the folders to look at for a change.
    pub fn open_levels(&self) -> Vec<(String, Option<SystemTime>)> {
        let shows = |rel: &str| {
            let mut at = rel;
            while !at.is_empty() {
                if !self.open.contains(at) {
                    return false;
                }
                at = split(at).0;
            }
            true
        };
        std::iter::once("")
            .chain(self.open.iter().map(String::as_str).filter(|r| shows(r)))
            .map(|rel| {
                let level = self.levels.get(rel).and_then(|l| l.as_ref().ok());
                (rel.to_string(), level.and_then(|l| l.modified))
            })
            .collect()
    }

    /// The rows, top to bottom. `hide_ignored` leaves out what git ignores; else such a row says so.
    pub fn rows(&self, hide_ignored: bool) -> Vec<Row> {
        let mut out = Vec::new();
        self.fill("", 0, false, hide_ignored, &mut out);
        out
    }

    fn fill(&self, rel: &str, depth: usize, dim: bool, hide: bool, out: &mut Vec<Row>) {
        let note = |words: String| Row {
            rel: rel.to_string(),
            name: words,
            depth,
            note: true,
            ..Row::default()
        };
        let level = match self.levels.get(rel) {
            None => return,
            Some(Err(r)) => {
                out.push(note(r.to_string()));
                return;
            }
            Some(Ok(l)) => l,
        };
        for e in &level.entries {
            let at = join(rel, &e.name);
            let ignored = dim || self.ignored.names(&at);
            if ignored && hide {
                continue;
            }
            let open = e.dir && self.open.contains(&at);
            out.push(Row {
                rel: at.clone(),
                name: e.name.clone(),
                depth,
                dir: e.dir,
                open,
                link: e.link,
                odd: e.odd,
                ignored,
                note: false,
            });
            if open {
                self.fill(&at, depth + 1, ignored, hide, out);
            }
        }
        if level.more {
            out.push(note(MORE_FILES.to_string()));
        }
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn select(&mut self, rel: &str) {
        self.selected = Some(rel.to_string());
    }

    /// Down (`by` over 0) or up. `rows` are the rows on show, as in the other moves. True when the selection moved.
    pub fn step(&mut self, rows: &[Row], by: isize) -> bool {
        let to = step_from(rows, self.selected(), by);
        self.go(to)
    }

    /// Page Down or Page Up: one row less than the view holds, so the last row stays in sight.
    pub fn page(&mut self, rows: &[Row], view_rows: usize, down: bool) -> bool {
        let by = isize::try_from(view_rows.saturating_sub(1).max(1)).unwrap_or(isize::MAX);
        self.step(rows, if down { by } else { -by })
    }

    pub fn home(&mut self, rows: &[Row]) -> bool {
        self.go(step_from(rows, None, 1))
    }

    pub fn end(&mut self, rows: &[Row]) -> bool {
        self.go(step_from(rows, None, -1))
    }

    fn go(&mut self, to: Option<String>) -> bool {
        let moved = to.is_some() && to != self.selected;
        if moved {
            self.selected = to;
        }
        moved
    }

    fn moved(&mut self, to: Option<String>) -> Turn {
        if self.go(to) {
            Turn::Moved
        } else {
            Turn::Nothing
        }
    }

    /// Right: opens the selected folder, or goes to the first row of one that is open.
    pub fn right(&mut self, rows: &[Row]) -> Turn {
        let Some(i) = row_of(rows, self.selected()) else {
            let first = step_from(rows, None, 1);
            return self.moved(first);
        };
        let row = &rows[i];
        if row.open {
            let inside = rows.get(i + 1).filter(|r| !r.note && r.depth > row.depth);
            return self.moved(inside.map(|r| r.rel.clone()));
        }
        if self.open(&row.rel) {
            self.select(&row.rel);
            return Turn::Opened(row.rel.clone());
        }
        Turn::Nothing
    }

    /// Left: closes the selected folder, or goes to the folder the row lies in.
    pub fn left(&mut self, rows: &[Row]) -> Turn {
        let Some(i) = row_of(rows, self.selected()) else {
            let first = step_from(rows, None, 1);
            return self.moved(first);
        };
        let row = &rows[i];
        if row.open && self.close(&row.rel) {
            self.select(&row.rel);
            return Turn::Closed;
        }
        let up = split(&row.rel).0;
        self.moved((!up.is_empty()).then(|| up.to_string()))
    }
}

/// The caps of one search.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub time: Duration,
    pub found: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: WALK_MAX,
            time: WALK_TIME,
            found: FOUND_MAX,
        }
    }
}

/// Why a search does not show everything: its closing line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum More {
    /// More files match than this many.
    Results(usize),
    TooBig,
    /// Folders were left out (`skip`), may not be read, or are on another disk.
    Skipped,
}

impl fmt::Display for More {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            More::Results(n) => write!(f, "Only the first {n} are shown."),
            More::TooBig => f.write_str("The folder is too big to search all of it."),
            More::Skipped => f.write_str("Some folders were not searched."),
        }
    }
}

/// The files a search found, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub rows: Vec<Row>,
    pub more: Option<More>,
}

/// What was typed, ready to compare.
struct Query {
    whole: String,
    words: Vec<String>,
    /// It holds a slash of either kind: compared with the place, not the name.
    path: bool,
}

impl Query {
    /// None when nothing but spaces was typed.
    fn of(text: &str) -> Option<Query> {
        let whole = text.trim().to_lowercase().replace('\\', "/");
        let words: Vec<String> = whole.split_whitespace().map(str::to_string).collect();
        (!words.is_empty()).then(|| Query {
            path: whole.contains('/'),
            whole,
            words,
        })
    }

    /// How well a file matches, 0 the best: the whole name, the start of it, any part of it.
    fn rank(&self, name: &str, rel: &str) -> Option<u8> {
        let hay = if self.path { rel } else { name }.to_lowercase();
        if !self.words.iter().all(|w| hay.contains(w.as_str())) {
            None
        } else if hay == self.whole {
            Some(0)
        } else if self.words.first().is_some_and(|w| hay.starts_with(w)) {
            Some(1)
        } else {
            Some(2)
        }
    }
}

/// One found file. The order of the fields is the order of the list: the better match, then what git does not ignore,
/// then the shorter place.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Hit {
    rank: u8,
    ignored: bool,
    len: usize,
    rel: String,
    link: bool,
}

/// The best `max` hits so far. Never holds much more than that, however many files match.
struct Hits {
    max: usize,
    list: Vec<Hit>,
    over: bool,
}

impl Hits {
    fn add(&mut self, hit: Hit) {
        self.list.push(hit);
        if self.list.len() >= self.max.saturating_mul(2).max(64) {
            self.trim();
        }
    }

    fn trim(&mut self) {
        self.list.sort_unstable();
        self.over |= self.list.len() > self.max;
        self.list.truncate(self.max);
    }
}

/// Finds files by name in the whole folder `root`. Each word of `query` must be in the name, case ignored; a query with
/// a slash is compared with the path from the root. What git ignores is looked at last, so a big build folder never uses
/// up the caps, and with `hide` not at all. A link is a file here: it is found and never followed. `skip` leaves out a
/// folder by its real path. None when `stale` says a newer search is wanted.
pub fn walk(
    root: &Path,
    query: &str,
    ignored: &Ignored,
    hide: bool,
    skip: &dyn Fn(&Path) -> bool,
    limits: Limits,
    stale: &dyn Fn() -> bool,
) -> Option<Found> {
    let Some(q) = Query::of(query) else {
        return Some(Found::default());
    };
    let began = Instant::now();
    // sync-ok: runs on a worker thread only
    let Ok(root) = std::fs::canonicalize(root) else {
        return Some(Found::default());
    };
    // sync-ok: runs on a worker thread only
    let Ok(top) = std::fs::metadata(&root) else {
        return Some(Found::default());
    };
    let mut first = VecDeque::from([String::new()]);
    let mut last = VecDeque::new();
    let mut hits = Hits {
        max: limits.found,
        list: Vec::new(),
        over: false,
    };
    let (mut seen, mut skipped, mut too_big) = (0usize, false, false);
    'walk: loop {
        let (rel, dim) = match (first.pop_front(), last.is_empty()) {
            (Some(rel), _) => (rel, false),
            (None, false) => (last.pop_front().unwrap_or_default(), true),
            (None, true) => break,
        };
        if stale() {
            return None;
        }
        if began.elapsed() >= limits.time {
            too_big = true;
            break;
        }
        let dir = place(&root, &rel);
        if !rel.is_empty() {
            if skip(&dir) {
                skipped = true;
                continue;
            }
            // Asked again: it may have become a link since its name was read.
            // sync-ok: runs on a worker thread only
            let Ok(m) = std::fs::symlink_metadata(&dir) else {
                continue;
            };
            if !m.is_dir() {
                continue;
            }
            if disk_of(&m) != disk_of(&top) {
                skipped = true;
                continue;
            }
        }
        // sync-ok: runs on a worker thread only
        let Ok(names) = std::fs::read_dir(&dir) else {
            skipped = true;
            continue;
        };
        for e in names {
            let Ok(e) = e else {
                skipped = true;
                break;
            };
            seen += 1;
            if seen > limits.entries {
                too_big = true;
                break 'walk;
            }
            if seen.is_multiple_of(256) {
                if stale() {
                    return None;
                }
                if began.elapsed() >= limits.time {
                    too_big = true;
                    break 'walk;
                }
            }
            let Ok(kind) = e.file_type() else {
                continue;
            };
            let raw = e.file_name();
            // A name that is not valid text cannot be opened by its row.
            let Some(name) = raw.to_str() else {
                skipped |= kind.is_dir();
                continue;
            };
            if is_git(name) {
                continue;
            }
            let at = join(&rel, name);
            let dim = dim || ignored.names(&at);
            if dim && hide {
                continue;
            }
            if kind.is_dir() {
                if dim {
                    last.push_back(at);
                } else {
                    first.push_back(at);
                }
            } else if let Some(rank) = q.rank(name, &at) {
                hits.add(Hit {
                    rank,
                    ignored: dim,
                    len: at.chars().count(),
                    rel: at,
                    link: kind.is_symlink(),
                });
            }
        }
    }
    hits.trim();
    let more = if too_big {
        Some(More::TooBig)
    } else if hits.over {
        Some(More::Results(limits.found))
    } else {
        skipped.then_some(More::Skipped)
    };
    let rows = hits
        .list
        .into_iter()
        .map(|h| Row {
            name: split(&h.rel).1.to_string(),
            rel: h.rel,
            link: h.link,
            ignored: h.ignored,
            ..Row::default()
        })
        .collect();
    Some(Found { rows, more })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A folder with these files (`a/b.txt`) and folders (`a/`).
    fn folder(places: &[&str]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for p in places {
            let at = place(d.path(), p);
            if p.ends_with('/') {
                std::fs::create_dir_all(at).unwrap();
            } else {
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, b"x").unwrap();
            }
        }
        d
    }

    /// A link to a folder. On Windows a junction where the system gives no right to make a symbolic link. False: none
    /// could be made.
    fn link_dir(to: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(to, at).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(to, at).is_ok()
                || std::process::Command::new("cmd.exe")
                    .args(["/c", "mklink", "/J"])
                    .arg(at)
                    .arg(to)
                    .output()
                    .is_ok_and(|o| o.status.success())
        }
    }

    fn names(l: &Level) -> Vec<&str> {
        l.entries.iter().map(|e| e.name.as_str()).collect()
    }

    /// The tree with these folders read and open.
    fn tree(root: &Path, open: &[&str]) -> Tree {
        let mut t = Tree::default();
        t.set_level("", list_level(root, ""));
        for rel in open {
            assert!(t.open(rel), "{rel}");
            t.set_level(rel, list_level(root, rel));
        }
        t
    }

    fn rels(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.rel.as_str()).collect()
    }

    fn find_in(root: &Path, query: &str, ignored: &Ignored, hide: bool, limits: Limits) -> Found {
        walk(root, query, ignored, hide, &|_| false, limits, &|| false).unwrap()
    }

    fn find(root: &Path, query: &str) -> Vec<String> {
        let f = find_in(root, query, &Ignored::default(), false, Limits::default());
        assert_eq!(f.more, None);
        f.rows.into_iter().map(|r| r.rel).collect()
    }

    #[test]
    fn folders_come_first_and_names_ignore_case() {
        let d = folder(&["b.txt", "A.txt", "c.txt", "Zoo/", "art/"]);
        let l = list_level(d.path(), "").unwrap();
        assert_eq!(names(&l), ["art", "Zoo", "A.txt", "b.txt", "c.txt"]);
        assert_eq!(
            l.entries.iter().map(|e| e.dir).collect::<Vec<_>>(),
            [true, true, false, false, false]
        );
        assert!(!l.more && l.modified.is_some());
        assert_eq!(l.modified, modified_at(d.path(), ""));
        assert_eq!(list_level(d.path(), "gone"), Err(Reason::Gone));
        assert_eq!(list_level(d.path(), "b.txt"), Err(Reason::Gone));
    }

    #[test]
    fn the_git_folder_is_left_out() {
        let d = folder(&[".git/config", ".gitignore", "a.txt"]);
        assert_eq!(
            names(&list_level(d.path(), "").unwrap()),
            [".gitignore", "a.txt"]
        );
        assert!(find(d.path(), "config").is_empty(), "nor searched");
    }

    #[test]
    fn a_link_or_junction_is_a_row_that_never_opens() {
        let out = folder(&["secret.txt"]);
        let d = folder(&["in/a.txt"]);
        if !link_dir(out.path(), &d.path().join("out")) {
            return; // the system gives no right to make a link
        }
        let mut t = tree(d.path(), &[]);
        let rows = t.rows(false);
        let link = rows.iter().find(|r| r.rel == "out").unwrap();
        assert!(link.link && !link.dir);
        assert!(!t.open("out"));
        t.select("out");
        assert_eq!(t.right(&rows), Turn::Nothing);
        assert_eq!(list_level(d.path(), "out"), Err(Reason::Link));
        assert!(find(d.path(), "secret").is_empty(), "a search passes it by");
        // A folder on show that is changed for a link inside another folder.
        assert!(link_dir(out.path(), &d.path().join("in").join("deep")));
        assert_eq!(list_level(d.path(), "in/deep"), Err(Reason::Link));
    }

    #[test]
    fn a_level_outside_the_root_is_refused() {
        let d = folder(&["root/a.txt", "beside/b.txt"]);
        let root = d.path().join("root");
        assert_eq!(list_level(&root, "../beside"), Err(Reason::Outside));
        assert_eq!(list_level(&root, ".."), Err(Reason::Outside));
        // Through a link higher up: the last folder is real, its place is not under the root.
        if link_dir(&d.path().join("beside"), &root.join("way")) {
            std::fs::create_dir(d.path().join("beside").join("deep")).unwrap();
            assert_eq!(list_level(&root, "way/deep"), Err(Reason::Outside));
        }
    }

    #[test]
    fn a_folder_over_the_cap_says_more() {
        let d = folder(&["a", "b", "c", "d"]);
        let l = list_capped(d.path(), "", 3).unwrap();
        assert_eq!((l.entries.len(), l.more), (3, true));
        assert!(!list_capped(d.path(), "", 4).unwrap().more);
        let mut t = Tree::default();
        t.set_level("", Ok(l));
        let rows = t.rows(false);
        let last = rows.last().unwrap();
        assert!(last.note);
        assert_eq!(last.name, "More files are in this folder but not shown.");
        // The note is never picked.
        assert!(t.end(&rows));
        assert_eq!(t.selected(), Some(rows[2].rel.as_str()));
        assert!(!t.step(&rows, 1));
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_why_in_its_place() {
        let d = folder(&["a/", "b.txt"]);
        let mut t = tree(d.path(), &[]);
        assert!(t.open("a"));
        t.set_level("a", Err(Reason::Gone));
        let rows = t.rows(false);
        assert_eq!(rels(&rows), ["a", "a", "b.txt"]);
        assert!(rows[1].note && rows[1].depth == 1);
        assert_eq!(rows[1].name, "The folder is gone.");
    }

    #[test]
    fn the_selection_stays_on_its_file_when_a_level_is_read_again() {
        let d = folder(&["b.txt", "c/x.txt"]);
        let mut t = tree(d.path(), &["c"]);
        t.select("b.txt");
        let before = row_of(&t.rows(false), t.selected());
        std::fs::write(d.path().join("a.txt"), b"x").unwrap();
        t.set_level("", list_level(d.path(), ""));
        let rows = t.rows(false);
        assert_eq!(rels(&rows), ["c", "c/x.txt", "a.txt", "b.txt"]);
        assert_eq!(t.selected(), Some("b.txt"));
        assert_ne!(row_of(&rows, t.selected()), before);
        // A folder that has gone takes what was open in it along, and the selection falls back.
        t.select("c/x.txt");
        std::fs::remove_dir_all(d.path().join("c")).unwrap();
        t.set_level("", list_level(d.path(), ""));
        assert_eq!(rels(&t.rows(false)), ["a.txt", "b.txt"]);
        assert_eq!(row_of(&t.rows(false), t.selected()), None);
        let levels = t.open_levels();
        assert_eq!(levels.len(), 1, "only the root is looked at: {levels:?}");
        // A late answer for it brings nothing back.
        t.set_level("c", Ok(Level::default()));
        assert_eq!(t.levels.len(), 1);
    }

    #[test]
    fn left_goes_to_the_parent_and_right_into_the_folder() {
        let d = folder(&["src/ui/a.rs", "src/b.rs", "z.txt"]);
        let mut t = tree(d.path(), &[]);
        let rows = t.rows(false);
        assert_eq!(t.right(&rows), Turn::Moved, "nothing selected: the first");
        assert_eq!(t.right(&rows), Turn::Opened("src".into()));
        t.set_level("src", list_level(d.path(), "src"));
        let rows = t.rows(false);
        assert_eq!(rels(&rows), ["src", "src/ui", "src/b.rs", "z.txt"]);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(t.right(&rows), Turn::Moved);
        assert_eq!(t.selected(), Some("src/ui"));
        t.select("src/b.rs");
        assert_eq!(t.right(&rows), Turn::Nothing, "a file");
        assert_eq!(t.left(&rows), Turn::Moved);
        assert_eq!(t.selected(), Some("src"));
        assert_eq!(t.left(&rows), Turn::Closed);
        let rows = t.rows(false);
        assert_eq!(rels(&rows), ["src", "z.txt"]);
        assert_eq!(t.left(&rows), Turn::Nothing, "at the top");
    }

    #[test]
    fn the_moves_stop_at_both_ends_and_a_page_keeps_one_row() {
        let d = folder(&["a", "b", "c", "d", "e"]);
        let mut t = tree(d.path(), &[]);
        let rows = t.rows(false);
        assert!(t.step(&rows, 1) && t.selected() == Some("a"));
        assert!(!t.step(&rows, -1), "at the top");
        assert!(t.page(&rows, 3, true) && t.selected() == Some("c"));
        assert!(t.page(&rows, 9, true) && t.selected() == Some("e"));
        assert!(t.home(&rows) && t.selected() == Some("a"));
        assert!(t.end(&rows) && t.selected() == Some("e"));
        assert!(t.page(&rows, 0, false) && t.selected() == Some("d"));
        assert!(!t.step(&[], 1), "an empty list");
    }

    #[test]
    fn a_closed_folder_takes_the_selection_and_keeps_what_was_open_in_it() {
        let d = folder(&["a/b/c.txt", "z.txt"]);
        let mut t = tree(d.path(), &["a", "a/b"]);
        t.select("a/b/c.txt");
        assert!(t.close("a") && !t.close("a"));
        assert_eq!(t.selected(), Some("a"));
        let looked: Vec<String> = t.open_levels().into_iter().map(|l| l.0).collect();
        assert_eq!(looked, [""], "nothing inside a closed folder is looked at");
        assert!(t.open("a"), "its names are to be read again");
        assert_eq!(rels(&t.rows(false)), ["a", "a/b", "a/b/c.txt", "z.txt"]);
        let looked: Vec<String> = t.open_levels().into_iter().map(|l| l.0).collect();
        assert_eq!(looked, ["", "a", "a/b"]);
        assert!(!t.open("z.txt"), "a file");
    }

    #[test]
    fn a_name_that_is_not_text_is_a_row_with_no_action() {
        let mut t = Tree::default();
        let odd = Entry {
            name: "\u{fffd}".into(),
            dir: true,
            link: false,
            odd: true,
        };
        t.set_level(
            "",
            Ok(Level {
                entries: vec![odd],
                ..Level::default()
            }),
        );
        assert!(t.rows(false)[0].odd);
        assert!(!t.open("\u{fffd}"));
    }

    #[test]
    fn git_output_with_spaces_and_odd_names_is_read() {
        let i = parse_ignored("my logs/\0a b.txt\0src/\u{e9} \"x\"\n.log\0");
        assert!(i.has("my logs") && i.has("a b.txt"));
        assert!(i.has("src/\u{e9} \"x\"\n.log"));
        assert!(!i.has("src") && !i.has("my") && !i.has("a") && !i.has(""));
        assert!(parse_ignored("").is_empty());
    }

    #[test]
    fn a_very_long_list_of_git_stops_at_the_cap() {
        let names: Vec<String> = (0..IGNORED_MAX + 5).map(|n| n.to_string()).collect();
        let i = parse_ignored(&names.join("\0"));
        assert_eq!(i.0.len(), IGNORED_MAX);
        assert!(i.has("0") && !i.has(&IGNORED_MAX.to_string()));
    }

    #[test]
    fn everything_below_an_ignored_folder_is_ignored() {
        let i = parse_ignored("target/\0");
        assert!(i.has("target/debug/a.exe"));
        assert!(!i.has("target2/a") && !i.has("src/target"));
        let d = folder(&["target/debug/a.exe", "z.txt"]);
        let mut t = tree(d.path(), &["target", "target/debug"]);
        t.set_ignored(i);
        let dim: Vec<bool> = t.rows(false).iter().map(|r| r.ignored).collect();
        assert_eq!(dim, [true, true, true, false]);
        assert_eq!(rels(&t.rows(true)), ["z.txt"]);
    }

    #[test]
    fn an_ignored_root_dims_nothing() {
        let i = parse_ignored("./\0");
        assert!(i.is_empty());
        assert!(!i.has("a") && !i.has("."));
    }

    #[test]
    fn a_file_is_found_by_part_of_its_name_in_any_case() {
        let d = folder(&["src/PanelView.rs", "src/panel/other.rs", "view.txt"]);
        assert_eq!(find(d.path(), "panelv"), ["src/PanelView.rs"]);
        assert_eq!(find(d.path(), " VIEW "), ["view.txt", "src/PanelView.rs"]);
        assert!(find(d.path(), "panel/x").is_empty());
        assert!(find(d.path(), "  ").is_empty(), "nothing typed");
        let f = find_in(
            d.path(),
            "panelv",
            &Ignored::default(),
            false,
            Limits::default(),
        );
        assert_eq!(
            (f.rows[0].name.as_str(), f.rows[0].depth),
            ("PanelView.rs", 0)
        );
    }

    #[test]
    fn two_words_must_both_match() {
        let d = folder(&["panel_view.rs", "panel_menu.rs", "view.rs"]);
        assert_eq!(find(d.path(), "view panel"), ["panel_view.rs"]);
    }

    #[test]
    fn a_query_with_a_slash_looks_at_the_path() {
        let d = folder(&["src/ui/main.rs", "src/main.rs", "main.rs"]);
        let both = ["src/main.rs", "src/ui/main.rs"];
        assert_eq!(find(d.path(), "src/ main"), both);
        assert_eq!(find(d.path(), "src\\ main"), both);
        assert_eq!(find(d.path(), "ui/main"), ["src/ui/main.rs"]);
    }

    #[test]
    fn ignored_folders_are_searched_last_and_not_at_all_when_hidden() {
        let many: Vec<String> = (0..40).map(|n| format!("aaa/deep/x{n}.js")).collect();
        let mut places: Vec<&str> = many.iter().map(String::as_str).collect();
        places.push("zzz/one/two/x.js");
        let d = folder(&places);
        let i = parse_ignored("aaa/\0");
        // Fewer names than the ignored folder holds, enough for all the rest.
        let few = Limits {
            entries: 10,
            ..Limits::default()
        };
        let f = find_in(d.path(), "x", &i, false, few);
        assert_eq!(f.rows[0].rel, "zzz/one/two/x.js");
        assert!(!f.rows[0].ignored && f.rows[1].ignored);
        assert_eq!(f.more, Some(More::TooBig));
        let f = find_in(d.path(), "x", &i, true, few);
        assert_eq!(rels(&f.rows), ["zzz/one/two/x.js"]);
        assert_eq!(f.more, None, "the hidden folder costs nothing");
        // An ignored file is a worse answer than one of the project's own of the same kind.
        let f = find_in(d.path(), "x", &i, false, Limits::default());
        assert_eq!((f.rows.len(), f.rows[0].ignored), (41, false));
    }

    #[test]
    fn the_search_stops_at_each_cap_and_says_which() {
        let d = folder(&["a1", "a2", "a3", "sub/a4"]);
        let none = Ignored::default();
        let all = Limits::default();
        let f = find_in(d.path(), "a", &none, false, Limits { found: 2, ..all });
        assert_eq!(rels(&f.rows), ["a1", "a2"]);
        assert_eq!(f.more.unwrap().to_string(), "Only the first 2 are shown.");
        let f = find_in(d.path(), "a", &none, false, Limits { found: 4, ..all });
        assert_eq!((f.rows.len(), f.more), (4, None));
        let big = "The folder is too big to search all of it.";
        let f = find_in(d.path(), "a", &none, false, Limits { entries: 4, ..all });
        assert_eq!(f.more.unwrap().to_string(), big);
        let f = find_in(d.path(), "a", &none, false, Limits { entries: 5, ..all });
        assert_eq!((f.rows.len(), f.more), (4, None));
        let time = Duration::ZERO;
        let f = find_in(d.path(), "a", &none, false, Limits { time, ..all });
        assert!(f.rows.is_empty());
        assert_eq!(f.more.unwrap().to_string(), big);
        let skip = |p: &Path| p.ends_with("sub");
        let f = walk(d.path(), "a", &none, false, &skip, all, &|| false).unwrap();
        assert_eq!(rels(&f.rows), ["a1", "a2", "a3"]);
        assert_eq!(
            f.more.unwrap().to_string(),
            "Some folders were not searched."
        );
    }

    #[test]
    fn the_best_answers_stay_when_far_more_files_match_than_are_shown() {
        let many: Vec<String> = (0..200).map(|n| format!("far/part_x{n:03}")).collect();
        let mut places: Vec<&str> = many.iter().map(String::as_str).collect();
        places.push("far/away/x");
        let d = folder(&places);
        let few = Limits {
            found: 3,
            ..Limits::default()
        };
        let f = find_in(d.path(), "x", &Ignored::default(), false, few);
        assert_eq!(
            rels(&f.rows),
            ["far/away/x", "far/part_x000", "far/part_x001"]
        );
        assert_eq!(f.more, Some(More::Results(3)));
    }

    #[test]
    fn a_stale_search_stops() {
        let d = folder(&["a/1", "b/2", "c/3"]);
        let asked = Cell::new(0);
        let stale = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        let all = Limits::default();
        let f = walk(
            d.path(),
            "x",
            &Ignored::default(),
            false,
            &|_| false,
            all,
            &stale,
        );
        assert_eq!(f, None);
        assert_eq!(asked.get(), 3, "it stops at the first yes");
    }

    #[test]
    fn the_exact_name_comes_first() {
        let d = folder(&["main.rs.bak", "my_main.rs", "deep/er/main.rs", "main.rs2"]);
        assert_eq!(
            find(d.path(), "main.rs"),
            ["deep/er/main.rs", "main.rs2", "main.rs.bak", "my_main.rs"]
        );
    }

    #[test]
    fn a_place_becomes_a_real_path_of_the_system() {
        let p = place(Path::new("root"), "a/b.txt");
        assert_eq!(p, Path::new("root").join("a").join("b.txt"));
        assert_eq!(place(Path::new("root"), ""), Path::new("root"));
        assert_eq!(split("a/b/c.txt"), ("a/b", "c.txt"));
        assert_eq!(split("c.txt"), ("", "c.txt"));
    }
}
