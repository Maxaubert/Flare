//! Codex without its terminal: `codex app-server`, JSON-RPC lines in and out.
//!
//! Recorded from codex-cli 0.180.0 on 2026-12-27. What is asked for, and when, follows T3 Code's `CodexAdapter.ts` (MIT):
//! a message into a turn that runs is a `turn/steer`, and only its own `userMessage` item says that it was taken. Other than
//! there, one process has one chat, and Codex's own settings decide what it may do.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use flare_shells::env::TAB_TOKEN_VAR;
use serde_json::{Map, Value, json};

use crate::attach::Attachments;
use crate::claude::{cut, detail, other, quiet, shown, text, title};
use crate::event::{Ask, AskKind, Command, End, Event, Question, Refusal, Reply, Tokens, Usage};
use crate::input::Input;
use crate::offers::useful;
use crate::page::Agent;
use crate::run::Talk;
use crate::step::{Kind, of_codex};

/// The program's arguments.
pub const ARGS: [&str; 1] = ["app-server"];
const TITLE_MAX: usize = 90;

/// The words that [`Codex::heard`] reads. Any other one is an [`Event::Other`].
const READ: [&str; 8] = [
    "account/rateLimits/updated",
    "item/started",
    "item/completed",
    "item/agentMessage/delta",
    "serverRequest/resolved",
    "thread/tokenUsage/updated",
    "turn/started",
    "turn/completed",
];
/// Items that are no step, and say nothing here.
const QUIET: [&str; 3] = ["userMessage", "agentMessage", "reasoning"];

/// How to start a chat.
#[derive(Debug, Clone, Default)]
pub struct Start {
    /// `None` for the person's own default.
    pub model: Option<String>,
    /// The session to go on with.
    pub session: Option<String>,
    pub folder: String,
    pub instructions: String,
    /// Settings for this run only, by Codex's dotted names (`mcp_servers.x`: the person's other servers stay).
    pub config: Value,
    /// The app's name, as Codex's service hears it.
    pub client: String,
    /// More arguments of the program (`-c key=value`). Never a secret: other programs can read an argument.
    pub extra: Vec<String>,
    /// Names of variables that Codex itself needs and the commands it runs must not see. The tab's token is always one.
    pub secrets: Vec<String>,
}

impl Start {
    /// The thread's settings. Codex hands its own environment to every command it runs, so each secret is set to an empty
    /// text there; the rest of the person's own policy stays.
    fn settings(&self) -> Value {
        let mut all = self.config.as_object().cloned().unwrap_or_else(Map::new);
        let names = self.secrets.iter().map(String::as_str);
        for n in names.chain([TAB_TOKEN_VAR]) {
            all.insert(format!("shell_environment_policy.set.{n}"), json!(""));
        }
        all.into()
    }

    /// The program's arguments. The person's text is never one of them.
    pub fn args(&self) -> Vec<String> {
        let all = ARGS.iter().map(|a| (*a).to_string());
        all.chain(self.extra.iter().cloned()).collect()
    }
}

/// What one of our requests was for.
enum Asked {
    Hello,
    Account,
    Open,
    Turn,
    Steer(Message),
    Other,
}

#[derive(Debug, Clone)]
struct Message {
    /// Its place in the order they were said.
    n: u64,
    id: String,
    /// Its words, pictures and files, as a turn takes them.
    input: Value,
}

/// A question that waits for the person.
struct Waiting {
    /// Its id as it came: a number or a text.
    id: Value,
    /// Codex's own agents have threads of their own.
    thread: String,
    how: How,
}

enum How {
    /// Yes, yes for the chat (when offered), no.
    Pick(Value, Option<Value>, Value),
    /// The questions' ids.
    Answers(Vec<String>),
}

/// The talks of this app so far ([`Codex::ask_id`]).
static TALKS: AtomicU64 = AtomicU64::new(0);

pub struct Codex {
    start: Start,
    /// Which talk of this app it is.
    talk: u64,
    /// The model for the next turn, the one of the newest turn, and the last one that did its work.
    model: Option<String>,
    on: Option<String>,
    good: Option<String>,
    requests: u64,
    asked: HashMap<u64, Asked>,
    /// The session, once it is up, and its turn.
    thread: Option<String>,
    turn: Option<String>,
    /// A turn was asked for and has no id yet.
    turning: bool,
    /// Messages Codex does not have yet, and those it has and did not say it took.
    said_so_far: u64,
    queue: VecDeque<Message>,
    given: Vec<Message>,
    /// The one that the turn began with.
    first: Option<String>,
    /// This turn takes no more messages: what comes waits for its end.
    full: bool,
    stopping: bool,
    /// The messages that the stop dropped, as the turn had not taken them.
    dropped: Vec<String>,
    waiting: HashMap<String, Waiting>,
    /// The file changes under way, each with its thread: a question about one does not say what it changes.
    changes: HashMap<String, (String, Value)>,
    streamed: HashSet<String>,
    said: bool,
    gap: bool,
    /// All that the session used before this turn, and with its newest answer.
    before: Option<Tokens>,
    total: Option<Tokens>,
    limits: Limits,
    /// Why the turn that ends now failed, in Flare's word for it.
    failed: Option<&'static str>,
    out: Vec<String>,
}

/// How full the limits of the account are, as Codex says it while it works. Each limit has two windows (hours and a week).
#[derive(Default)]
struct Limits {
    all: HashMap<String, [Option<(f64, i64)>; 2]>,
    /// The one that was told about last: the model that answers uses it.
    newest: String,
}

impl Limits {
    /// Codex says only what changed: a window that it leaves out is as it was.
    fn told(&mut self, r: &Value) {
        if let Some(id) = r["limitId"].as_str() {
            self.newest = id.to_string();
        }
        let has = self.all.entry(self.newest.clone()).or_default();
        for (had, w) in has.iter_mut().zip([&r["primary"], &r["secondary"]]) {
            if let (Some(used), Some(at)) = (w["usedPercent"].as_f64(), w["resetsAt"].as_i64()) {
                *had = Some((used, at));
            }
        }
    }

    /// When the used-up one takes work again, in seconds of the clock. None: Codex did not say.
    fn resets(&self) -> Option<i64> {
        let all = self.all.get(&self.newest)?.iter().flatten();
        let full = all.filter(|(used, _)| *used >= 100.0);
        full.map(|(_, at)| *at).max()
    }
}

/// Codex's own word for why a turn failed, in the words that a tab knows. Never read out of its text.
fn reason(error: &Value) -> Option<&'static str> {
    match error["codexErrorInfo"].as_str()? {
        "usageLimitExceeded" => Some("rate_limit"),
        "unauthorized" => Some("authentication_failed"),
        _ => None,
    }
}

impl Codex {
    pub fn new(start: Start) -> Self {
        Self {
            model: start.model.clone(),
            on: None,
            good: start.model.clone(),
            start,
            talk: TALKS.fetch_add(1, Ordering::Relaxed),
            requests: 0,
            asked: HashMap::new(),
            thread: None,
            turn: None,
            turning: false,
            said_so_far: 0,
            queue: VecDeque::new(),
            given: Vec::new(),
            first: None,
            full: false,
            stopping: false,
            dropped: Vec::new(),
            waiting: HashMap::new(),
            changes: HashMap::new(),
            streamed: HashSet::new(),
            said: false,
            gap: false,
            before: None,
            total: None,
            limits: Limits::default(),
            failed: None,
            out: Vec::new(),
        }
    }

    fn request(&mut self, method: &str, params: &Value, what: Asked) {
        self.requests += 1;
        self.asked.insert(self.requests, what);
        let m = json!({"id": self.requests, "method": method, "params": params});
        self.out.push(m.to_string());
    }

    /// Sends what waits, as far as Codex can take it now.
    fn flush(&mut self) {
        let Some(thread) = self.thread.clone() else {
            return;
        };
        if self.turning || self.stopping || self.full {
            return;
        }
        while let Some(m) = self.queue.pop_front() {
            let mut p = json!({"threadId": thread, "clientUserMessageId": m.id, "input": m.input});
            self.given.push(m.clone());
            if let Some(turn) = &self.turn {
                p["expectedTurnId"] = json!(turn);
                self.request("turn/steer", &p, Asked::Steer(m));
                continue;
            }
            if let Some(model) = &self.model {
                p["model"] = json!(model);
            }
            self.on.clone_from(&self.model);
            self.turning = true;
            self.first = Some(m.id);
            self.request("turn/start", &p, Asked::Turn);
            // The next ones go into this turn, once it has an id.
            return;
        }
    }

    /// Codex did not take these after all: they wait again, in the order they were said.
    fn again(&mut self, all: Vec<Message>) {
        self.queue.extend(all);
        self.queue.make_contiguous().sort_by_key(|m| m.n);
    }

    fn interrupt(&mut self) {
        if let (Some(thread), Some(turn)) = (&self.thread, &self.turn) {
            let p = json!({"threadId": thread, "turnId": turn});
            self.request("turn/interrupt", &p, Asked::Other);
        }
    }

    /// The turn has its id.
    fn turn_is(&mut self, id: String) {
        if id.is_empty() || self.turn.as_ref() == Some(&id) {
            return;
        }
        self.turning = false;
        self.turn = Some(id);
        if self.stopping {
            self.interrupt();
        }
        self.flush();
    }

    /// Codex's answer to a request of ours.
    fn answered(&mut self, id: u64, m: &Value) -> Vec<Event> {
        let Some(what) = self.asked.remove(&id) else {
            return Vec::new();
        };
        let error = m.get("error").map(|e| text(&e["message"]));
        let r = &m["result"];
        match (what, error) {
            (Asked::Hello | Asked::Open, Some(e)) => return closed(e),
            (Asked::Hello, None) => {
                self.out.push(json!({"method": "initialized"}).to_string());
                self.request("account/read", &json!({}), Asked::Account);
            }
            (Asked::Account, error) => {
                if error.is_none() && r["account"].is_null() && r["requiresOpenaiAuth"] == true {
                    return closed(
                        "Codex is not signed in. Sign in once in a terminal with: codex login"
                            .into(),
                    );
                }
                self.open();
            }
            (Asked::Open, None) => {
                let session = text(&r["thread"]["id"]);
                self.thread = Some(session.clone());
                // Codex keeps the model of a turn for those that come: to go back from a refused one, it needs a name.
                if self.good.is_none() {
                    self.good = r["model"].as_str().map(String::from);
                }
                let mut out = vec![Event::Ready {
                    session,
                    model: text(&r["model"]),
                }];
                let dropped = std::mem::take(&mut self.dropped);
                out.extend(dropped.into_iter().map(Event::NotTaken));
                if std::mem::take(&mut self.stopping) {
                    out.push(Event::TurnEnd(End::Stopped));
                }
                self.flush();
                return out;
            }
            (Asked::Turn, None) => self.turn_is(text(&r["turn"]["id"])),
            (Asked::Turn, Some(e)) => {
                self.turning = false;
                return self.over(End::Failed(e));
            }
            // The turn ended meanwhile, or takes none: the message goes first in the next one.
            (Asked::Steer(m), Some(_)) => {
                if let Some(at) = self.given.iter().position(|g| g.id == m.id) {
                    self.given.remove(at);
                    if self.stopping {
                        // The stop was for this one too.
                        self.dropped.push(m.id);
                    } else {
                        self.again(vec![m]);
                        self.full = self.turn.is_some();
                        self.flush();
                    }
                }
            }
            (Asked::Steer(_) | Asked::Other, _) => {}
        }
        Vec::new()
    }

    fn open(&mut self) {
        let mut p = json!({
            "cwd": self.start.folder,
            "config": self.start.settings(),
        });
        // An empty text would stand in for the ones in the person's own settings.
        if !self.start.instructions.is_empty() {
            p["developerInstructions"] = json!(self.start.instructions);
        }
        if let Some(m) = &self.model {
            p["model"] = json!(m);
        }
        let how = if let Some(s) = &self.start.session {
            p["threadId"] = json!(s);
            p["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        self.request(how, &p, Asked::Open);
    }

    /// A thread's turn ended: Codex takes back its own questions. One of another thread that waits gets a no, or that
    /// agent would wait for ever for a card that is gone.
    fn asks_end(&mut self, thread: &str) -> Vec<Event> {
        self.changes.retain(|_, (t, _)| t != thread);
        let main = self.thread.as_deref() == Some(thread);
        let gone = |w: &Waiting| main || w.thread == thread;
        let ids: Vec<String> = (self.waiting.iter())
            .filter(|(_, w)| gone(w))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            if self.waiting.get(id).is_some_and(|w| w.thread != thread) {
                self.reply(id, &Reply::Deny);
            }
            self.waiting.remove(id);
        }
        ids.into_iter().map(Event::AskGone).collect()
    }

    /// The turn ended.
    fn over(&mut self, end: End) -> Vec<Event> {
        self.turn = None;
        self.before = self.total;
        self.full = false;
        (self.said, self.gap) = (false, false);
        self.streamed.clear();
        let thread = self.thread.clone().unwrap_or_default();
        let mut out = self.asks_end(&thread);
        let mut left = std::mem::take(&mut self.given);
        let first = self.first.take();
        // What was handed over before a stop goes with it, however the turn ended.
        let stopped = std::mem::take(&mut self.stopping);
        let mut dropped = std::mem::take(&mut self.dropped);
        // A turn that is done answered the message it began with, also when Codex never named it (a hook of the person's
        // blocked it, or Codex names it otherwise). Sent again, that one would begin turn after turn.
        let at = left.iter().position(|m| Some(&m.id) == first.as_ref());
        if let Some(at) = at.filter(|_| end == End::Done) {
            out.push(Event::Took(left.remove(at).id));
        }
        if stopped {
            dropped.extend(left.drain(..).map(|m| m.id));
        }
        let end = if stopped && end != End::Done {
            End::Stopped
        } else {
            end
        };
        match end {
            // It dropped them, as Claude Code does, also when nobody here told it to stop.
            End::Stopped => dropped.extend(left.into_iter().map(|m| m.id)),
            // It ended before it read them: they begin the next turn.
            End::Done => {
                // An answer to one of them that is still on its way says nothing new.
                for a in self.asked.values_mut() {
                    if matches!(a, Asked::Steer(_)) {
                        *a = Asked::Other;
                    }
                }
                self.again(left);
            }
            // It failed before it said that it took them: this is their answer.
            End::Failed(_) => out.extend(left.into_iter().map(|m| Event::Took(m.id))),
        }
        let late = end == End::Done && !dropped.is_empty();
        let why = self.failed.take();
        if let (End::Failed(_), Some(why)) = (&end, why) {
            let resets = self.limits.resets().filter(|_| why == "rate_limit");
            out.extend(resets.map(Event::Resets));
            out.push(Event::Why(why.into()));
        }
        let model = self.model_after(&end);
        out.extend(dropped.into_iter().map(Event::NotTaken));
        out.push(Event::TurnEnd(end));
        out.extend(model);
        // It was done before the stop came; the messages that waited were stopped.
        out.extend(late.then_some(Event::TurnEnd(End::Stopped)));
        self.flush();
        out
    }

    /// What a turn's end says of the model it ran with. A refused one is sent with each turn, so it would fail every one that
    /// comes: the one before it is on again.
    fn model_after(&mut self, end: &End) -> Option<Event> {
        let id = self.on.clone().filter(|_| self.on != self.good)?;
        match end {
            End::Done => {
                self.good = Some(id.clone());
                Some(Event::Model(id))
            }
            // Only when it is about the model: a used-up limit is no reason to go back.
            End::Failed(why) if why.contains(&id) => {
                // Another one may have been picked since.
                if self.model == self.on {
                    self.model.clone_from(&self.good);
                }
                let why = shown(why);
                Some(Event::Refused(Refusal::Model { id, why }))
            }
            End::Failed(_) | End::Stopped => None,
        }
    }

    fn heard(&mut self, method: &str, p: &Value) -> Vec<Event> {
        let item = &p["item"];
        match method {
            "item/started" if item["type"] == "fileChange" => {
                let of = (text(&p["threadId"]), item["changes"].clone());
                self.changes.insert(text(&item["id"]), of);
            }
            "serverRequest/resolved" => {
                let id = self.ask_id(&p["requestId"]);
                let gone = self.waiting.remove(&id).map(|_| Event::AskGone(id));
                return gone.into_iter().collect();
            }
            // The account's, so of no thread.
            "account/rateLimits/updated" => {
                self.limits.told(&p["rateLimits"]);
                return Vec::new();
            }
            _ => {}
        }
        // An agent of its own has a thread of its own: what else it says is that step's business.
        if p["threadId"].as_str() != self.thread.as_deref() {
            return if method == "turn/completed" {
                self.asks_end(&text(&p["threadId"]))
            } else {
                Vec::new()
            };
        }
        match method {
            "turn/started" => self.turn_is(text(&p["turn"]["id"])),
            "turn/completed" => {
                let turn = &p["turn"];
                if self.turn.is_some() && turn["id"].as_str() != self.turn.as_deref() {
                    return Vec::new();
                }
                self.failed = reason(&turn["error"]);
                return self.over(match turn["status"].as_str() {
                    Some("completed") => End::Done,
                    Some("interrupted") => End::Stopped,
                    _ => End::Failed(text(&turn["error"]["message"])),
                });
            }
            "item/started" => return self.began(&p["item"]),
            "item/completed" => return self.done(&p["item"]),
            "thread/tokenUsage/updated" => return self.usage(&p["tokenUsage"]),
            "item/agentMessage/delta" => {
                self.streamed.insert(text(&p["itemId"]));
                return self.text(&p["delta"]);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Codex counts the whole session: a turn is what came on top.
    fn usage(&mut self, u: &Value) -> Vec<Event> {
        let (Some(total), Some(last)) = (tokens(&u["total"]), tokens(&u["last"])) else {
            return Vec::new();
        };
        // Of a session that goes on, what was before is known with its first answer only.
        let before = *self.before.get_or_insert_with(|| less(total, last));
        self.total = Some(total);
        vec![Event::Usage(Usage {
            turn: Some(less(total, before)),
            context: u["last"]["totalTokens"].as_u64(),
            window: u["modelContextWindow"].as_u64(),
        })]
    }

    fn text(&mut self, t: &Value) -> Vec<Event> {
        let t = text(t);
        if t.is_empty() {
            return Vec::new();
        }
        self.said = true;
        let gap = if std::mem::take(&mut self.gap) {
            "\n\n"
        } else {
            ""
        };
        vec![Event::Text(format!("{gap}{t}"))]
    }

    fn began(&mut self, i: &Value) -> Vec<Event> {
        match i["type"].as_str() {
            Some("userMessage") => {
                let id = text(&i["clientId"]);
                let Some(at) = self.given.iter().position(|m| m.id == id) else {
                    return Vec::new();
                };
                self.given.remove(at);
                return vec![Event::Took(id)];
            }
            Some("agentMessage") => self.gap = self.said,
            _ => {}
        }
        match step(i) {
            Some(_) if quiet(&tool(i)) => Vec::new(),
            Some(title) => vec![Event::Step {
                id: text(&i["id"]),
                title,
                kind: kind(i),
                input: Input::of(&given(i)),
                diffs: of_codex(&i["changes"]),
            }],
            None => unread("item/started", i),
        }
    }

    fn done(&mut self, i: &Value) -> Vec<Event> {
        let id = text(&i["id"]);
        if i["type"] == "agentMessage" {
            return if self.streamed.contains(&id) {
                Vec::new()
            } else {
                self.text(&i["text"])
            };
        }
        if step(i).is_none() {
            return unread("item/completed", i);
        }
        let ok = i["status"].as_str().is_none_or(|s| s == "completed");
        vec![Event::StepDone { id, ok }]
    }

    /// It asks for something, and waits.
    fn asks(&mut self, id: &Value, method: &str, p: &Value) -> Vec<Event> {
        let pick = |s: &str| json!({"decision": s});
        let (kind, how) = match method {
            "item/commandExecution/requestApproval" => {
                // A no is always possible. This one ends the turn too, and Codex may offer no other.
                let no = if !takes(p, "decline") && takes(p, "cancel") {
                    pick("cancel")
                } else {
                    pick("decline")
                };
                if !takes(p, "accept") {
                    self.reply_raw(id, &no);
                    return vec![Event::Refused(Refusal::Answers)];
                }
                let session = takes(p, "acceptForSession").then(|| pick("acceptForSession"));
                let kind = command(p, session.is_some());
                (kind, How::Pick(pick("accept"), session, no))
            }
            "item/fileChange/requestApproval" => {
                // Of the same thread, and with something in it: a yes for more than once is only for what the person can
                // read.
                let of = self.changes.get(p["itemId"].as_str().unwrap_or_default());
                let of = of.filter(|(thread, all)| {
                    p["threadId"] == **thread && all.as_array().is_some_and(|a| !a.is_empty())
                });
                let session = of.map(|_| pick("acceptForSession"));
                (
                    files(p, of.map(|(_, c)| c)),
                    How::Pick(pick("accept"), session, pick("decline")),
                )
            }
            "item/permissions/requestApproval" => {
                let give = |scope: &str| json!({"permissions": p["permissions"], "scope": scope});
                let mut detail = detail(&p["permissions"]);
                detail.extend(rest(p, &["permissions"]));
                detail.extend(why(p));
                let kind = AskKind::Permission {
                    tool: "more access".into(),
                    title: "Get more access".into(),
                    detail,
                    for_chat: vec!["The same access".into()],
                };
                let no = json!({"permissions": {}, "scope": "turn"});
                (kind, How::Pick(give("turn"), Some(give("session")), no))
            }
            "mcpServer/elicitation/request" => match elicitation(p) {
                Some(x) => x,
                None => {
                    // A form or a page we do not show. A "no" may be kept as the person's; this is not.
                    self.reply_raw(id, &json!({"action": "cancel"}));
                    let of = shown(&text(&p["serverName"]));
                    return vec![Event::Refused(Refusal::Form(of))];
                }
            },
            "item/tool/requestUserInput" => {
                let q: Vec<&Value> = p["questions"].as_array().into_iter().flatten().collect();
                let ids = q.iter().map(|q| text(&q["id"])).collect();
                let q = q.into_iter().map(question).collect();
                (AskKind::Questions(q), How::Answers(ids))
            }
            _ => {
                // With no answer the turn would wait for ever.
                let e = json!({"code": -32601, "message": "not supported here"});
                self.out.push(json!({"id": id, "error": e}).to_string());
                return other(method, "", p.clone());
            }
        };
        let key = self.ask_id(id);
        let waiting = Waiting {
            id: id.clone(),
            thread: text(&p["threadId"]),
            how,
        };
        self.waiting.insert(key.clone(), waiting);
        vec![Event::Ask(Ask { id: key, kind })]
    }

    /// Our name for a request of Codex's (a number or a text). Each process counts from 0 again: with the talk in it, a late
    /// yes to a question of the one before is no answer to a question of this one.
    fn ask_id(&self, id: &Value) -> String {
        format!("codex-{}-{id}", self.talk)
    }

    fn reply_raw(&mut self, id: &Value, result: &Value) {
        self.out
            .push(json!({"id": id, "result": result}).to_string());
    }
}

impl Talk for Codex {
    fn hello(&mut self) {
        let p = json!({
            "clientInfo": {"name": self.start.client, "title": self.start.client, "version": env!("CARGO_PKG_VERSION")},
            // The words that nothing here reads stay away.
            "capabilities": {"experimentalApi": true, "optOutNotificationMethods": [
                "turn/diff/updated", "item/commandExecution/outputDelta", "item/reasoning/textDelta",
                "item/reasoning/summaryTextDelta",
            ]},
        });
        self.request("initialize", &p, Asked::Hello);
    }

    fn say_with(&mut self, id: &str, text: &str, with: &Attachments) {
        self.said_so_far += 1;
        self.queue.push_back(Message {
            n: self.said_so_far,
            id: id.to_string(),
            input: with.for_codex(text),
        });
        self.flush();
    }

    /// From the next turn on.
    fn model(&mut self, model: &str) {
        self.model = Some(model.to_string());
    }

    fn stop(&mut self) -> bool {
        let waits = !self.queue.is_empty();
        // With no turn yet: as soon as there is something to stop.
        let stops = self.turn.is_some()
            || self.turning
            || (waits && self.thread.is_none())
            || self.stopping;
        if stops {
            self.stopping = true;
            self.dropped.extend(self.queue.drain(..).map(|m| m.id));
            self.interrupt();
        }
        stops
    }

    fn reply(&mut self, id: &str, reply: &Reply) -> bool {
        let Some(w) = self.waiting.get(id) else {
            return false;
        };
        let result = match (&w.how, reply) {
            (How::Pick(yes, ..), Reply::Allow) => yes.clone(),
            (How::Pick(_, Some(yes), _), Reply::AllowForChat) => yes.clone(),
            (How::Pick(.., no), Reply::Deny) => no.clone(),
            (How::Answers(_), Reply::Deny) => json!({"answers": {}}),
            (How::Answers(ids), Reply::Answers(a)) if a.len() == ids.len() => {
                let all = ids.iter().zip(a);
                let all = all.map(|(id, a)| (id.clone(), json!({"answers": [a]})));
                json!({"answers": all.collect::<serde_json::Map<_, _>>()})
            }
            _ => return false,
        };
        let id_raw = w.id.clone();
        self.waiting.remove(id);
        self.reply_raw(&id_raw, &result);
        true
    }

    fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(m) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match (m["method"].as_str(), m.get("id")) {
            (Some(method), Some(id)) => self.asks(id, method, &m["params"]),
            (Some(method), None) if READ.contains(&method) => self.heard(method, &m["params"]),
            (Some(method), None) => other(method, "", m["params"].clone()),
            (None, Some(id)) => id
                .as_u64()
                .map_or_else(Vec::new, |id| self.answered(id, &m)),
            _ => Vec::new(),
        }
    }

    fn lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.out)
    }
}

/// A short talk of its own for the skills that Codex has in one folder (it makes no session). Pure.
pub struct Skills {
    folder: String,
}

impl Skills {
    pub fn new(folder: &str) -> Self {
        let folder = folder.to_string();
        Self { folder }
    }

    pub fn hello(&self) -> String {
        let p = json!({"clientInfo": {"name": "skills", "version": env!("CARGO_PKG_VERSION")}});
        json!({"id": 1, "method": "initialize", "params": p}).to_string()
    }

    /// One line of Codex's: the lines to send, or how it ended.
    pub fn line(&self, line: &str) -> Result<Vec<String>, Result<Vec<Command>, String>> {
        let m: Value = serde_json::from_str(line).unwrap_or_default();
        if m.get("method").is_some() {
            return Ok(Vec::new());
        }
        if let Some(e) = m.get("error") {
            return Err(Err(text(&e["message"])));
        }
        match m["id"].as_u64() {
            Some(1) => {
                let p = json!({"cwds": [self.folder]});
                let ask = json!({"id": 2, "method": "skills/list", "params": p});
                let hello = json!({"method": "initialized"});
                Ok(vec![hello.to_string(), ask.to_string()])
            }
            Some(2) => Err(Ok(useful(Agent::Codex, skills(&m["result"])))),
            _ => Ok(Vec::new()),
        }
    }
}

fn skills(r: &Value) -> Vec<Command> {
    let all = r["data"].as_array().into_iter().flatten();
    let all = all.flat_map(|d| d["skills"].as_array().into_iter().flatten());
    let one = |s: &Value| {
        let short = s["interface"]["shortDescription"].as_str();
        Command {
            name: text(&s["name"]),
            about: short.map_or_else(|| text(&s["description"]), String::from),
            args: String::new(),
        }
    };
    all.filter(|s| s["enabled"] != false).map(one).collect()
}

/// Deletes every session Codex has of one folder: its own small talk, with no chat in it. Pure.
pub struct Forget {
    folder: String,
    requests: u64,
    /// The archived ones have a list of their own, asked for last.
    archived: bool,
    /// Deletes under way, how many of these went, and why one did not.
    left: usize,
    went: usize,
    error: String,
    pub deleted: usize,
}

impl Forget {
    pub fn new(folder: &str) -> Self {
        Self {
            folder: folder.to_string(),
            requests: 0,
            archived: false,
            left: 0,
            went: 0,
            error: String::new(),
            deleted: 0,
        }
    }

    fn ask(&mut self, method: &str, params: &Value) -> String {
        self.requests += 1;
        json!({"id": self.requests, "method": method, "params": params}).to_string()
    }

    fn list(&mut self) -> String {
        // Said in full: by itself it leaves out what its own agents and other providers wrote.
        let p = json!({
            "cwd": self.folder, "limit": 50, "archived": self.archived, "modelProviders": [],
            "sourceKinds": [
                "cli", "vscode", "exec", "appServer", "subAgent", "subAgentReview", "subAgentCompact",
                "subAgentThreadSpawn", "subAgentOther", "unknown",
            ],
        });
        self.ask("thread/list", &p)
    }

    pub fn hello(&mut self) -> String {
        let p = json!({"clientInfo": {"name": "cleaner", "version": env!("CARGO_PKG_VERSION")}});
        self.ask("initialize", &p)
    }

    /// One line of Codex's: the lines to send, or how it ended.
    pub fn line(&mut self, line: &str) -> Result<Vec<String>, Result<(), String>> {
        let Ok(m) = serde_json::from_str::<Value>(line) else {
            return Ok(Vec::new());
        };
        let Some(id) = m["id"].as_u64().filter(|_| m["method"].is_null()) else {
            return Ok(Vec::new());
        };
        if let Some(e) = m.get("error") {
            self.error = text(&e["message"]);
            if self.left == 0 {
                return Err(Err(std::mem::take(&mut self.error)));
            }
            // One that went with its parent is no longer there: the next list says what is left.
            return self.one_done();
        }
        if id == 1 {
            let hello = json!({"method": "initialized"}).to_string();
            return Ok(vec![hello, self.list()]);
        }
        if let Some(all) = m["result"]["data"].as_array() {
            // Only this very folder's, whatever the list holds.
            let ours = all.iter().filter(|t| t["cwd"] == *self.folder);
            let ids: Vec<Value> = ours.map(|t| json!({"threadId": t["id"]})).collect();
            if ids.is_empty() && all.is_empty() {
                if self.archived {
                    return Err(Ok(()));
                }
                self.archived = true;
                return Ok(vec![self.list()]);
            }
            if ids.is_empty() {
                return Err(Err("its list has other folders' sessions only".into()));
            }
            (self.left, self.went) = (ids.len(), 0);
            let out = ids.iter().map(|p| self.ask("thread/delete", p));
            return Ok(out.collect());
        }
        (self.deleted, self.went) = (self.deleted + 1, self.went + 1);
        self.one_done()
    }

    fn one_done(&mut self) -> Result<Vec<String>, Result<(), String>> {
        self.left -= self.left.min(1);
        // More of them, or none: the list says it.
        match self.left {
            0 if self.went == 0 => Err(Err(std::mem::take(&mut self.error))),
            0 => Ok(vec![self.list()]),
            _ => Ok(Vec::new()),
        }
    }
}

fn tokens(u: &Value) -> Option<Tokens> {
    let n = |k: &str| u[k].as_u64();
    let cache_read = n("cachedInputTokens").unwrap_or_default();
    Some(Tokens {
        // Codex counts what came from the cache in it.
        input: n("inputTokens")?.saturating_sub(cache_read),
        cache_read,
        cache_write: n("cacheWriteInputTokens").unwrap_or_default(),
        output: n("outputTokens")?,
    })
}

fn less(a: Tokens, b: Tokens) -> Tokens {
    Tokens {
        input: a.input.saturating_sub(b.input),
        cache_read: a.cache_read.saturating_sub(b.cache_read),
        cache_write: a.cache_write.saturating_sub(b.cache_write),
        output: a.output.saturating_sub(b.output),
    }
}

/// An item that is no step: one that we do not know is said as it came.
fn unread(how: &str, i: &Value) -> Vec<Event> {
    match i["type"].as_str() {
        Some(t) if !QUIET.contains(&t) => other(how, t, i.clone()),
        _ => Vec::new(),
    }
}

/// It cannot go on.
fn closed(error: String) -> Vec<Event> {
    vec![Event::Closed { error: Some(error) }]
}

/// Its own words about why it asks: never in the title.
fn why(p: &Value) -> Option<(String, String)> {
    let r = p["reason"].as_str().filter(|r| !r.trim().is_empty())?;
    Some(("Codex says".to_string(), shown(r)))
}

/// What `p` holds besides [`KNOWN`] and what stands there already (`shown`): more rights, or what a newer Codex asks for. A yes covers it, so it is shown.
fn rest(p: &Value, shown: &[&str]) -> Vec<(String, String)> {
    let all = p.as_object().into_iter().flatten();
    let more = all.filter(|(k, v)| {
        !v.is_null() && !KNOWN.contains(&k.as_str()) && !shown.contains(&k.as_str())
    });
    detail(&more.map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// Ids, and what only another answer than ours would use (an offer to change the person's own rules).
const KNOWN: [&str; 10] = [
    "threadId",
    "turnId",
    "itemId",
    "approvalId",
    "startedAtMs",
    "environmentId",
    "availableDecisions",
    "proposedExecpolicyAmendment",
    "proposedNetworkPolicyAmendments",
    // `why` shows it.
    "reason",
];

/// Codex names the decisions "the client may present for this prompt" (its schema, 0.180.0). With no list it takes each
/// one, as an older Codex does.
fn takes(p: &Value, decision: &str) -> bool {
    match &p["availableDecisions"] {
        Value::Null => true,
        all => all
            .as_array()
            .is_some_and(|a| a.iter().any(|d| d == decision)),
    }
}

fn command(p: &Value, session: bool) -> AskKind {
    let mut detail = Vec::new();
    let mut put = |k: &str, v: &Value| {
        if let Some(v) = v.as_str().filter(|v| !v.is_empty()) {
            detail.push((k.to_string(), shown(v)));
        }
    };
    let net = &p["networkApprovalContext"];
    put("host", &net["host"]);
    put("protocol", &net["protocol"]);
    put("command", &p["command"]);
    put("folder", &p["cwd"]);
    let kind = p["kind"].as_str().unwrap_or("command");
    if kind != "command" || detail.is_empty() {
        detail.push(("kind".into(), shown(kind)));
    }
    // The parts of a command are the command itself, which stands there whole.
    let own = [
        "networkApprovalContext",
        "command",
        "commandActions",
        "cwd",
        "kind",
    ];
    detail.extend(rest(p, &own));
    detail.extend(why(p));
    let host = net["host"].as_str();
    AskKind::Permission {
        tool: if host.is_some() {
            "the network"
        } else {
            "a command"
        }
        .into(),
        title: if host.is_some() {
            "Connect to a server"
        } else {
            "Run a command"
        }
        .into(),
        detail,
        for_chat: session
            .then(|| match host {
                Some(h) => format!("Connections to {}", shown(h)),
                None if p["additionalPermissions"].is_null() => "This same command, again".into(),
                None => "This same command, again, with the rights shown here".into(),
            })
            .into_iter()
            .collect(),
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// "Write notes.txt", "Change 3 files".
fn change(changes: &Value) -> String {
    match changes.as_array().map(Vec::as_slice) {
        Some([one]) => {
            let what = match one["kind"]["type"].as_str() {
                Some("add") => "Write",
                Some("delete") => "Delete",
                _ => "Edit",
            };
            let path = text(&one["path"]);
            cut(&format!("{what} {}", name_of(&path)), TITLE_MAX)
        }
        Some(all) if !all.is_empty() => format!("Change {} files", all.len()),
        _ => "Change files".into(),
    }
}

fn files(p: &Value, changes: Option<&Value>) -> AskKind {
    let none = Value::Null;
    let known = changes.is_some();
    let changes = changes.unwrap_or(&none);
    let mut detail = Vec::new();
    for c in changes.as_array().into_iter().flatten() {
        let what = c["kind"]["type"].as_str().unwrap_or("change");
        detail.push((shown(what), shown(&text(&c["path"]))));
        if let Some(to) = c["kind"]["move_path"].as_str() {
            detail.push(("to".into(), shown(to)));
        }
        detail.push(("content".into(), shown(&text(&c["diff"]))));
    }
    if detail.is_empty() {
        detail.push(("files".into(), "Codex did not say which".into()));
    }
    let mut for_chat = vec!["More changes to the same files".to_string()];
    if let Some(root) = p["grantRoot"].as_str() {
        detail.push(("all of the folder".into(), shown(root)));
        for_chat = vec![format!("Every change in {}", shown(root))];
    }
    if !known {
        for_chat.clear();
    }
    detail.extend(rest(p, &["grantRoot"]));
    detail.extend(why(p));
    AskKind::Permission {
        tool: "file changes".into(),
        title: change(changes),
        detail,
        for_chat,
    }
}

/// A server's question. A tool of its own that wants to run is a permission; one with a form to fill in is not shown.
fn elicitation(p: &Value) -> Option<(AskKind, How)> {
    let fields = p["requestedSchema"]["properties"].as_object();
    if p["mode"] != "form" || fields.is_some_and(|f| !f.is_empty()) {
        return None;
    }
    let (meta, server) = (&p["_meta"], text(&p["serverName"]));
    let yes = json!({"action": "accept", "content": {}});
    let no = json!({"action": "decline"});
    if meta["codex_approval_kind"] != "mcp_tool_call" {
        let kind = AskKind::Permission {
            tool: shown(&server),
            title: "Answer a server".into(),
            detail: vec![("it asks".into(), shown(&text(&p["message"])))],
            for_chat: Vec::new(),
        };
        return Some((kind, How::Pick(yes, None, no)));
    }
    let tool = format!("mcp__{server}__{}", text(&meta["tool_name"]));
    let persist = &meta["persist"];
    let session = persist == "session"
        || persist
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == "session"));
    let mut always = yes.clone();
    always["_meta"] = json!({"persist": "session"});
    let args = &meta["tool_params"];
    let kind = AskKind::Permission {
        title: title(&tool, args),
        detail: detail(args),
        for_chat: session
            .then(|| format!("Every use of {}", shown(&tool)))
            .into_iter()
            .collect(),
        tool: shown(&tool),
    };
    Some((kind, How::Pick(yes, session.then_some(always), no)))
}

fn question(q: &Value) -> Question {
    let options = q["options"].as_array().into_iter().flatten();
    let none = q["options"].as_array().is_none_or(Vec::is_empty);
    Question {
        header: text(&q["header"]),
        text: text(&q["question"]),
        options: options
            .map(|o| (text(&o["label"]), text(&o["description"])))
            .collect(),
        many: false,
        free: none || q["isOther"] == true,
        secret: q["isSecret"] == true,
    }
}

/// The command of an item, without the shell round it when Codex could read it.
fn own_command(i: &Value) -> String {
    let own = match i["commandActions"].as_array().map(Vec::as_slice) {
        Some([one]) => one["command"].as_str(),
        _ => None,
    };
    own.map_or_else(|| text(&i["command"]), String::from)
}

/// What a step was given.
fn given(i: &Value) -> Value {
    match i["type"].as_str().unwrap_or_default() {
        "commandExecution" => json!({"command": own_command(i), "cwd": i["cwd"]}),
        "fileChange" => json!({"changes": i["changes"]}),
        "mcpToolCall" | "dynamicToolCall" => i["arguments"].clone(),
        "webSearch" => json!({"query": i["query"]}),
        "imageView" => json!({"path": i["path"]}),
        _ => Value::Null,
    }
}

/// What that step is.
fn kind(i: &Value) -> Kind {
    // Codex reads and looks for things with commands, and says so when it could read them.
    let does = |what: &[&str]| {
        let all = i["commandActions"].as_array();
        all.is_some_and(|a| {
            let is = |a: &Value| a["type"].as_str().is_some_and(|t| what.contains(&t));
            !a.is_empty() && a.iter().all(is)
        })
    };
    match i["type"].as_str().unwrap_or_default() {
        "commandExecution" if does(&["read"]) => Kind::Read,
        "commandExecution" if does(&["search", "listFiles"]) => Kind::Search,
        "commandExecution" => Kind::Run,
        "fileChange" => Kind::Edit,
        "webSearch" => Kind::Web,
        "imageView" => Kind::Read,
        "collabAgentToolCall" => Kind::Agent,
        _ => Kind::Other,
    }
}

/// The name of the tool that an item calls, empty for any other item.
fn tool(i: &Value) -> String {
    match i["type"].as_str() {
        Some("mcpToolCall") => format!("mcp__{}__{}", text(&i["server"]), text(&i["tool"])),
        Some("dynamicToolCall") => text(&i["tool"]),
        _ => String::new(),
    }
}

/// An item that is a step, in a few words.
fn step(i: &Value) -> Option<String> {
    Some(match i["type"].as_str()? {
        "commandExecution" => title("Bash", &json!({"command": own_command(i)})),
        "fileChange" => change(&i["changes"]),
        "mcpToolCall" | "dynamicToolCall" => title(&tool(i), &i["arguments"]),
        "webSearch" => title("WebSearch", i),
        "imageView" => title("Read", &json!({"file_path": i["path"]})),
        "imageGeneration" => "Make a picture".into(),
        "collabAgentToolCall" => "Work with an agent of its own".into(),
        "contextCompaction" => "Shorten what it remembers".into(),
        _ => return None,
    })
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
