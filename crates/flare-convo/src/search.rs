//! Session search: finds sessions by the words said in them, or lists the newest ones ([`Want`]).
//!
//! There is no index. Each transcript is read from its end in windows, and a pattern on the raw bytes picks the lines
//! that may hold the words; only those are parsed (`said::entries_of_max`). The first message from the end that holds
//! every word is the newest match and ends the file. Sessions are looked through newest first, on a few threads.
//!
//! Read only. Nothing here writes, logs a path or logs a word of what it read, and the types that hold what was said
//! have no `Debug`, so a log line cannot print them by accident. Every function blocks: call them on a worker, never on
//! the UI thread (rule 34). The stop flag ends a search before its next window.

use std::collections::HashSet;
use std::fs::{DirEntry, File}; // sync-ok: the imports of the transcript search (no call here)
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use flare_agent::resume::{HEAD_BYTES, encode_cwd, is_interactive_head};
use flare_agent::signal::is_session_id;
use flare_ctl::text::clean_text;
use regex::{Regex, RegexBuilder, bytes};
use serde_json::Value;

use crate::said::{Role, entries_of_max};

/// The most transcripts one search looks through (the newest).
pub const FILES_MAX: usize = 20_000;
/// The sessions one search is after: no further transcript is started once this many matched.
pub const RESULTS_MAX: usize = 100;
/// The bytes read at a time, from the end of a transcript to its start.
pub const CHUNK: usize = 4 * 1024 * 1024;
/// A line longer than this is not searched.
pub const LINE_MAX: usize = 8 * 1024 * 1024;
/// The most bytes of one transcript that are searched (its end).
pub const FILE_MAX: u64 = 512 * 1024 * 1024;
/// The bytes at the start of a transcript that give a match its first message and its folder. The line that crosses
/// this is read whole (a pasted image makes a long one), and up to two [`LINE_MAX`] more while the folder is not known.
pub const HEAD: u64 = 1024 * 1024;
/// The bytes at the end of a transcript that give a session its title, its branch and (in a list without words) its last
/// message.
pub const TITLE_TAIL: u64 = 512 * 1024;
/// How far from its end a listed session's last message is looked for when [`TITLE_TAIL`] holds none.
const LAST_TAIL: u64 = 8 * 1024 * 1024;
/// The most characters of a message that are searched: all that fit in a line.
pub const MESSAGE_MAX: usize = LINE_MAX;
/// The most characters of the typed text that count.
pub const QUERY_MAX: usize = 200;
/// The most typed words that count.
pub const WORDS_MAX: usize = 8;
/// The fewest typed characters (spaces not counted) that start a search.
pub const QUERY_MIN: usize = 2;
/// The most characters of a shown line or title, its dots included.
pub const SNIPPET_MAX: usize = 160;
/// The characters a shown line keeps before its first marked word.
const SNIPPET_LEAD: usize = 24;
/// The most characters of a shown folder.
const FOLDER_MAX: usize = 300;
/// The most characters of a shown branch.
const BRANCH_MAX: usize = 100;
/// The most threads one search reads on.
pub const THREADS_MAX: usize = 4;
const DOTS: &str = "...";

struct Word {
    /// Finds the word in clean text.
    clean: Regex,
    /// Finds the word in the bytes of a JSON line, in every form JSON gives its characters.
    raw: bytes::Regex,
}

/// The typed words, ready to look for. All of them must be in one message, in any order and any case.
pub struct Query {
    /// Longest first: the first one picks the lines that are looked at.
    words: Vec<Word>,
}

impl Query {
    /// `None` when too little is typed to search for.
    pub fn new(typed: &str) -> Option<Query> {
        let typed: String = typed.chars().take(QUERY_MAX).collect();
        // Cleaned as the messages are, so a hidden character in pasted text does not hide a match.
        let typed = clean_text(&typed, usize::MAX);
        let mut words: Vec<&str> = typed.split(' ').filter(|w| !w.is_empty()).collect();
        if words.iter().map(|w| w.chars().count()).sum::<usize>() < QUERY_MIN {
            return None;
        }
        words.truncate(WORDS_MAX);
        words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
        let words = words
            .into_iter()
            .map(|w| {
                let clean = RegexBuilder::new(&regex::escape(w))
                    .case_insensitive(true)
                    .build()
                    .ok()?;
                let raw: String = w.chars().map(raw_pattern).collect();
                let raw = bytes::RegexBuilder::new(&raw)
                    .case_insensitive(true)
                    .build()
                    .ok()?;
                Some(Word { clean, raw })
            })
            .collect::<Option<Vec<Word>>>()?;
        Some(Query { words })
    }

    /// True when clean text holds every word.
    fn holds(&self, clean: &str) -> bool {
        self.words.iter().all(|w| w.clean.is_match(clean))
    }

    /// False only for a line that cannot hold every word.
    fn may_hold(&self, line: &[u8]) -> bool {
        self.words.iter().all(|w| w.raw.is_match(line))
    }
}

/// The pattern for one character in a JSON string: as itself or escaped.
fn raw_pattern(c: char) -> String {
    match c {
        '"' => r#"(?:\\"|\\u0022)"#.to_string(),
        '\\' => r"(?:\\\\|\\u005c)".to_string(),
        '/' => r"\\?/".to_string(),
        // Some writers escape these for the web.
        '<' | '>' | '&' | '\'' => format!(r"(?:{c}|\\u{:04x})", u32::from(c)),
        c if c.is_ascii() => regex::escape(&c.to_string()),
        c => {
            // The pattern ignores case, but the digits of an escape do not know the other case: both are named.
            let mut forms = vec![c];
            for other in [only(c.to_lowercase()), only(c.to_uppercase())] {
                if let Some(o) = other.filter(|o| !forms.contains(o)) {
                    forms.push(o);
                }
            }
            let mut out = format!("(?:{}", regex::escape(&c.to_string()));
            for f in forms {
                out.push('|');
                for unit in f.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!(r"\\u{unit:04x}"));
                }
            }
            out.push(')');
            out
        }
    }
}

/// The one character of `chars`, when it is only one.
fn only(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

/// A `projects` folder of Claude Code to look through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub projects: PathBuf,
    /// The Claude account the folder belongs to, `None` for the user's own Claude folder.
    pub account: Option<String>,
    /// The folder was set aside: Claude does not look in it when it resumes.
    pub aside: bool,
}

/// One session's transcript.
#[derive(Clone)]
pub struct Found {
    pub path: PathBuf,
    /// The session id (`is_session_id` accepted it).
    pub id: String,
    /// The name of its project folder.
    pub slug: String,
    /// Its place in the list of stores.
    pub store: usize,
    pub modified: SystemTime,
    pub len: u64,
}

/// A piece of a shown line. `hit`: it is (part of) a typed word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    pub hit: bool,
}

/// Whose sessions a list of a folder holds.
#[derive(Clone, Copy)]
pub struct Of<'a> {
    pub folder: &'a str,
    /// Those of the folders inside it, at any depth, and not its own.
    pub inside: bool,
}

impl Of<'_> {
    /// Whether project folder `slug` can hold such a session. The sessions themselves are asked after that: many folders
    /// share one name here.
    fn may_hold(&self, slug: &str) -> bool {
        if !self.inside {
            return is_slug_of(slug, self.folder) || is_slug_of(slug, no_end(self.folder));
        }
        let start = encode_cwd(no_end(self.folder)) + "-";
        slug.len() > start.len()
            && slug.get(..start.len()).is_some_and(|s| {
                if cfg!(windows) {
                    s.eq_ignore_ascii_case(&start)
                } else {
                    s == start
                }
            })
    }

    /// Whether a session of `folder` is one of them. As text, by Windows' rules on Windows.
    fn holds(&self, folder: &str) -> bool {
        let (f, o) = (plain(folder), plain(self.folder));
        if !self.inside {
            return f == o;
        }
        f.strip_prefix(&o)
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with(['/', '\\']))
    }
}

/// What a look through the stores is after. Newest first, always.
#[derive(Clone, Copy)]
pub struct Want<'a> {
    /// The words a session must hold. `None`: every session a person used, with its last message.
    pub query: Option<&'a Query>,
    /// Only the sessions that resume in this folder. It is compared as text and never looked at.
    pub folder: Option<Of<'a>>,
    /// No further transcript is started once this many matched ([`RESULTS_MAX`] at most).
    pub limit: usize,
}

/// A session that is listed: it holds the words, or no words were asked for. `title`, `line` and `folder_shown` are clean and short, ready to draw.
#[derive(Clone)]
pub struct Match {
    pub found: Found,
    /// The title the person gave, else Claude's, else the first message.
    pub title: Vec<Part>,
    /// The newest message that holds the words, else (only the title holds them) the first message. Without words: the
    /// last message.
    pub line: Vec<Part>,
    /// The session's folder as the transcript says it, NOT cleaned: only to open the session in. `None` when the
    /// transcript names no folder that belongs to its project folder.
    pub folder: Option<String>,
    /// The folder to draw (empty when it is not known).
    pub folder_shown: String,
    /// The git branch the session was last on, clean and short.
    pub branch: Option<String>,
}

/// What a look through one transcript gave.
pub enum Outcome {
    Match(Box<Match>),
    /// The words are not in it, it is no session of a person, or it could not be read.
    Nothing,
    /// The words are not in its last [`FILE_MAX`] bytes; the rest was not read.
    Cut,
    Stopped,
}

/// What [`run`] reports, from its threads.
pub enum Event {
    /// A session, in no exact order. A few more than the limit can come; the newest of them, up to the limit, are the
    /// newest there are.
    Hit(Box<Match>),
    /// The search is over (never sent for one that was stopped).
    Done {
        /// The start of a very long transcript was not searched.
        cut: bool,
        /// There can be older sessions that match.
        capped: bool,
    },
}

/// The limits of a look through one transcript, for tests with small ones.
pub struct Caps {
    pub window: usize,
    pub line: usize,
    pub file: u64,
}

impl Caps {
    pub const REAL: Caps = Caps {
        window: CHUNK,
        line: LINE_MAX,
        file: FILE_MAX,
    };
}

/// The transcripts of `stores`, newest first: `<projects>/<slug>/<session id>.jsonl`, regular files only. No link is
/// followed, and a subagent's file (deeper, or with another name) is not one. A store that is there twice is read once.
/// Empty when stopped.
pub fn transcripts(stores: &[Store], stop: &AtomicBool) -> Vec<Found> {
    transcripts_of(stores, None, stop)
}

/// [`transcripts`] of one project folder when `folder` is given. Another folder can have the same project folder.
fn transcripts_of(stores: &[Store], only: Option<Of>, stop: &AtomicBool) -> Vec<Found> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (i, store) in stores.iter().enumerate() {
        let real = std::fs::canonicalize(&store.projects); // sync-ok: runs on the session search's worker
        if !real.is_ok_and(|p| seen.insert(p)) {
            continue;
        }
        let listing = std::fs::read_dir(&store.projects); // sync-ok: runs on the session search's worker
        let Ok(folders) = listing else {
            continue;
        };
        for folder in folders.flatten() {
            if stop.load(Ordering::Relaxed) {
                return Vec::new();
            }
            if !folder.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(slug) = folder.file_name().into_string() else {
                continue;
            };
            if only.is_some_and(|f| !f.may_hold(&slug)) {
                continue;
            }
            let listing = std::fs::read_dir(folder.path()); // sync-ok: runs on the session search's worker
            let Ok(files) = listing else {
                continue;
            };
            out.extend(files.flatten().filter_map(|f| found_of(&f, &slug, i)));
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.id.cmp(&b.id)));
    out
}

fn found_of(file: &DirEntry, slug: &str, store: usize) -> Option<Found> {
    let name = file.file_name().into_string().ok()?;
    let id = name.strip_suffix(".jsonl")?;
    if !is_session_id(id) || !file.file_type().ok()?.is_file() {
        return None;
    }
    let meta = file.metadata().ok()?; // sync-ok: runs on the session search's worker
    Some(Found {
        path: file.path(),
        id: id.to_string(),
        slug: slug.to_string(),
        store,
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

/// The newest message of one session that holds every word, or the session whose title does.
pub fn newest_match(found: &Found, query: &Query, stop: &AtomicBool) -> Outcome {
    newest_match_with(found, query, stop, &Caps::REAL)
}

/// [`newest_match`] with other limits.
pub fn newest_match_with(found: &Found, query: &Query, stop: &AtomicBool, caps: &Caps) -> Outcome {
    read_or_nothing(look(found, query, None, stop, caps))
}

/// A transcript that cannot be read is no session. Only the kind of the error is said.
fn read_or_nothing(r: std::io::Result<Outcome>) -> Outcome {
    r.unwrap_or_else(|e| {
        log::debug!("session search: a transcript was left out: {:?}", e.kind());
        Outcome::Nothing
    })
}

/// What the transcript of `found` gives for `want`.
fn outcome_of(found: &Found, want: &Want, stop: &AtomicBool) -> Outcome {
    read_or_nothing(match want.query {
        Some(query) => look(found, query, want.folder, stop, &Caps::REAL),
        None => newest_of(found, want.folder, stop),
    })
}

/// A session as a list without words shows it: its title and its last message. One nobody typed into is none: Claude
/// cannot resume it.
fn newest_of(found: &Found, only: Option<Of>, stop: &AtomicBool) -> std::io::Result<Outcome> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    let mut file = File::open(&found.path)?; // sync-ok: runs on a thread of the session search
    let len = file.metadata()?.len(); // sync-ok: runs on a thread of the session search
    let head = read_at(&mut file, 0, HEAD_BYTES as u64)?;
    if !is_interactive_head(&String::from_utf8_lossy(&head)) {
        return Ok(Outcome::Nothing);
    }
    let (first, folder) = start_of(&mut file, &found.slug, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    if !in_folder(folder.as_deref(), only) {
        return Ok(Outcome::Nothing);
    }
    let end = Tail::read(&mut file, len, TITLE_TAIL)?;
    let mut last = end.last_said();
    if last.is_none() && len > TITLE_TAIL {
        last = Tail::read(&mut file, len, LAST_TAIL)?.last_said();
    }
    let (title, branch) = (end.title(), end.branch());
    let Some(line) = last.as_deref().or(first.as_deref()) else {
        return Ok(Outcome::Nothing);
    };
    let title = title.as_deref().or(first.as_deref()).unwrap_or(line);
    Ok(Outcome::Match(Box::new(Match {
        found: found.clone(),
        title: marked(title, None),
        line: marked(line, None),
        folder_shown: clean_text(folder.as_deref().unwrap_or_default(), FOLDER_MAX),
        folder,
        branch,
    })))
}

/// Whether a session of `folder` belongs in a list of `only`. Two folders can share a project folder, so the names are
/// compared too.
fn in_folder(folder: Option<&str>, only: Option<Of>) -> bool {
    only.is_none_or(|o| folder.is_some_and(|f| o.holds(f)))
}

/// A folder's text to compare: two texts that name one folder are the same then, by Windows' rules on Windows, a separator
/// at the end or not. The disk is not asked.
fn plain(folder: &str) -> String {
    let f = no_end(folder);
    if cfg!(windows) {
        f.replace('/', "\\").to_lowercase()
    } else {
        f.to_string()
    }
}

fn look(
    found: &Found,
    query: &Query,
    only: Option<Of>,
    stop: &AtomicBool,
    caps: &Caps,
) -> std::io::Result<Outcome> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    let mut file = File::open(&found.path)?; // sync-ok: runs on a thread of the session search
    // The length now: the listing's can be old for a session that is still written.
    let len = file.metadata()?.len(); // sync-ok: runs on a thread of the session search
    let head = read_at(&mut file, 0, HEAD_BYTES as u64)?;
    if !is_interactive_head(&String::from_utf8_lossy(&head)) {
        return Ok(Outcome::Nothing);
    }
    let said = match scan(&mut file, len, query, stop, caps)? {
        Scan::Said(text) => Some(text),
        Scan::Nothing => None,
        Scan::Stopped => return Ok(Outcome::Stopped),
    };
    let end = Tail::read(&mut file, len, TITLE_TAIL)?;
    let title = end.title();
    if said.is_none() && !title.as_deref().is_some_and(|t| query.holds(t)) {
        return Ok(if len > caps.file {
            Outcome::Cut
        } else {
            Outcome::Nothing
        });
    }
    let (first, folder) = start_of(&mut file, &found.slug, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    if !in_folder(folder.as_deref(), only) {
        return Ok(Outcome::Nothing);
    }
    let line = said.as_deref().or(first.as_deref()).unwrap_or_default();
    let title = title.as_deref().or(first.as_deref()).unwrap_or(line);
    Ok(Outcome::Match(Box::new(Match {
        found: found.clone(),
        title: marked(title, Some(query)),
        line: snippet(line, query),
        folder_shown: clean_text(folder.as_deref().unwrap_or_default(), FOLDER_MAX),
        folder,
        branch: end.branch(),
    })))
}

/// At most `max` bytes from byte `start` on.
fn read_at(file: &mut File, start: u64, max: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    file.seek(SeekFrom::Start(start))?; // sync-ok: runs on a thread of the session search
    file.take(max).read_to_end(&mut out)?; // sync-ok: runs on a thread of the session search
    Ok(out)
}

enum Scan {
    /// The newest message with the words, clean and on one line.
    Said(String),
    Nothing,
    Stopped,
}

/// Looks through the transcript from its end, a window at a time.
fn scan<R: Read + Seek>(
    file: &mut R,
    len: u64,
    query: &Query,
    stop: &AtomicBool,
    caps: &Caps,
) -> std::io::Result<Scan> {
    let floor = len.saturating_sub(caps.file);
    let mut pos = len;
    let mut buf: Vec<u8> = Vec::new();
    // The start of the window read before (later in the file): the rest of a line that begins in the next one.
    let mut carry: Vec<u8> = Vec::new();
    // Bytes up to the next newline (toward the start) are dropped: first what follows the last newline (a line still
    // being written), later the rest of a line over the cap.
    let mut skipping = true;
    while pos > floor {
        if stop.load(Ordering::Relaxed) {
            return Ok(Scan::Stopped);
        }
        let start = pos.saturating_sub(caps.window as u64).max(floor);
        buf.clear();
        file.seek(SeekFrom::Start(start))?; // sync-ok: runs on a thread of the session search
        file.by_ref().take(pos - start).read_to_end(&mut buf)?; // sync-ok: runs on a thread of the session search
        pos = start;
        if skipping {
            let Some(end) = buf.iter().rposition(|&b| b == b'\n') else {
                continue;
            };
            buf.truncate(end);
            skipping = false;
        }
        buf.extend_from_slice(&carry);
        carry.clear();
        let mut whole = 0;
        if start > 0 {
            // The first line can begin before this window. At the floor it is a cut line, and is dropped.
            let end = buf.iter().position(|&b| b == b'\n');
            carry.extend_from_slice(&buf[..end.unwrap_or(buf.len())]);
            whole = end.map_or(buf.len(), |i| i + 1);
            if carry.len() > caps.line {
                carry.clear();
                skipping = true;
            }
        }
        if let Some(text) = newest_in(&buf[whole..], query, stop, caps.line) {
            return Ok(Scan::Said(text));
        }
    }
    Ok(if stop.load(Ordering::Relaxed) {
        Scan::Stopped
    } else {
        Scan::Nothing
    })
}

/// The last message in `block` (whole lines) that holds every word. `None` also when stopped.
fn newest_in(block: &[u8], query: &Query, stop: &AtomicBool, line_max: usize) -> Option<String> {
    let filter = &query.words.first()?.raw;
    let newline = |b: &u8| *b == b'\n';
    let mut lines: Vec<Range<usize>> = Vec::new();
    // Always the start of a line, so a line with many hits is one candidate.
    let mut from = 0;
    while from < block.len() {
        let Some(hit) = filter.find_at(block, from) else {
            break;
        };
        let start = block[from..hit.start()]
            .iter()
            .rposition(newline)
            .map_or(from, |i| from + i + 1);
        let end = block[hit.end()..]
            .iter()
            .position(newline)
            .map_or(block.len(), |i| hit.end() + i);
        if end - start <= line_max && query.may_hold(&block[start..end]) {
            lines.push(start..end);
        }
        from = end + 1;
    }
    for line in lines.into_iter().rev() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let entries = entries_of_max(&String::from_utf8_lossy(&block[line]), MESSAGE_MAX);
        for e in entries.iter().rev().filter(|e| e.role != Role::Tool) {
            // Matched as it is drawn, so what matched can be marked.
            let said = clean_text(&e.text, usize::MAX);
            if query.holds(&said) {
                return Some(said);
            }
        }
    }
    None
}

/// The whole lines at the end of a transcript.
struct Tail {
    bytes: Vec<u8>,
    /// The first line can be a cut one.
    cut: bool,
}

impl Tail {
    fn read(file: &mut File, len: u64, max: u64) -> std::io::Result<Tail> {
        let start = len.saturating_sub(max);
        Ok(Tail {
            bytes: read_at(file, start, max)?,
            cut: start > 0,
        })
    }

    /// The lines that hold `mark`, the last one first.
    fn lines_with<'a>(&'a self, mark: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
        let lines: Vec<&[u8]> = self
            .bytes
            .split(|&b| b == b'\n')
            .skip(usize::from(self.cut))
            .collect();
        lines
            .into_iter()
            .rev()
            .filter(move |line| line.windows(mark.len()).any(|w| w == mark))
    }

    /// The session's title: the last one the person gave, else Claude's last one.
    fn title(&self) -> Option<String> {
        let mut of_claude = None;
        for line in self.lines_with(b"-title\"") {
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let text = |key: &str| {
                let t = clean_text(v.get(key)?.as_str()?, usize::MAX);
                (!t.is_empty()).then_some(t)
            };
            match v.get("type").and_then(Value::as_str) {
                Some("custom-title") => {
                    if let Some(t) = text("customTitle") {
                        return Some(t);
                    }
                }
                Some("ai-title") if of_claude.is_none() => of_claude = text("aiTitle"),
                _ => {}
            }
        }
        of_claude
    }

    /// The branch of the last line that names one. A checkout with no branch says `HEAD`, which is none.
    fn branch(&self) -> Option<String> {
        self.lines_with(b"\"gitBranch\"")
            .find_map(|line| {
                let v: Value = serde_json::from_slice(line).ok()?;
                Some(clean_text(v.get("gitBranch")?.as_str()?, BRANCH_MAX))
            })
            .filter(|b| !b.is_empty() && b != "HEAD")
    }

    /// The last thing the person or Claude said. Claude Code's own commands, which start with a tag, are not it.
    fn last_said(&self) -> Option<String> {
        self.lines_with(b"\"message\"").find_map(|line| {
            entries_of_max(&String::from_utf8_lossy(line), MESSAGE_MAX)
                .into_iter()
                .rev()
                .find(|e| match e.role {
                    Role::User => !e.text.starts_with('<'),
                    Role::Assistant => true,
                    Role::Tool => false,
                })
                .map(|e| clean_text(&e.text, usize::MAX))
                .filter(|t| !t.is_empty())
        })
    }
}

/// The first message a person typed and the session's folder, from the start of the transcript. The folder is the first
/// one whose project folder this is: a session that moved elsewhere later still resumes from there. A set `stop` ends it
/// with what it has.
fn start_of(
    file: &mut File,
    slug: &str,
    stop: &AtomicBool,
) -> std::io::Result<(Option<String>, Option<String>)> {
    file.rewind()?; // sync-ok: runs on a thread of the session search
    let mut file = BufReader::new(file);
    let (mut first, mut folder) = (None, None);
    let mut read: u64 = 0;
    let mut buf: Vec<u8> = Vec::new();
    // What comes next is the rest of a line over the cap.
    let mut skipping = false;
    while first.is_none() || folder.is_none() {
        let far = if folder.is_none() {
            HEAD + 2 * LINE_MAX as u64
        } else {
            HEAD
        };
        if read >= far || stop.load(Ordering::Relaxed) {
            break;
        }
        buf.clear();
        let mut piece = file.by_ref().take(LINE_MAX as u64 + 1);
        let n = piece.read_until(b'\n', &mut buf)?; // sync-ok: runs on a thread of the session search
        if n == 0 {
            break;
        }
        read += n as u64;
        let rest = skipping;
        skipping = buf.last() != Some(&b'\n') && (rest || n > LINE_MAX);
        if rest || skipping {
            continue;
        }
        // A last line still being written is no JSON, so it gives nothing.
        let line = String::from_utf8_lossy(&buf);
        if first.is_none() {
            // Claude Code writes its own commands and their output as messages that start with a tag.
            first = entries_of_max(&line, MESSAGE_MAX)
                .into_iter()
                .find(|e| e.role == Role::User && !e.text.starts_with('<'))
                .map(|e| e.text);
        }
        if folder.is_none() && line.contains("\"cwd\"") {
            folder = serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|v| v.get("cwd")?.as_str().map(str::to_string))
                .filter(|cwd| is_slug_of(slug, cwd));
        }
    }
    Ok((first, folder))
}

/// A folder's text without the separators at its end.
fn no_end(folder: &str) -> &str {
    folder.trim_end_matches(if cfg!(windows) {
        &['/', '\\'][..]
    } else {
        &['/']
    })
}

fn is_slug_of(slug: &str, cwd: &str) -> bool {
    let own = encode_cwd(cwd);
    if cfg!(windows) {
        own.eq_ignore_ascii_case(slug)
    } else {
        own == slug
    }
}

/// `text` as one clean line of at most [`SNIPPET_MAX`] characters that begins shortly before the first typed word, with
/// the typed words marked.
pub fn snippet(text: &str, query: &Query) -> Vec<Part> {
    let clean = clean_text(text, usize::MAX);
    let first = query
        .words
        .iter()
        .filter_map(|w| w.clean.find(&clean))
        .map(|m| m.start())
        .min()
        .unwrap_or(0);
    let mut start = clean[..first]
        .char_indices()
        .rev()
        .nth(SNIPPET_LEAD - 1)
        .map_or(0, |(i, _)| i);
    if start > 0 {
        // Begin with a whole word.
        start = clean[start..first]
            .find(' ')
            .map_or(start, |i| start + i + 1);
    }
    parts(&clean, start, &query.words)
}

/// `text` as one clean line of at most [`SNIPPET_MAX`] characters from its start, with the words of `query` marked. For
/// a line another computer sent, too.
pub fn marked(text: &str, query: Option<&Query>) -> Vec<Part> {
    let words = query.map_or(&[][..], |q| &q.words);
    parts(&clean_text(text, usize::MAX), 0, words)
}

/// Clean text from byte `start` on, cut at [`SNIPPET_MAX`] characters, in marked and plain pieces.
fn parts(clean: &str, start: usize, words: &[Word]) -> Vec<Part> {
    let body = &clean[start..];
    let lead = if start > 0 { DOTS } else { "" };
    let room = SNIPPET_MAX - lead.len();
    let byte_of = |n: usize| body.char_indices().nth(n).map(|(i, _)| i);
    let (end, tail) = match byte_of(room) {
        None => (body.len(), ""),
        Some(_) => (byte_of(room - DOTS.len()).unwrap_or(body.len()), DOTS),
    };
    let mut hits: Vec<(usize, usize)> = Vec::new();
    for w in words {
        for m in w.clean.find_iter(body).take_while(|m| m.start() < end) {
            hits.push((m.start(), m.end().min(end)));
        }
    }
    hits.sort_unstable();
    let mut out: Vec<Part> = Vec::new();
    let mut push = |text: &str, hit: bool| match out.last_mut() {
        _ if text.is_empty() => {}
        Some(p) if p.hit == hit => p.text.push_str(text),
        _ => out.push(Part {
            text: text.to_string(),
            hit,
        }),
    };
    push(lead, false);
    let mut at = 0;
    for (from, to) in hits {
        if to > at {
            // Words can overlap ("need", "needle"): the marks run together.
            let from = from.max(at);
            push(&body[at..from], false);
            push(&body[from..to], true);
            at = to;
        }
    }
    push(&body[at..end], false);
    push(tail, false);
    out
}

/// Looks through the sessions of `stores`, newest first, and calls `on` (from several threads) for each that holds the
/// words. Blocks until it is over; a set `stop` ends it soon.
pub fn run(stores: &[Store], query: &Query, stop: &AtomicBool, on: &(dyn Fn(Event) + Sync)) {
    let want = Want {
        query: Some(query),
        folder: None,
        limit: RESULTS_MAX,
    };
    list(stores, &want, stop, on);
}

/// Looks through the sessions of `stores`, newest first, and calls `on` (from several threads) for each that `want` is
/// after. Blocks until it is over; a set `stop` ends it soon.
pub fn list(stores: &[Store], want: &Want, stop: &AtomicBool, on: &(dyn Fn(Event) + Sync)) {
    let limit = want.limit.min(RESULTS_MAX);
    let mut files = transcripts_of(stores, want.folder, stop);
    let more_files = files.len() > FILES_MAX;
    files.truncate(FILES_MAX);
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .clamp(1, THREADS_MAX);
    // Files are given out in order, so when a file is not looked at any more, every newer one was.
    let next = AtomicUsize::new(0);
    let hits = AtomicUsize::new(0);
    let cut = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while hits.load(Ordering::SeqCst) < limit {
                    let Some(found) = files.get(next.fetch_add(1, Ordering::SeqCst)) else {
                        break;
                    };
                    match outcome_of(found, want, stop) {
                        Outcome::Match(m) => {
                            hits.fetch_add(1, Ordering::SeqCst);
                            on(Event::Hit(m));
                        }
                        Outcome::Nothing => {}
                        Outcome::Cut => cut.store(true, Ordering::SeqCst),
                        Outcome::Stopped => break,
                    }
                }
            });
        }
    });
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let found = hits.load(Ordering::SeqCst);
    let left = next.load(Ordering::SeqCst) < files.len();
    on(Event::Done {
        cut: cut.load(Ordering::SeqCst),
        capped: found > limit || left || more_files,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A transcript that counts its windows (one seek each) and is stopped while the second one is read.
    struct Stopped<'a> {
        text: Cursor<Vec<u8>>,
        seeks: usize,
        stop: &'a AtomicBool,
    }

    impl Read for Stopped<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.text.read(buf)
        }
    }

    impl Seek for Stopped<'_> {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.seeks += 1;
            if self.seeks == 2 {
                self.stop.store(true, Ordering::Relaxed);
            }
            self.text.seek(to)
        }
    }

    #[test]
    fn a_stop_in_the_middle_of_a_file_reads_no_further_window() {
        let text = format!("needle\n{}", "hay\n".repeat(200)).into_bytes();
        let len = text.len() as u64;
        let stop = AtomicBool::new(false);
        let mut file = Stopped {
            text: Cursor::new(text),
            seeks: 0,
            stop: &stop,
        };
        let query = Query::new("needle").expect("words to look for");
        let caps = Caps {
            window: 64,
            ..Caps::REAL
        };
        let end = scan(&mut file, len, &query, &stop, &caps).expect("it reads");
        assert!(matches!(end, Scan::Stopped));
        assert_eq!(file.seeks, 2);
    }
}
