//! The chat's page (`crates/flare/chat/`) and what it and the app say to each other (docs/surfaces/chat-page.md): the
//! document, what the page may ask ([`parse`]), and what it is told ([`Sent`]). Pure: the window's side does the rest.
//!
//! The document is one text made from the program's own files, so nothing of it is on the disk where a tool could change
//! it. It has no network, no frames, and no script but ours.
//!
//! Its look is a copy of T3 Code's (MIT, THIRD-PARTY-NOTICES.md), with Flare's accent: sizes, colours and layout come from
//! there. Its name and logo do not stand in the page.

use std::fmt::Write as _;
use std::ops::Range;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::chat::{Chat, Item, Part, State, Step, Unsent};
use crate::event::{Ask, AskKind, End, Mode, Question, Reply};
use crate::step::Diff;

/// The longest message of the person's, in characters.
pub const TEXT_MAX: usize = 200_000;
/// The longest "what to do instead", and the longest answer to a question.
pub const WORDS_MAX: usize = 20_000;
/// The biggest message of the page, in bytes.
pub const MESSAGE_MAX: usize = 1024 * 1024;
/// How many items the page gets at once: the newest first, then as many more for each [`Req::Older`].
pub const ITEMS: usize = 200;
/// A question takes no answer before it has been open this long, in ms: the click may have been meant for something else.
pub const HOLD_MS: u64 = 500;

/// The page's look. The page has its own colours, a dark and a light set; the app gives it the accent.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// `accent` and `onAccent` (what is drawn on it). The page takes no other.
    pub tokens: Vec<(String, String)>,
    /// The size of the text, in CSS pixels. 14 is the size the page is drawn for.
    pub font_px: f32,
}

impl Theme {
    pub fn message(&self, chat: &str) -> Value {
        let tokens: serde_json::Map<String, Value> = self
            .tokens
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().into()))
            .collect();
        json!({"t": "theme", "chat": chat, "dark": self.dark, "tokens": tokens, "font_px": self.font_px})
    }

    /// The same for the document's first frame.
    fn style(&self) -> String {
        let mut s = format!(
            "font-size:{}px",
            self.font_px.clamp(8.0, 40.0) * 16.0 / 14.0
        );
        for (k, v) in &self.tokens {
            // It stands in an attribute: a colour has none of the characters that could end it.
            let plain = |c: char| c.is_ascii_alphanumeric() || "#(),.% /-".contains(c);
            if matches!(k.as_str(), "accent" | "onAccent") && v.chars().all(plain) {
                let _ = write!(s, ";--{k}:{v}");
            }
        }
        s
    }
}

/// The whole page. `nonce` is new for each one: the policy lets only the script that has it run.
pub fn document(nonce: &str, theme: &Theme) -> String {
    const HTML: &str = include_str!("../../flare/chat/index.html");
    const CSS: &str = include_str!("../../flare/chat/chat.css");
    const MD: &str = include_str!("../../flare/chat/md.js");
    const JS: &str = include_str!("../../flare/chat/chat.js");
    const FONT: &[u8] = include_bytes!("../../../assets/inter/inter-chat.woff2");
    let parts = [
        ("__NONCE__", nonce.to_string()),
        (
            "__THEME__",
            if theme.dark { "dark" } else { "light" }.into(),
        ),
        ("__STYLE__", theme.style()),
        ("__FONT__", STANDARD.encode(FONT)),
        ("__CSS__", CSS.into()),
        ("__JS__", format!("{MD}\n{JS}")),
    ];
    // Only the page's own frame has gaps, so nothing that is put in can open a new one.
    let mut out =
        String::with_capacity(HTML.len() + CSS.len() + MD.len() + JS.len() + 2 * FONT.len());
    let mut rest = HTML;
    while let Some((at, (gap, with))) = parts
        .iter()
        .filter_map(|p| Some((rest.find(p.0)?, p)))
        .min_by_key(|(at, _)| *at)
    {
        out.push_str(&rest[..at]);
        out.push_str(with);
        rest = &rest[at + gap.len()..];
    }
    out.push_str(rest);
    out
}

/// What the page may ask. Nothing else is heard.
#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    Ready,
    Say {
        text: String,
        files: Vec<String>,
    },
    Stop,
    /// The answer to the question with this id. [`Head::takes`] says if it may go to the tool.
    Reply(String, Reply),
    Model(String),
    Mode(String),
    /// What is typed and not sent.
    Draft(String),
    /// The clipboard holds no text: there may be a picture.
    Paste,
    DropFile(String),
    PickFiles,
    Link(String),
    Open {
        path: String,
        line: Option<u32>,
    },
    Copy(String),
    Older,
    /// The person typed "/", and the page has no list yet ([`Head::offers`]).
    Commands,
    Side(Side),
    Changes,
    /// A key that the page does not use, for the app's shortcuts.
    Key {
        code: String,
        mods: Mods,
    },
}

impl Req {
    /// It acts on the window, so it counts only from the chat in front. Every other one counts for the chat it names, also
    /// when another chat came to the front meanwhile: what the person said there would be lost.
    pub fn for_window(&self) -> bool {
        matches!(
            self,
            Req::Key { .. } | Req::PickFiles | Req::Side(_) | Req::Changes
        )
    }
}

/// The switch to the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Go there, when the turn that runs has ended.
    Terminal,
    /// End that turn and go.
    StopAndGo,
    /// Stay here after all.
    Stay,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

/// One message of the page, with the chat it showed then ("" before the first). `None` for anything that is not on the
/// list or is too long.
pub fn parse(message: &str) -> Option<(String, Req)> {
    if message.len() > MESSAGE_MAX {
        return None;
    }
    let v: Value = serde_json::from_str(message).ok()?;
    let chat = v["chat"].as_str().unwrap_or_default();
    if chat.len() > 100 {
        return None;
    }
    let any = |k: &str, max: usize| {
        let s = v[k].as_str()?;
        (s.len() <= max || s.chars().count() <= max).then(|| s.to_string())
    };
    let some = |k: &str, max: usize| any(k, max).filter(|s| !s.is_empty());
    let is = |k: &str| v[k] == true;
    let req = match v["t"].as_str()? {
        "ready" => Req::Ready,
        "say" => {
            let files = words(&v["files"], crate::attach::MAX, 200)?;
            let text = any("text", TEXT_MAX)?;
            if text.trim().is_empty() && files.is_empty() {
                return None;
            }
            Req::Say { text, files }
        }
        "stop" => Req::Stop,
        "reply" => {
            let words = match &v["words"] {
                Value::Null => None,
                _ => Some(some("words", WORDS_MAX)?),
            };
            let mode = match &v["mode"] {
                Value::Null => None,
                _ => Some(Mode::from_name(&some("mode", 100)?)),
            };
            let reply = match (v["how"].as_str()?, words, mode) {
                ("allow", None, None) => Reply::Allow,
                ("allow", None, Some(m)) => Reply::AllowAs(m),
                ("chat", None, None) => Reply::AllowForChat,
                ("deny", None, None) => Reply::Deny,
                ("deny", Some(w), None) => Reply::DenyWith(w),
                _ => return None,
            };
            Req::Reply(some("id", 200)?, reply)
        }
        "answers" => {
            let all = v["answers"].as_array().filter(|a| a.len() <= 20)?;
            let picks: Option<Vec<Vec<String>>> =
                all.iter().map(|p| words_of(p, 50, WORDS_MAX)).collect();
            Req::Reply(some("id", 200)?, Reply::picks(&picks?))
        }
        "model" => Req::Model(some("id", 200)?),
        "mode" => Req::Mode(some("id", 100)?),
        "draft" => Req::Draft(any("text", TEXT_MAX)?),
        "paste" => Req::Paste,
        "drop_file" => Req::DropFile(some("id", 200)?),
        "pick_files" => Req::PickFiles,
        "link" => Req::Link(some("url", 8000).filter(|u| web(u))?),
        "open" => Req::Open {
            path: some("path", 4000).filter(|p| !p.chars().any(char::is_control))?,
            line: match &v["line"] {
                Value::Null => None,
                n => Some(u32::try_from(n.as_u64()?).ok()?),
            },
        },
        "copy" => Req::Copy(some("text", MESSAGE_MAX)?),
        "older" => Req::Older,
        "commands" => Req::Commands,
        "side" if v["to"] == "terminal" => Req::Side(match (is("stop"), is("cancel")) {
            (false, false) => Side::Terminal,
            (true, false) => Side::StopAndGo,
            (false, true) => Side::Stay,
            (true, true) => return None,
        }),
        "changes" => Req::Changes,
        "key" => {
            let mods = words_of(&v["mods"], 4, 10)?;
            let has = |m: &str| mods.iter().any(|x| x == m);
            Req::Key {
                code: some("code", 40)?,
                mods: Mods {
                    ctrl: has("ctrl"),
                    alt: has("alt"),
                    shift: has("shift"),
                    meta: has("meta"),
                },
            }
        }
        _ => return None,
    };
    Some((chat.to_string(), req))
}

/// A list of texts, none longer than `max` characters.
fn words_of(v: &Value, most: usize, max: usize) -> Option<Vec<String>> {
    let all = v.as_array().filter(|a| a.len() <= most)?;
    let one = |x: &Value| {
        let s = x.as_str()?;
        (s.chars().count() <= max).then(|| s.to_string())
    };
    all.iter().map(one).collect()
}

/// The same, where nothing is an empty list.
fn words(v: &Value, most: usize, max: usize) -> Option<Vec<String>> {
    if v.is_null() {
        return Some(Vec::new());
    }
    words_of(v, most, max)
}

/// A whole address of the web, with no character that does not show.
fn web(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/'))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Agent {
    #[default]
    Claude,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
}

/// The switch between chat and terminal, as the page draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Switch {
    /// No switch.
    #[default]
    None,
    Ready,
    /// It goes when the turn has ended.
    Waits,
}

/// How far the app is with the list of the "/" menu, while the chat has none ([`Chat::commands`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Offers {
    /// Nobody asked for it.
    #[default]
    None,
    /// The tool is asked now.
    Asked,
    /// It has said all it has. There may be none.
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Todo {
    Todo,
    Doing,
    Done,
}

/// What the app knows of a chat beside [`Chat`]. What is empty here has no control in the page.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Head {
    pub agent: Agent,
    pub title: String,
    /// The folder's last part.
    pub folder: String,
    /// The tool is being started.
    pub starting: bool,
    /// It cannot go on, and why.
    pub failed: Option<String>,
    /// The id of the model that the tool was started with, and those to pick from. What was picked since then is the
    /// chat's ([`Chat::pick_model`]) and goes over it.
    pub model: String,
    pub models: Vec<Model>,
    /// The modes to pick from. The one that is on comes from the chat.
    pub modes: Vec<Mode>,
    /// The modes a yes to a plan can start.
    pub plan_modes: Vec<Mode>,
    pub switch: Switch,
    pub offers: Offers,
    /// The agent's own to-do list.
    pub plan: Vec<(String, Todo)>,
}

impl Head {
    /// If `reply` may go to the tool: the question `id` is open, has been for [`HOLD_MS`], and was one that takes this
    /// answer. `chat` and `self` are those of the chat that the page's message names, also when another one is in front.
    pub fn takes(&self, chat: &Chat, id: &str, reply: &Reply) -> bool {
        let Some(a) = chat.asks.iter().find(|a| a.id == id) else {
            return false;
        };
        // With no clock there is no "too soon".
        if chat.asked(id).is_some_and(|ms| ms < HOLD_MS) {
            return false;
        }
        match (&a.kind, reply) {
            (_, Reply::Deny) => true,
            (AskKind::Permission { .. } | AskKind::Plan { .. }, Reply::Allow) => true,
            (AskKind::Permission { for_chat, .. }, Reply::AllowForChat) => !for_chat.is_empty(),
            (AskKind::Permission { .. } | AskKind::Plan { .. }, Reply::DenyWith(_)) => {
                words_with_a_no(self)
            }
            (AskKind::Plan { .. }, Reply::AllowAs(m)) => self.plan_modes.contains(m),
            (AskKind::Questions(q), Reply::Answers(a)) => a.len() == q.len(),
            _ => false,
        }
    }

    /// The person may pick only what the chat offers.
    pub fn offers_model(&self, id: &str) -> bool {
        self.models.iter().any(|m| m.id == id)
    }

    pub fn offers_mode(&self, id: &str) -> Option<Mode> {
        let all = &self.modes;
        all.iter().find(|m| m.name() == id).cloned()
    }
}

/// A mode in the words of the page.
pub fn mode_name(m: &Mode) -> &str {
    match m {
        Mode::Ask => "Supervised",
        Mode::AcceptEdits => "Auto-accept edits",
        Mode::Plan => "Plan",
        Mode::Auto => "Auto",
        Mode::DontAsk => "Never ask",
        Mode::Bypass => "Full access",
        Mode::Other(n) => n,
    }
}

fn modes(all: &[Mode]) -> Value {
    all.iter()
        .map(|m| json!({"id": m.name(), "name": mode_name(m)}))
        .collect()
}

fn diff(d: &Diff) -> Value {
    let line = |l: &crate::step::Line| json!([l.sign.to_string(), l.old, l.new, l.text]);
    let lines: Vec<Value> = d.lines.iter().map(line).collect();
    json!({"path": d.path, "add": d.add, "del": d.del, "more": d.more, "lines": lines})
}

fn step(s: &Step) -> Value {
    // What is no object is nothing with a name (a step with no input is null).
    let input = match &s.input.value {
        Value::Object(_) => crate::claude::detail(&s.input.value),
        _ => Vec::new(),
    };
    // The page draws a diff instead of the raw texts of an edit.
    let raw = [
        "content",
        "old_string",
        "new_string",
        "edits",
        "changes",
        "replace_all",
    ];
    let shown = input
        .into_iter()
        .filter(|(k, v)| (s.diffs.is_empty() || !raw.contains(&k.as_str())) && v != "null");
    let input: Vec<Value> = shown.map(|(k, v)| json!([k, v])).collect();
    let diffs: Vec<Value> = s.diffs.iter().map(diff).collect();
    json!({"id": s.id, "kind": s.kind.name(), "title": s.title, "input": input, "cut": s.input.cut,
        "ok": s.ok, "diffs": diffs})
}

fn item(i: &Item, waits: bool) -> Value {
    match i {
        Item::Mine {
            id,
            text,
            with,
            unsent,
        } => {
            json!({"k": "me", "id": id, "text": text, "files": with, "waits": waits, "unsent": unsent})
        }
        Item::Asked(all) => json!({"k": "asked", "all": all}),
        Item::Note(text) => json!({"k": "note", "text": text}),
        Item::Answer { parts, end, took } => {
            let (end, error) = match end {
                None => (Value::Null, ""),
                Some(End::Done) => ("done".into(), ""),
                Some(End::Stopped) => ("stopped".into(), ""),
                Some(End::Failed(e)) => ("failed".into(), e.as_str()),
            };
            let part = |p: &Part| match p {
                Part::Text(t) => json!({"p": "text", "text": t}),
                Part::Steps(s) => {
                    json!({"p": "steps", "steps": s.iter().map(step).collect::<Vec<_>>()})
                }
            };
            let parts: Vec<Value> = parts.iter().map(part).collect();
            json!({"k": "ai", "parts": parts, "end": end, "error": error, "took": took})
        }
    }
}

fn ask(a: &Ask, head: &Head) -> Value {
    match &a.kind {
        AskKind::Permission {
            tool,
            title,
            detail,
            for_chat,
        } => {
            json!({"id": a.id, "kind": "permission", "tool": tool, "title": title, "detail": detail,
            "for_chat": for_chat, "words": words_with_a_no(head)})
        }
        AskKind::Questions(q) => {
            let one = |q: &Question| {
                json!({"header": q.header, "text": q.text, "options": q.options, "many": q.many,
                    "free": q.free, "secret": q.secret})
            };
            let q: Vec<Value> = q.iter().map(one).collect();
            json!({"id": a.id, "kind": "questions", "questions": q})
        }
        AskKind::Plan { plan, detail } => {
            json!({"id": a.id, "kind": "plan", "plan": plan, "detail": detail, "modes": modes(&head.plan_modes)})
        }
    }
}

/// The messages that the tool never took ([`Chat::take_unsent`]), for the field of `chat`. `None`: there are none.
pub fn unsent(chat: &str, all: &[Unsent]) -> Option<Value> {
    let one = |u: &Unsent| json!({"id": u.id, "text": u.text, "files": u.with});
    let list: Vec<Value> = all.iter().map(one).collect();
    (!list.is_empty()).then(|| json!({"t": "unsent", "chat": chat, "all": list}))
}

/// Codex takes no words with a no.
fn words_with_a_no(head: &Head) -> bool {
    head.agent == Agent::Claude
}

/// What the page has now, so that only what changed is sent. One for the page, not one for each chat.
#[derive(Debug, Default)]
pub struct Sent {
    chat: String,
    /// The page has nothing of the chat yet.
    fresh: bool,
    /// The head as it was sent, without the time.
    rest: Value,
    /// The first item it has, and those from there, each with "the tool has not taken it".
    from: usize,
    items: Vec<(Item, bool)>,
}

/// What came to an answer that is being written, by the number of its part.
enum More<'a> {
    /// At the end of a text, or a new one.
    Text(usize, &'a str),
    /// Steps that are new or changed, by their number in the part.
    Steps(usize, Vec<(usize, &'a Step)>),
}

/// The same answer with more in it: only that. A long turn has hundreds of steps, each with its diff, and none of them is
/// sent again for the next one.
fn grown<'a>(old: &Item, new: &'a Item) -> Option<Vec<More<'a>>> {
    let (
        Item::Answer {
            parts: old,
            end: None,
            ..
        },
        Item::Answer {
            parts: new,
            end: None,
            ..
        },
    ) = (old, new)
    else {
        return None;
    };
    if old.len() > new.len() {
        return None;
    }
    let mut more = Vec::new();
    for (n, part) in new.iter().enumerate() {
        match (old.get(n), part) {
            (None, Part::Text(t)) => more.push(More::Text(n, t)),
            (Some(Part::Text(o)), Part::Text(t)) => {
                let new = t.strip_prefix(o.as_str())?;
                if !new.is_empty() {
                    more.push(More::Text(n, new));
                }
            }
            (had @ (None | Some(Part::Steps(_))), Part::Steps(steps)) => {
                let had = match had {
                    Some(Part::Steps(s)) => &s[..],
                    _ => &[],
                };
                if had.len() > steps.len() {
                    return None;
                }
                let new = steps.iter().enumerate();
                let new: Vec<_> = new.filter(|(k, s)| had.get(*k) != Some(*s)).collect();
                if !new.is_empty() {
                    more.push(More::Steps(n, new));
                }
            }
            _ => return None,
        }
    }
    Some(more)
}

/// Puts `more` in the copy of what the page has: the whole answer is not copied for each word.
fn put(had: &mut Item, more: &[More]) {
    let Item::Answer { parts, .. } = had else {
        return;
    };
    for m in more {
        match m {
            More::Text(n, t) => match parts.get_mut(*n) {
                Some(Part::Text(had)) => had.push_str(t),
                _ => parts.push(Part::Text((*t).to_string())),
            },
            More::Steps(n, steps) => {
                if parts.len() <= *n {
                    parts.push(Part::Steps(Vec::new()));
                }
                let Some(Part::Steps(had)) = parts.get_mut(*n) else {
                    continue;
                };
                for (k, s) in steps {
                    match had.get_mut(*k) {
                        Some(h) => *h = (*s).clone(),
                        None => had.push((*s).clone()),
                    }
                }
            }
        }
    }
}

impl Sent {
    /// The chat the page shows. A message from it can name the one before: see [`Req::for_window`].
    pub fn chat(&self) -> &str {
        &self.chat
    }

    /// The page shows `chat` from here on, or it was loaded anew: it has nothing of it.
    pub fn show(&mut self, chat: &str) {
        *self = Sent {
            chat: chat.to_string(),
            fresh: true,
            ..Sent::default()
        };
    }

    fn set(&self, range: Range<usize>) -> Vec<Value> {
        let one = |n: usize| {
            let (i, waits) = &self.items[n - self.from];
            json!([n, item(i, *waits)])
        };
        range.map(one).collect()
    }

    fn message(&self, chat: &Chat, all: bool, set: Vec<Value>) -> Value {
        let mut m = self.rest.clone();
        m["t"] = "chat".into();
        m["chat"] = self.chat.as_str().into();
        m["all"] = all.into();
        m["from"] = self.from.into();
        m["older"] = (self.from > 0).into();
        m["len"] = chat.items.len().into();
        m["set"] = set.into();
        m["since"] = chat.since().into();
        m
    }

    /// The messages that bring the page up to date. None when it is.
    pub fn news(&mut self, chat: &Chat, head: &Head) -> Vec<Value> {
        let rest = rest(chat, head);
        let now = |n: usize| {
            let i = &chat.items[n];
            (i, matches!(i, Item::Mine { id, .. } if chat.waits(id)))
        };
        let len = chat.items.len();
        if self.fresh || len < self.from {
            self.fresh = false;
            self.from = len.saturating_sub(ITEMS);
            self.items = (self.from..len)
                .map(now)
                .map(|(i, w)| (i.clone(), w))
                .collect();
            self.rest = rest;
            return vec![self.message(chat, true, self.set(self.from..len))];
        }
        let shorter = self.from + self.items.len() > len;
        self.items.truncate(len - self.from);
        let (mut set, mut more) = (Vec::new(), Vec::new());
        for n in self.from..len {
            let (i, waits) = now(n);
            let Some(had) = self.items.get_mut(n - self.from) else {
                self.items.push((i.clone(), waits));
                set.push(n);
                continue;
            };
            if had.0 == *i && had.1 == waits {
                continue;
            }
            match grown(&had.0, i) {
                Some(new) => {
                    put(&mut had.0, &new);
                    more.extend(new.iter().map(|m| match m {
                        More::Text(part, text) => {
                            json!({"t": "append", "chat": self.chat, "item": n, "part": part, "text": text})
                        }
                        More::Steps(part, steps) => {
                            let set: Vec<Value> = steps.iter().map(|(k, s)| json!([k, step(s)])).collect();
                            json!({"t": "steps", "chat": self.chat, "item": n, "part": part, "set": set})
                        }
                    }));
                }
                None => {
                    set.push(n);
                    *had = (i.clone(), waits);
                }
            }
        }
        let mut out = Vec::new();
        if !set.is_empty() || shorter || rest != self.rest {
            self.rest = rest;
            let set = set.into_iter().flat_map(|n| self.set(n..n + 1)).collect();
            out.push(self.message(chat, false, set));
        }
        out.extend(more);
        out
    }

    /// For [`Req::Older`]: the items before the first one. `None`: it has them all. Call [`Sent::news`] before it.
    pub fn older(&mut self, chat: &Chat) -> Option<Value> {
        if self.fresh || self.from == 0 || self.from > chat.items.len() {
            return None;
        }
        let (to, from) = (self.from, self.from.saturating_sub(ITEMS));
        let old = chat.items[from..to].iter().map(|i| (i.clone(), false));
        self.items.splice(0..0, old);
        self.from = from;
        Some(self.message(chat, false, self.set(from..to)))
    }
}

fn rest(chat: &Chat, head: &Head) -> Value {
    let state = if head.failed.is_some() {
        "failed"
    } else if head.starting {
        "starting"
    } else {
        match chat.state() {
            State::Idle => "idle",
            State::Working => "working",
            State::NeedsYou => "needs",
        }
    };
    let models: Vec<Value> = head
        .models
        .iter()
        .map(|m| json!({"id": m.id, "name": m.name, "about": m.about}))
        .collect();
    let commands: Vec<Value> = chat
        .commands
        .iter()
        .map(|c| json!({"name": c.name, "about": c.about, "args": c.args}))
        .collect();
    let offers = match head.offers {
        _ if !chat.commands.is_empty() => "ready",
        Offers::None => "none",
        Offers::Asked => "asked",
        Offers::Ready => "ready",
        Offers::Failed => "failed",
    };
    let asks: Vec<Value> = chat.asks.iter().map(|a| ask(a, head)).collect();
    let agent = match head.agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
    };
    let context = match (chat.usage.context, chat.usage.window) {
        (Some(used), Some(max)) if max > 0 => json!({"used": used, "max": max}),
        _ => Value::Null,
    };
    let steps: Vec<Value> = head
        .plan
        .iter()
        .map(|(text, s)| {
            let state = match s {
                Todo::Todo => "todo",
                Todo::Doing => "doing",
                Todo::Done => "done",
            };
            json!({"text": text, "state": state})
        })
        .collect();
    let plan = if steps.is_empty() {
        Value::Null
    } else {
        json!({"steps": steps})
    };
    json!({
        "agent": agent,
        "title": head.title, "folder": head.folder, "state": state,
        "error": head.failed.as_deref().unwrap_or_default(),
        "model": chat.model_pick().unwrap_or(&head.model), "models": models,
        "mode": chat.mode.as_ref().map_or("", Mode::name), "modes": modes(&head.modes),
        "context": context, "commands": commands, "offers": offers, "asks": asks, "plan": plan,
        "switch": match head.switch { Switch::None => "none", Switch::Ready => "ready", Switch::Waits => "waits" },
    })
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
