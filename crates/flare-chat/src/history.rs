//! What was said in a session before this chat: read from Claude Code's own session file, newest first, as the items that a
//! live chat has. It reads the disk: for a worker, never for a window's thread.
//!
//! The file is Claude's. Nothing here writes to it, and its form may change with any version: a line that is not known
//! says nothing, and [`Past`] with no items and nothing before it is a file that could not be read. The form was looked up in
//! files of 2.1.358, keys and closed words only (docs/surfaces/chat.md, "What was said before").
//!
//! Each turn is played into a [`Chat`] of its own with the same [`Event`]s as a live one, so both look the same.
//!
//! Codex has no reader yet. [`Past`] says nothing of Claude, so one for Codex can give the same.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flare_diag::reader::parse_iso_ms;
use serde_json::Value;

use crate::attach;
use crate::chat::{Chat, Item};
use crate::claude::{Claude, command_words, question, text};
use crate::event::{Ask, AskKind, End, Event, Question, Reply};
use crate::page::{ITEMS, TEXT_MAX};

/// Once this much of what is drawn was read, a part begins at the next message of the person's.
const PART: usize = 4 * 1024 * 1024;
/// And once it is this much it begins anywhere: one turn can be longer than all others together.
const PART_MAX: usize = 32 * 1024 * 1024;
/// How much is read at once.
const CHUNK: u64 = 1024 * 1024;
/// A longer line is passed over.
const LINE_MAX: usize = 8 * 1024 * 1024;
/// The session's first message is looked for in this much of the file.
const HEAD: u64 = 1024 * 1024;

/// What stands under a turn that has no end in the file: its process died, or Flare did.
pub const CUT_OFF: &str = "This turn did not finish.";
/// What is not in the session's file by a name of its own: the person put a picture in.
const PICTURE: &str = "Picture";

/// A part of the history.
#[derive(Debug, Default, PartialEq)]
pub struct Past {
    /// In the chat's order. Every answer in it has its end.
    pub items: Vec<Item>,
    /// Where the part before this one ends. `None`: there is none.
    pub before: Option<Before>,
    /// The first words of the person's in the whole session, for the chat's title.
    pub first: Option<String>,
}

/// The place in the file where a part ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    file: PathBuf,
    at: u64,
    /// It is in the middle of a turn.
    inside: bool,
    /// The line that the message after it follows.
    after: Option<String>,
}

/// The file of `session`, for a chat in `folder`: in the first of these folders of Claude's that has it.
pub fn find(claude: &[PathBuf], folder: &str, session: &str) -> Option<PathBuf> {
    let mut own = claude
        .iter()
        .filter_map(|c| flare_convo::transcript_path_in(c, folder, session));
    // sync-ok: the documented blocking look, on the caller's worker
    own.find(|f| f.is_file()).or_else(|| {
        let mut all = claude.iter();
        all.find_map(|c| flare_convo::find_transcript_in(c, session))
    })
}

/// The newest part of the session in `file`.
pub fn newest(file: &Path) -> io::Result<Past> {
    // sync-ok: the documented blocking read, on the caller's worker
    let len = fs::metadata(file)?.len();
    let mut past = part(file, len, false, None)?;
    past.first = first(file).unwrap_or_default();
    Ok(past)
}

/// The part before one that was read.
pub fn older(before: &Before) -> io::Result<Past> {
    let after = before.after.clone();
    part(&before.file, before.at, before.inside, after)
}

/// `inside` and `then`: what [`Before`] knows of the part after this one.
fn part(file: &Path, end: u64, inside: bool, then: Option<String>) -> io::Result<Past> {
    let mut lines = Back::open(file, end)?;
    let (mut rows, mut items, mut size) = (Vec::new(), 0, 0);
    let mut before = None;
    while let Some((at, line)) = lines.line()? {
        let Some(row) = read(&line) else { continue };
        let begins = matches!(row.what, What::Said(_));
        match row.what {
            What::Said(_) | What::Also(_) => items += 2,
            What::Results { answers: true, .. } => items += 2,
            _ => {}
        }
        // The results of steps are not kept: their size does not count.
        if !matches!(row.what, What::Results { .. }) {
            size += line.len();
        }
        let after = row.after.clone().filter(|_| begins);
        rows.push(row);
        let full = items >= ITEMS || size >= PART;
        if at > 0 && (begins && full || size >= PART_MAX) {
            before = Some(Before {
                file: file.to_path_buf(),
                at,
                inside: !begins,
                after,
            });
            break;
        }
    }
    rows.reverse();
    Ok(Past {
        items: play(rows, inside, then.as_deref()),
        before,
        first: None,
    })
}

/// The person's first words in the file. `None`: not in its beginning.
fn first(file: &Path) -> io::Result<Option<String>> {
    let head = fs::File::open(file)?.take(HEAD); // sync-ok: as above
    for line in BufReader::new(head).split(b'\n') {
        if let Some(What::Said(m)) = read(&line?).map(|r| r.what)
            // A session that a `/clear` made begins with that.
            && !m.text.trim().is_empty()
            && m.text != "/clear"
        {
            return Ok(Some(m.text));
        }
    }
    Ok(None)
}

// ---- the lines, from the last one ------------------------------------------------------------------------------------

struct Back {
    file: fs::File,
    /// Where `rest` begins.
    at: u64,
    /// The end of a line whose beginning is not read yet.
    rest: Vec<u8>,
    /// That line is too long: what comes of it is dropped.
    long: bool,
    /// Whole lines with their places, the last one last.
    ready: Vec<(u64, Vec<u8>)>,
}

impl Back {
    fn open(file: &Path, end: u64) -> io::Result<Self> {
        let mut file = fs::File::open(file)?; // sync-ok: as above
        let len = file.metadata()?.len(); // sync-ok: as above
        let mut byte = *b"\n";
        // The end of a part that was read before stands behind a line, unless somebody wrote the file anew.
        if end < len && end > 0 {
            file.seek(SeekFrom::Start(end - 1))?;
            file.read_exact(&mut byte)?;
        }
        if end > len || byte != *b"\n" {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            file,
            at: end,
            rest: Vec::new(),
            long: false,
            ready: Vec::new(),
        })
    }

    fn line(&mut self) -> io::Result<Option<(u64, Vec<u8>)>> {
        while self.ready.is_empty() && self.at > 0 {
            self.fill()?;
        }
        Ok(self.ready.pop())
    }

    fn fill(&mut self) -> io::Result<()> {
        let from = self.at.saturating_sub(CHUNK);
        let mut buf = vec![0; usize::try_from(self.at - from).unwrap_or_default()];
        self.file.seek(SeekFrom::Start(from))?;
        self.file.read_exact(&mut buf)?;
        self.at = from;
        if self.long {
            let Some(end) = buf.iter().rposition(|b| *b == b'\n') else {
                return Ok(());
            };
            buf.truncate(end + 1);
            self.long = false;
        }
        buf.append(&mut self.rest);
        // What stands before the first line end began further up, unless this is the file's beginning.
        let whole = if from == 0 {
            0
        } else {
            let end = buf.iter().position(|b| *b == b'\n');
            end.map_or(buf.len(), |e| e + 1)
        };
        let mut at = from + whole as u64;
        for line in buf[whole..].split_inclusive(|b| *b == b'\n') {
            if line.len() <= LINE_MAX {
                self.ready.push((at, line.to_vec()));
            }
            at += line.len() as u64;
        }
        buf.truncate(whole);
        self.long = buf.len() > LINE_MAX;
        if !self.long {
            self.rest = buf;
        }
        Ok(())
    }
}

// ---- one line --------------------------------------------------------------------------------------------------------

struct Row {
    /// Ms since 1970.
    at: Option<u64>,
    /// The line that it follows.
    after: Option<String>,
    what: What,
}

enum What {
    /// The person's message, which begins a turn.
    Said(Mine),
    /// One that went into the turn that ran.
    Also(Mine),
    /// A turn that no person began: work in the background ended, or another agent wrote.
    Woke,
    /// A message of Claude's, or a piece of one.
    Agent(Value),
    /// What steps gave, each with "it went well".
    Results {
        ended: Vec<(String, bool)>,
        /// These are the person's answers, by the questions' words.
        answers: bool,
        by: Value,
    },
    /// What a command of Claude's own printed, and that command.
    Printed(String, Option<String>),
    /// The person stopped the turn.
    Stopped,
}

struct Mine {
    id: String,
    text: String,
    with: Vec<String>,
    /// A command of Claude's own: it may have nothing to say.
    command: bool,
}

/// `None` for all that a chat does not draw.
fn read(line: &[u8]) -> Option<Row> {
    // Most of a file is other things, some of it very long. What was said has an id of its own.
    let has = |word: &[u8]| line.windows(word.len()).any(|w| w == word);
    if !has(b"\"uuid\"") {
        return None;
    }
    let m: Value = serde_json::from_slice(line).ok()?;
    // What an agent of its own said is that step's business.
    if m["isSidechain"] == true {
        return None;
    }
    let at = m["timestamp"].as_str().and_then(parse_iso_ms);
    let after = m["parentUuid"].as_str().map(str::to_string);
    let kind = text(&m["type"]);
    let what = match kind.as_str() {
        "assistant" => {
            // Its own word for a turn that was stopped.
            let own = m["message"]["model"] == "<synthetic>" && m["isApiErrorMessage"] != true;
            if own && words(&m["message"]["content"]).0 == "No response requested." {
                return None;
            }
            What::Agent(m)
        }
        "user" => user(&m)?,
        // Said while a turn ran: it stands nowhere else.
        "attachment" => {
            let a = &m["attachment"];
            let person = matches!(a["origin"]["kind"].as_str(), None | Some("human"));
            if a["type"] != "queued_command"
                || a["commandMode"] != "prompt"
                || a["isMeta"] == true
                || !person
            {
                return None;
            }
            let id = a["source_uuid"].as_str().or_else(|| m["uuid"].as_str());
            What::Also(mine(id, &a["prompt"]))
        }
        "system" if m["subtype"] == "local_command" => command(&m, m["content"].as_str()?)?,
        _ => return None,
    };
    let at = at.and_then(|at| u64::try_from(at).ok());
    Some(Row { at, after, what })
}

fn user(m: &Value) -> Option<What> {
    let content = &m["message"]["content"];
    let results: Vec<(String, bool)> = (content.as_array().into_iter().flatten())
        .filter(|b| b["type"] == "tool_result")
        .map(|b| (text(&b["tool_use_id"]), b["is_error"] != true))
        .collect();
    if !results.is_empty() {
        let by = &m["toolUseResult"]["answers"];
        return Some(What::Results {
            ended: results,
            answers: by.is_object(),
            by: by.clone(),
        });
    }
    if m["isCompactSummary"] == true {
        return None;
    }
    // A message from the chat itself has no origin (seen with 2.1.358).
    let person = matches!(m["origin"]["kind"].as_str(), None | Some("human"));
    let (said, _) = words(content);
    if !person || said.starts_with("<task-notification>") {
        return Some(What::Woke);
    }
    if m["isMeta"] == true {
        return None;
    }
    if said.starts_with("[Request interrupted by user") && said.ends_with(']') {
        return Some(What::Stopped);
    }
    if let Some(what) = command(m, &said) {
        return Some(what);
    }
    let not = [
        "<local-command-",
        "<bash-stdout>",
        "<bash-stderr>",
        "<system-reminder>",
    ];
    if not.iter().any(|n| said.starts_with(n)) {
        return None;
    }
    let mine = mine(m["uuid"].as_str(), content);
    (!mine.text.is_empty() || !mine.with.is_empty()).then_some(What::Said(mine))
}

/// A command that the person typed, or what it printed.
fn command(m: &Value, said: &str) -> Option<What> {
    let tag = |name: &str| {
        let (_, rest) = said.split_once(&format!("<{name}>"))?;
        rest.split_once(&format!("</{name}>"))
            .map(|(w, _)| w.trim())
    };
    let typed = |words: String| {
        What::Said(Mine {
            id: text(&m["uuid"]),
            text: cut(words),
            with: Vec::new(),
            command: true,
        })
    };
    if said.starts_with("<command-") {
        let name = tag("command-name")?.trim_start_matches('/');
        let line = format!("/{name} {}", tag("command-args").unwrap_or_default());
        return Some(typed(line.trim_end().to_string()));
    }
    if said.starts_with("<bash-input>") {
        return Some(typed(format!("!{}", tag("bash-input")?)));
    }
    if !said.starts_with("<local-command-stdout>") {
        return None;
    }
    let run = &m["commandRun"];
    let of = run["command"].as_str().map(|c| {
        let args = run["args"].as_str().unwrap_or_default();
        let line = format!("/{} {args}", c.trim_start_matches('/'));
        line.trim_end().to_string()
    });
    Some(What::Printed(command_words(said), of))
}

/// The words of a message, and how many pictures it has.
fn words(content: &Value) -> (String, usize) {
    if let Some(all) = content.as_str() {
        return (all.to_string(), 0);
    }
    let blocks = || content.as_array().into_iter().flatten();
    let texts: Vec<&str> = blocks().filter_map(|b| b["text"].as_str()).collect();
    let pictures = blocks().filter(|b| b["type"] == "image").count();
    (texts.join("\n"), pictures)
}

fn mine(id: Option<&str>, content: &Value) -> Mine {
    let (said, pictures) = words(content);
    let (said, files) = attach::apart(&said);
    let mut with = vec![PICTURE.to_string(); pictures.min(attach::MAX)];
    with.extend(files);
    Mine {
        id: id.unwrap_or_default().to_string(),
        text: cut(said.to_string()),
        with,
        command: false,
    }
}

/// The longest message that a chat takes.
fn cut(text: String) -> String {
    if text.len() <= TEXT_MAX {
        return text;
    }
    crate::claude::cut(&text, TEXT_MAX)
}

// ---- the lines as a chat ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Play {
    chat: Chat,
    talk: Claude,
    /// A turn runs, and something of it is to be seen.
    open: bool,
    /// The last thing in it ends a turn.
    done: bool,
    failed: Option<String>,
    /// The message that began the turn is this command.
    command: bool,
    asked: HashMap<String, Vec<Question>>,
}

/// The person took the message back before Claude said anything, and wrote another in its place.
/// `next`: the line that the other one follows.
fn taken_back(row: &Row, next: Option<&str>) -> bool {
    matches!(&row.what, What::Said(m) if !m.command)
        && next.is_some()
        && row.after.as_deref() == next
}

/// `inside`: the turn at the end goes on in the part after this one. `then`: that one begins with a message that follows
/// this line.
fn play(rows: Vec<Row>, inside: bool, then: Option<&str>) -> Vec<Item> {
    let mut p = Play::default();
    let mut rows = rows.into_iter().peekable();
    // Nobody knows when a turn began whose beginning is in the part before this one.
    let mut timed = false;
    while let Some(row) = rows.next() {
        let next = match rows.peek() {
            Some(r) if matches!(r.what, What::Said(_)) => r.after.as_deref(),
            Some(_) => None,
            None => then,
        };
        if taken_back(&row, next) {
            continue;
        }
        // A turn ends with its last line, not with the message that came hours later. What wakes Claude while it works goes
        // into the turn that runs.
        match row.what {
            What::Woke if !p.done => {}
            What::Said(_) | What::Woke => {
                p.end();
                timed = true;
            }
            _ => {}
        }
        if let Some(at) = row.at.filter(|_| timed) {
            p.chat.tick(at);
        }
        let stops = matches!(rows.peek().map(|r| &r.what), Some(What::Stopped));
        p.row(row.what, stops);
    }
    if p.open && inside {
        p.done = true;
        p.end();
        let items = &mut p.chat.items;
        if matches!(items.last(), Some(Item::Answer { parts, .. }) if parts.is_empty()) {
            items.pop();
        } else if let Some(Item::Answer { took, .. }) = items.last_mut() {
            // Its time stands at the turn's last answer.
            *took = None;
        }
    } else {
        p.end();
    }
    p.chat.items
}

impl Play {
    fn end(&mut self) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let end = match self.failed.take() {
            Some(why) => End::Failed(why),
            None if self.done => End::Done,
            None => End::Failed(CUT_OFF.to_string()),
        };
        self.turn_ends(end);
    }

    fn turn_ends(&mut self, end: End) {
        self.chat.apply(Event::TurnEnd(end));
        (self.open, self.done, self.command) = (false, false, false);
        self.failed = None;
        self.talk = Claude::default();
        self.asked.clear();
    }

    fn said(&mut self, m: Mine) {
        self.chat.sent_with(&m.id, &m.text, m.with);
        self.chat.apply(Event::Took(m.id));
        (self.open, self.done) = (true, m.command);
        self.command = m.command;
    }

    fn row(&mut self, what: What, stops: bool) {
        match what {
            What::Said(m) | What::Also(m) => self.said(m),
            What::Woke => {}
            What::Agent(m) => self.agent(&m),
            What::Results { ended, by, .. } => {
                for (id, ok) in ended {
                    match self.asked.remove(&id) {
                        Some(q) => self.answers(id, q, ok.then_some(&by), stops),
                        None => self.chat.apply(Event::StepDone { id, ok }),
                    }
                }
                self.done = false;
            }
            What::Printed(words, of) => {
                if let Some(text) = of.filter(|_| !self.command) {
                    self.end();
                    self.said(Mine {
                        id: String::new(),
                        text,
                        with: Vec::new(),
                        command: true,
                    });
                }
                if !words.is_empty() {
                    self.open = true;
                    self.chat.apply(Event::Text(words));
                }
                self.done = true;
            }
            What::Stopped if self.open => self.turn_ends(End::Stopped),
            What::Stopped => {}
        }
    }

    fn agent(&mut self, m: &Value) {
        let content = &m["message"]["content"];
        for b in content.as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("tool_use") => {
                    self.done = false;
                    if let Some(all) = b["input"]["questions"].as_array()
                        && b["name"] == "AskUserQuestion"
                    {
                        let all = all.iter().map(question).collect();
                        self.asked.insert(text(&b["id"]), all);
                    }
                }
                Some("text") => self.done = true,
                _ => {}
            }
        }
        self.done |= m["message"]["stop_reason"] == "end_turn";
        self.failed = (m["isApiErrorMessage"] == true).then(|| words(content).0);
        for e in self.talk.whole(&m["message"]) {
            self.open = true;
            self.chat.apply(e);
        }
        self.open |= !self.asked.is_empty();
    }

    /// Questions with the person's answers stay in the chat. Those that a stop took away do not, as in a live one.
    fn answers(&mut self, id: String, all: Vec<Question>, by: Option<&Value>, stops: bool) {
        if by.is_none() && stops {
            return;
        }
        let of = |q: &Question| match by.map(|b| &b[&q.text]) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => {
                let picks: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                picks.join(", ")
            }
            _ => String::new(),
        };
        let how = Reply::Answers(all.iter().map(of).collect());
        let kind = AskKind::Questions(all);
        let ask = Ask {
            id: id.clone(),
            kind,
        };
        self.chat.apply(Event::Ask(ask));
        self.chat.replied(&id, &how);
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
