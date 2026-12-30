//! Claude Code without its terminal: `claude -p` with JSON lines in and out.
//!
//! Recorded from claude 2.1.358 on 2026-12-27. `--permission-prompt-tool stdio` is not in its documentation; without it a
//! permission question is refused with no word to us. A newer Claude
//! Code may say more, so it comes out as [`Event::Other`]. What this file knows beyond that recording (the plan question,
//! the modes, the tokens, a refusal of ours) is from the Agent SDK's published types, 0.3.326: docs/surfaces/chat.md says
//! which.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::attach::Attachments;
use crate::event::{
    Ask, AskKind, Command, End, Event, Mode, ModelOffer, Question, Refusal, Reply, Tokens, Usage,
};
use crate::input::Input;
use crate::offers::useful;
use crate::page::Agent;
use crate::run::Talk;
use crate::step::{self, Kind};

/// The program's arguments for a short talk with no message in it ([`crate::run::claude_commands`]).
pub const ASK_ARGS: [&str; 6] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];

/// How to start it.
#[derive(Debug, Clone, Default)]
pub struct Start {
    /// `sonnet`, `opus` or a whole model id; `None` for the person's own default.
    pub model: Option<String>,
    /// A new session with this id (a lower-case UUID), or with `resume` the one that has it.
    pub session: String,
    pub resume: bool,
    /// A file with MCP servers for this run only.
    pub mcp_config: Option<PathBuf>,
    /// Leave the person's own MCP servers out. Off by Max's choice: a chat has what the tool has in a terminal.
    pub only_these_servers: bool,
    /// A file with text for the system prompt.
    pub prompt_file: Option<PathBuf>,
    /// A settings file on top of the person's own.
    pub settings: Option<PathBuf>,
    /// `None` for the person's own default. Not used with `resume`: it would end the plan mode that the session comes
    /// back in (measured with 2.1.358). [`Claude::mode`] changes it later.
    pub mode: Option<Mode>,
    /// More arguments, after all of these. Never a secret: other programs can read an argument.
    pub extra: Vec<String>,
}

impl Start {
    /// The program's arguments. The person's text is never one of them.
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--include-hook-events",
            "--replay-user-messages",
            "--permission-prompt-tool",
            "stdio",
            if self.resume {
                "--resume"
            } else {
                "--session-id"
            },
        ]
        .map(String::from)
        .to_vec();
        a.push(self.session.clone());
        let mut two = |k: &str, v: String| a.extend([k.to_string(), v]);
        if let Some(m) = &self.model {
            two("--model", m.clone());
        }
        if let Some(f) = &self.mcp_config {
            two("--mcp-config", f.to_string_lossy().into_owned());
        }
        if let Some(f) = &self.settings {
            two("--settings", f.to_string_lossy().into_owned());
        }
        if let Some(f) = &self.prompt_file {
            two(
                "--append-system-prompt-file",
                f.to_string_lossy().into_owned(),
            );
        }
        if self.only_these_servers {
            a.push("--strict-mcp-config".to_string());
        }
        if let Some(m) = self.mode.as_ref().filter(|_| !self.resume) {
            a.extend(["--permission-mode".to_string(), m.name().to_string()]);
        }
        a.extend(self.extra.iter().cloned());
        a
    }
}

/// [`Claude`] as every tool is spoken to.
#[derive(Default)]
pub struct ClaudeTalk {
    talk: Claude,
    out: Vec<String>,
}

impl Talk for ClaudeTalk {
    fn hello(&mut self) {
        self.out.push(self.talk.hello());
    }

    fn say_with(&mut self, id: &str, text: &str, with: &Attachments) {
        self.out.push(self.talk.say_with(id, text, with));
    }

    fn model(&mut self, model: &str) {
        self.out.push(self.talk.model(model));
    }

    fn stop(&mut self) -> bool {
        self.out.extend(self.talk.stop());
        self.talk.stopping
    }

    fn mode(&mut self, mode: &Mode) -> bool {
        self.out.push(self.talk.mode(mode));
        true
    }

    fn reply(&mut self, id: &str, reply: &Reply) -> bool {
        let line = self.talk.reply(id, reply);
        let ok = line.is_some();
        self.out.extend(line);
        ok
    }

    fn line(&mut self, line: &str) -> Vec<Event> {
        let events = self.talk.line(line);
        self.out.append(&mut self.talk.refused);
        events
    }

    fn lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.out)
    }
}

/// The talk with one Claude Code process: its lines to [`Event`]s, and ours to lines. No process in here.
#[derive(Default)]
pub struct Claude {
    /// Our control requests so far (their ids).
    asked: u64,
    waiting: HashMap<String, Waiting>,
    /// The messages whose text came in pieces: the whole one that follows says nothing new.
    streamed: HashSet<String>,
    /// The streamed message now.
    message: String,
    /// The answer has text in this turn; and a new text block needs a gap before it.
    said: bool,
    gap: bool,
    /// The messages it was given and did not take yet, and whether a turn runs.
    given: Vec<String>,
    turn: bool,
    /// It was told to stop, with these messages not taken: it drops them.
    stopping: bool,
    drops: Vec<String>,
    ready: bool,
    /// The message it began with and did not send back yet: a slash command's answer comes before that.
    began: Option<String>,
    /// The last one that was said to be taken before it came back.
    early: String,
    /// What some of our requests asked for, by their ids.
    tried: HashMap<String, Tried>,
    /// The session and the mode as they were last said.
    session: String,
    mode: String,
    /// Our answers to requests that nobody here can answer, or nobody can any more.
    refused: Vec<String>,
    /// The model and the tokens of the newest answer, and the window of each model that it told of.
    model: String,
    used: Tokens,
    context: Option<u64>,
    windows: HashMap<String, u64>,
    /// Why the service refused this turn ([`Event::Why`]), empty when it did not.
    why: String,
    /// What goes on behind the turns.
    behind: Behind,
}

/// Work of Claude's that outlives a turn (2.1.358).
#[derive(Default)]
struct Behind {
    /// Tasks that began and did not end. `background_tasks_changed` has them all and wins over the single words.
    tasks: HashSet<String>,
    listed: bool,
    /// It planned to wake up, or watches something. Its end is not said for certain, so it counts for as long as the process
    /// lives.
    waits: bool,
    said: bool,
}

impl Behind {
    fn hear(&mut self, m: &Value, sub: &str) {
        let task = || text(&m["task_id"]);
        match sub {
            "task_started" => drop(self.tasks.insert(task())),
            "task_notification" => drop(self.tasks.remove(&task())),
            "background_tasks_changed" => {
                self.tasks.clear();
                // Also the agents that sleep until a task of their own ends stand in a list of this message.
                let mut lists = m.as_object().into_iter().flat_map(|o| o.values());
                self.listed = lists.any(|v| v.as_array().is_some_and(|a| !a.is_empty()));
            }
            _ => {}
        }
    }

    fn step(&mut self, tool: &str) {
        self.waits |= matches!(tool, "ScheduleWakeup" | "CronCreate" | "Monitor");
    }

    /// Said when it is another word than the last one.
    fn news(&mut self) -> Option<Event> {
        let now = self.listed || self.waits || !self.tasks.is_empty();
        (std::mem::replace(&mut self.said, now) != now).then_some(Event::Behind(now))
    }
}

/// A question that waits for the person.
struct Waiting {
    input: Value,
    wants: Wants,
    /// What it offers for a yes that lasts.
    offers: Vec<Value>,
    /// An agent of its own asks: that one may go on after the turn.
    agent: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Wants {
    /// A yes or a no.
    Yes,
    /// `AskUserQuestion`: answers.
    Answers,
    /// `ExitPlanMode`: a yes, maybe with the mode to go on in, or a no.
    Plan,
}

/// A request of ours that it may refuse.
enum Tried {
    Model(String),
    Mode(Mode),
}

/// Most text of a step's title.
const TITLE_MAX: usize = 90;

impl Claude {
    /// The line that must go first. Its answer brings the slash commands.
    pub fn hello(&mut self) -> String {
        self.control(json!({"subtype": "initialize"}))
    }

    /// The person's message; `id` (a UUID) comes back in [`Event::Took`].
    pub fn say(&mut self, id: &str, text: &str) -> String {
        self.say_with(id, text, &Attachments::default())
    }

    /// The same, with pictures and files.
    pub fn say_with(&mut self, id: &str, text: &str, with: &Attachments) -> String {
        let content = with.for_claude(text);
        self.given.push(id.to_string());
        json!({"type": "user", "uuid": id, "message": {"role": "user", "content": content}})
            .to_string()
    }

    /// How it asks for permission from now on, in this session only. [`Event::Mode`] says when it is so, or
    /// [`Event::Refused`] that it is not.
    pub fn mode(&mut self, mode: &Mode) -> String {
        let line = self.control(json!({"subtype": "set_permission_mode", "mode": mode.name()}));
        self.tried.insert(self.last_id(), Tried::Mode(mode.clone()));
        line
    }

    /// Another model from the next message on, once [`Event::Model`] says so. Unlike a typed `/model`, the person's saved
    /// default stays.
    pub fn model(&mut self, model: &str) -> String {
        let line = self.control(json!({"subtype": "set_model", "model": model}));
        let tried = Tried::Model(model.to_string());
        self.tried.insert(self.last_id(), tried);
        line
    }

    /// Stops the turn that runs, and the messages that wait; the process stays. `None` when it does nothing: said all the
    /// same, a failure of the next turn would read as a stop.
    pub fn stop(&mut self) -> Option<String> {
        if !self.turn && self.given.is_empty() {
            // An agent that works on after the turn may still ask.
            return (!self.waiting.is_empty())
                .then(|| self.control(json!({"subtype": "interrupt"})));
        }
        self.stopping = true;
        self.drops = self.given.clone();
        Some(self.control(json!({"subtype": "interrupt"})))
    }

    /// The answer to the question `id`. `None` when it waits no more, or when the answer is not one to that question.
    pub fn reply(&mut self, id: &str, reply: &Reply) -> Option<String> {
        let Waiting {
            input,
            wants,
            offers,
            ..
        } = self.waiting.get(id)?;
        let q = input["questions"].as_array().map_or(&[][..], Vec::as_slice);
        let answer = match (reply, wants) {
            (Reply::DenyWith(why), _) if !why.trim().is_empty() => {
                json!({"behavior": "deny", "message": format!("The person said no, and wrote: {why}")})
            }
            (Reply::Deny | Reply::DenyWith(_), _) => {
                json!({"behavior": "deny", "message": "The person said no."})
            }
            (Reply::Answers(a), Wants::Answers) if a.len() == q.len() => {
                let mut input = input.clone();
                input["answers"] = q
                    .iter()
                    .zip(a)
                    .map(|(q, a)| (text(&q["question"]), Value::from(a.as_str())))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                json!({"behavior": "allow", "updatedInput": input})
            }
            (Reply::Allow, Wants::Yes | Wants::Plan) => {
                json!({"behavior": "allow", "updatedInput": input})
            }
            // Never wider than that: a yes to a plan is not a yes to everything.
            (
                Reply::AllowAs(m @ (Mode::Ask | Mode::AcceptEdits | Mode::Auto | Mode::DontAsk)),
                Wants::Plan,
            ) => {
                let mode = json!([{"type": "setMode", "mode": m.name(), "destination": "session"}]);
                json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": mode})
            }
            (Reply::AllowForChat, Wants::Yes) if !offers.is_empty() => {
                json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": offers})
            }
            _ => return None,
        };
        self.waiting.remove(id);
        if let Reply::AllowAs(m) = reply {
            // On from here: whatever it says next about the mode is news again.
            self.mode = m.name().to_string();
        }
        let r = json!({"subtype": "success", "request_id": id, "response": answer});
        Some(json!({"type": "control_response", "response": r}).to_string())
    }

    fn control(&mut self, request: Value) -> String {
        self.asked += 1;
        let id = self.last_id();
        json!({"type": "control_request", "request_id": id, "request": request}).to_string()
    }

    /// The id of our newest request.
    fn last_id(&self) -> String {
        format!("app-{}", self.asked)
    }

    /// One line from the tool.
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(m) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let (kind, sub) = (text(&m["type"]), text(&m["subtype"]));
        if kind == "system" {
            self.behind.hear(&m, &sub);
        }
        // Also what an agent of its own planned wakes the session.
        let steps = m["message"]["content"].as_array().into_iter().flatten();
        if kind == "assistant" {
            steps
                .filter(|b| b["type"] == "tool_use")
                .for_each(|b| self.behind.step(b["name"].as_str().unwrap_or_default()));
        }
        let behind = self.behind.news();
        // What an agent of its own says is that step's business, not the answer. Its questions come as control requests.
        let agent = m["parent_tool_use_id"].is_string();
        if agent && matches!(kind.as_str(), "assistant" | "user" | "stream_event") {
            return behind.into_iter().collect();
        }
        let had = self.session.clone();
        let mut out = self.names(&m, &kind, &sub);
        // Another session, or one made smaller: how full it is now comes with its next answer.
        let moved = !had.is_empty() && had != self.session;
        if (moved || sub == "compact_boundary" && kind == "system") && self.context.take().is_some()
        {
            self.used = Tokens::default();
            out.push(Event::Usage(Usage {
                turn: None,
                context: None,
                window: self.windows.get(bare(&self.model)).copied(),
            }));
        }
        out.extend(behind);
        self.turn |= matches!(kind.as_str(), "assistant" | "stream_event");
        out.extend(match kind.as_str() {
            "system" if sub == "init" => self.init(&m),
            "system" if sub == "commands_changed" => commands(&m["commands"]),
            "stream_event" => self.stream(&m["event"]),
            // It says of each message when it begins and ends.
            "command_lifecycle" => {
                if m["state"] == "started" {
                    self.began = Some(text(&m["command_uuid"]));
                }
                Vec::new()
            }
            "assistant" => {
                // The answer of a slash command of its own: no model wrote it.
                let own = m["message"]["model"] == "<synthetic>";
                let took = own.then(|| self.took_early()).flatten();
                // An error of the service comes as a message of its own, with a word for what it is.
                self.why = text(&m["error"]);
                let whole = self.whole(&m["message"]);
                took.into_iter().chain(whole).collect()
            }
            "user" => self.user(&m),
            "control_request" if m["request"]["subtype"] == "can_use_tool" => self.asks(&m),
            "control_request" => {
                // Nobody here can answer it, and with no answer it would wait for ever.
                let e = json!({"subtype": "error", "request_id": m["request_id"], "error": "not supported here"});
                let e = json!({"type": "control_response", "response": e});
                self.refused.push(e.to_string());
                let r = &m["request"];
                if r["subtype"] == "elicitation" {
                    let of = shown(&text(&r["mcp_server_name"]));
                    vec![Event::Refused(Refusal::Form(of))]
                } else {
                    other(&kind, &text(&r["subtype"]), m)
                }
            }
            "control_cancel_request" => {
                let id = text(&m["request_id"]);
                self.waiting.remove(&id);
                vec![Event::AskGone(id)]
            }
            "control_response" => self.response(m),
            "result" => self.result(&m),
            "" => Vec::new(),
            _ => other(&kind, &sub, m),
        });
        out
    }

    /// Its answer to a request of ours.
    fn response(&mut self, m: Value) -> Vec<Event> {
        let r = &m["response"];
        let tried = self
            .tried
            .remove(r["request_id"].as_str().unwrap_or_default());
        if r["subtype"] == "error" {
            let why = shown(&text(&r["error"]));
            return match tried {
                Some(Tried::Model(id)) => vec![Event::Refused(Refusal::Model { id, why })],
                Some(Tried::Mode(mode)) => vec![Event::Refused(Refusal::Mode { mode, why })],
                None => other("control_response", "error", m),
            };
        }
        match tried {
            Some(Tried::Model(id)) => {
                // One id may stand for a short and a long window.
                self.windows.clear();
                vec![Event::Model(id)]
            }
            // Said also when the mode was on already: who asked waits for the yes.
            Some(Tried::Mode(mode)) => {
                self.mode = mode.name().to_string();
                vec![Event::Mode(mode)]
            }
            None => {
                let r = &r["response"];
                let mut out = models(&r["models"]);
                out.extend(commands(&r["commands"]));
                out
            }
        }
    }

    /// The session and the mode, when this message is the first to name them or names others.
    fn names(&mut self, m: &Value, kind: &str, sub: &str) -> Vec<Event> {
        let mut out = Vec::new();
        let init = kind == "system" && sub == "init";
        // A session's start hooks name it well before `init`, which comes with the first message only. Later on only
        // `init` counts: a word that was on its way would lead back to the old one after a `/clear`.
        if let Some(id) = m["session_id"].as_str()
            && !id.is_empty()
            && id != self.session
            && (init || self.session.is_empty())
        {
            self.session = id.to_string();
            // The first `init` says it itself.
            if self.ready || !init {
                out.push(Event::Session(id.to_string()));
            }
        }
        if let Some(mode) = m["permissionMode"].as_str().filter(|_| kind == "system")
            && mode != self.mode
        {
            self.mode = mode.to_string();
            out.push(Event::Mode(Mode::from_name(mode)));
        }
        out
    }

    /// It comes again at each turn; the first one says that the tool is up.
    fn init(&mut self, m: &Value) -> Vec<Event> {
        if std::mem::replace(&mut self.ready, true) {
            return Vec::new();
        }
        vec![Event::Ready {
            session: text(&m["session_id"]),
            model: text(&m["model"]),
        }]
    }

    fn stream(&mut self, e: &Value) -> Vec<Event> {
        match e["type"].as_str().unwrap_or_default() {
            "message_start" => {
                self.message = text(&e["message"]["id"]);
                self.model = text(&e["message"]["model"]);
                self.used = tokens(&e["message"]["usage"]);
            }
            // The answer's end: what was read came with its start.
            "message_delta" => {
                if let Some(out) = e["usage"]["output_tokens"].as_u64() {
                    self.used.output = out;
                }
                return self.usage(None).into_iter().collect();
            }
            "content_block_start" if e["content_block"]["type"] == "text" => self.gap = self.said,
            "content_block_delta" if e["delta"]["type"] == "text_delta" => {
                self.streamed.insert(self.message.clone());
                return self.text(text(&e["delta"]["text"]));
            }
            _ => {}
        }
        Vec::new()
    }

    fn text(&mut self, t: String) -> Vec<Event> {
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

    /// What was used, once there is a number to say.
    fn usage(&mut self, turn: Option<Tokens>) -> Option<Event> {
        let u = self.used;
        let all = u.input + u.cache_read + u.cache_write + u.output;
        if all > 0 {
            self.context = Some(all);
        }
        if turn.is_none() && self.context.is_none() {
            return None;
        }
        Some(Event::Usage(Usage {
            turn,
            context: self.context,
            window: self.windows.get(bare(&self.model)).copied(),
        }))
    }

    /// A whole message: its steps, and its text when that did not come in pieces (an error of the service).
    pub(crate) fn whole(&mut self, m: &Value) -> Vec<Event> {
        let streamed = self.streamed.contains(m["id"].as_str().unwrap_or_default());
        let mut out = Vec::new();
        for b in m["content"].as_array().into_iter().flatten() {
            match b["type"].as_str().unwrap_or_default() {
                "tool_use" if quiet(b["name"].as_str().unwrap_or_default()) => {}
                "tool_use" => out.push(Event::Step {
                    id: text(&b["id"]),
                    title: title(b["name"].as_str().unwrap_or_default(), &b["input"]),
                    kind: Kind::of(b["name"].as_str().unwrap_or_default()),
                    input: Input::of(&b["input"]),
                    diffs: step::of_claude(b["name"].as_str().unwrap_or_default(), &b["input"]),
                }),
                "text" if !streamed => {
                    self.gap = self.said;
                    out.extend(self.text(text(&b["text"])));
                }
                _ => {}
            }
        }
        out
    }

    /// A step's result, or our own message back: the tool took it.
    fn user(&mut self, m: &Value) -> Vec<Event> {
        let results = m["message"]["content"].as_array().into_iter().flatten();
        let mut out: Vec<Event> = results
            .filter(|b| b["type"] == "tool_result")
            .map(|b| Event::StepDone {
                id: text(&b["tool_use_id"]),
                ok: b["is_error"] != true,
            })
            .collect();
        if m["isReplay"] != true {
            return out;
        }
        if m["local_command_run"].is_null() {
            let id = text(&m["uuid"]);
            self.began.take_if(|b| *b == id);
            if id != self.early {
                out.push(self.took(id));
            }
        } else if !self.said {
            // Some commands (`/compact`) answer nowhere else.
            let words = command_words(m["message"]["content"].as_str().unwrap_or_default());
            if !words.is_empty() {
                out.extend(self.took_early());
                out.extend(self.text(words));
            }
        }
        out
    }

    fn took(&mut self, id: String) -> Event {
        self.given.retain(|g| *g != id);
        self.turn = true;
        Event::Took(id)
    }

    /// A command's answer comes now: it took that message, whatever else waits.
    fn took_early(&mut self) -> Option<Event> {
        self.early = self.began.take()?;
        Some(self.took(self.early.clone()))
    }

    fn asks(&mut self, m: &Value) -> Vec<Event> {
        let (id, r) = (text(&m["request_id"]), &m["request"]);
        let input = r["input"].clone();
        let list = input["questions"]
            .as_array()
            .filter(|_| r["tool_name"] == "AskUserQuestion");
        let mut offers = Vec::new();
        let (kind, wants) = match list {
            Some(q) => {
                let all = q.iter().map(question).collect();
                (AskKind::Questions(all), Wants::Answers)
            }
            None if r["tool_name"] == "ExitPlanMode" => {
                let mut rest = input.clone();
                let words = input["plan"].is_string();
                let plan = rest
                    .as_object_mut()
                    .filter(|_| words)
                    .and_then(|r| r.shift_remove("plan"));
                let kind = AskKind::Plan {
                    plan: shown(plan.as_ref().and_then(Value::as_str).unwrap_or_default()),
                    detail: detail(&rest),
                };
                (kind, Wants::Plan)
            }
            None => {
                let tool = text(&r["tool_name"]);
                let mut says = Vec::new();
                // Some questions are to be answered one by one, whatever else it sends.
                if r["suppress_always_allow_rule"] != true {
                    (offers, says) = for_this_chat(&tool, &r["permission_suggestions"]);
                }
                let mut detail = detail(&input);
                for (name, k) in [
                    ("blocked path", "blocked_path"),
                    ("Claude says", "decision_reason"),
                ] {
                    if let Some(v) = r[k].as_str().filter(|v| !v.trim().is_empty()) {
                        detail.push((name.to_string(), shown(v)));
                    }
                }
                let kind = AskKind::Permission {
                    title: match tool.as_str() {
                        // Its description is the tool's own words: the command is what counts.
                        "Bash" | "PowerShell" => "Run a command".to_string(),
                        _ => title(&tool, &input),
                    },
                    detail,
                    for_chat: says,
                    tool,
                };
                (kind, Wants::Yes)
            }
        };
        let waiting = Waiting {
            input,
            wants,
            offers,
            agent: r["agent_id"].is_string(),
        };
        self.waiting.insert(id.clone(), waiting);
        vec![Event::Ask(Ask { id, kind })]
    }

    fn result(&mut self, m: &Value) -> Vec<Event> {
        let said = std::mem::take(&mut self.said);
        let stopped = std::mem::take(&mut self.stopping);
        self.gap = false;
        self.streamed.clear();
        let mut out = Vec::new();
        for (id, w) in std::mem::take(&mut self.waiting) {
            // The card goes with the turn. An agent that works on would wait for its answer for ever.
            if w.agent {
                let no = json!({"behavior": "deny", "message": "Nobody answered before the turn ended."});
                let r = json!({"subtype": "success", "request_id": id, "response": no});
                let r = json!({"type": "control_response", "response": r});
                self.refused.push(r.to_string());
            }
            out.push(Event::AskGone(id));
        }
        let mut why = std::mem::take(&mut self.why);
        if why.is_empty() && m["api_error_status"] == 429 {
            why = "rate_limit".to_string();
        }
        let last = text(&m["result"]);
        let end = if stopped && m["subtype"] != "success" {
            End::Stopped
        } else if m["is_error"] == true || m["subtype"] != "success" {
            let errors = m["errors"].as_array().into_iter().flatten();
            let why: Vec<&str> = errors.filter_map(Value::as_str).collect();
            End::Failed(if why.is_empty() { last } else { why.join("\n") })
        } else {
            // A slash command may answer here only.
            if !said && !last.is_empty() {
                out.extend(self.took_early());
                out.push(Event::Text(last));
            }
            End::Done
        };
        for (model, u) in m["modelUsage"].as_object().into_iter().flatten() {
            if let Some(w) = u["contextWindow"].as_u64().filter(|w| *w > 0) {
                self.windows.insert(bare(model).to_string(), w);
            }
        }
        if m["usage"].is_object() {
            out.extend(self.usage(Some(tokens(&m["usage"]))));
        }
        // A command that it works on comes back only when it is done: stopped before that, it was taken all the same.
        if stopped && self.began.as_ref().is_some_and(|b| self.given.contains(b)) {
            out.extend(self.took_early());
        }
        self.turn = false;
        let mut drops = std::mem::take(&mut self.drops);
        drops.retain(|d| self.given.contains(d));
        self.given.retain(|g| !drops.contains(g));
        // The turn was over before the stop came: the messages that waited were stopped.
        let late = end != End::Stopped && !drops.is_empty();
        out.extend(drops.into_iter().map(Event::NotTaken));
        if matches!(end, End::Failed(_)) && !why.is_empty() {
            out.push(Event::Why(why));
        }
        out.push(Event::TurnEnd(end));
        out.extend(late.then_some(Event::TurnEnd(End::Stopped)));
        out
    }
}

pub(crate) fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Something that nothing here reads.
pub(crate) fn other(kind: &str, sub: &str, raw: Value) -> Vec<Event> {
    let gap = if sub.is_empty() { "" } else { "/" };
    let kind = format!("{kind}{gap}{sub}");
    vec![Event::Other { kind, raw }]
}

/// A model's id without the mark for its long context: the messages and the counts do not agree on it.
fn bare(model: &str) -> &str {
    model.strip_suffix("[1m]").unwrap_or(model)
}

fn tokens(u: &Value) -> Tokens {
    let n = |k: &str| u[k].as_u64().unwrap_or_default();
    Tokens {
        input: n("input_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        output: n("output_tokens"),
    }
}

/// What a command of the tool's own printed, without a terminal's colours.
pub(crate) fn command_words(content: &str) -> String {
    let inside = content.split_once("<local-command-stdout>");
    let inside = inside.and_then(|(_, r)| r.rsplit_once("</local-command-stdout>"));
    let mut parts = inside.map_or("", |(w, _)| w).split('\u{1b}');
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        // "[2m": it ends with its first letter.
        let end = p.find(|c: char| c.is_ascii_alphabetic());
        out.push_str(end.map_or("", |n| &p[n + 1..]));
    }
    out.trim().to_string()
}

/// Steps that tell the person nothing: a look at the page, a wait, a question that stands in the chat itself. They get no
/// line, the chat says that it works.
pub(crate) fn quiet(tool: &str) -> bool {
    const PAGE: [&str; 7] = [
        "current_page",
        "list_tabs",
        "screenshot",
        "snapshot",
        "scroll",
        "wait",
        "show_card",
    ];
    matches!(tool, "AskUserQuestion" | "ToolSearch")
        || tool
            .strip_prefix("mcp__flare-browser__")
            .is_some_and(|t| PAGE.contains(&t))
}

fn commands(list: &Value) -> Vec<Event> {
    let Some(list) = list.as_array() else {
        return Vec::new();
    };
    let one = |c: &Value| {
        let about = text(&c["description"]);
        // Where it comes from ("(user)"): no word about what it does.
        let end = c["descriptionEnding"].as_str().unwrap_or_default();
        Command {
            name: text(&c["name"]),
            about: about.strip_suffix(end).unwrap_or(&about).to_string(),
            args: text(&c["argumentHint"]),
        }
    };
    let all = list.iter().map(one).collect();
    vec![Event::Commands(useful(Agent::Claude, all))]
}

/// The models of its answer to `initialize`. None when it says none: an older one, or a gateway.
fn models(list: &Value) -> Vec<Event> {
    let line = |v: &Value, most: usize| {
        let one: Vec<&str> = v.as_str().unwrap_or_default().split_whitespace().collect();
        cut(&shown(&one.join(" ")), most)
    };
    let all = list.as_array().into_iter().flatten().filter_map(|m| {
        let id = m["value"].as_str()?;
        // It goes back to the tool as it is, so nothing of it may be cut.
        let fine = !id.is_empty() && id.len() <= 200 && !id.chars().any(char::is_control);
        fine.then(|| ModelOffer {
            id: id.to_string(),
            resolves: text(&m["resolvedModel"]),
            name: line(&m["displayName"], 80),
            about: line(&m["description"], 160),
        })
    });
    let all: Vec<ModelOffer> = all.take(50).collect();
    if all.is_empty() {
        return Vec::new();
    }
    vec![Event::Models(all)]
}

pub(crate) fn question(q: &Value) -> Question {
    let options = q["options"].as_array().into_iter().flatten();
    Question {
        header: text(&q["header"]),
        text: text(&q["question"]),
        options: options
            .map(|o| (text(&o["label"]), text(&o["description"])))
            .collect(),
        many: q["multiSelect"] == true,
        free: true,
        secret: false,
    }
}

/// What it offers for a yes that lasts, kept to this session (a click in a chat never changes the person's settings
/// files), and each in words. Only rules about the tool that asks, and the mode for file changes when a file tool asks;
/// a rule for every command is never offered.
fn for_this_chat(tool: &str, offers: &Value) -> (Vec<Value>, Vec<String>) {
    let (mut kept, mut says) = (Vec::new(), Vec::new());
    for o in offers.as_array().into_iter().flatten() {
        let words = match o["type"].as_str() {
            Some("addRules") if o["behavior"] == "allow" => rules(tool, &o["rules"]),
            Some("setMode")
                if o["mode"] == "acceptEdits"
                    && matches!(tool, "Write" | "Edit" | "NotebookEdit") =>
            {
                Some(vec![
                    "All file changes in the chat's folder, and simple file commands".to_string(),
                ])
            }
            _ => None,
        };
        if let Some(words) = words {
            let mut o = o.clone();
            o["destination"] = "session".into();
            kept.push(o);
            says.extend(words);
        }
    }
    (kept, says)
}

/// The rules in words; `None` when one of them is wider than what was asked.
fn rules(tool: &str, rules: &Value) -> Option<Vec<String>> {
    let rules = rules.as_array().filter(|r| !r.is_empty())?;
    let one = |r: &Value| {
        if r["toolName"] != tool {
            return None;
        }
        match r["ruleContent"].as_str().map(str::trim) {
            Some(c) if !matches!(c, "" | "*" | ":*") => Some(format!("{tool}: {}", shown(c))),
            _ if matches!(tool, "Bash" | "PowerShell") => None,
            _ => Some(format!("Every use of {tool}")),
        }
    };
    rules.iter().map(one).collect()
}

/// A step in a few words: "Write notes.txt", "Search the web: usb-c cable".
pub(crate) fn title(tool: &str, input: &Value) -> String {
    let get = |k: &str| input[k].as_str().unwrap_or_default();
    let file = |k: &str| {
        let p = get(k);
        p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
    };
    let (what, on) = match tool {
        "Read" | "Write" | "Edit" => (tool.to_string(), file("file_path")),
        "NotebookEdit" => ("Edit".to_string(), file("notebook_path")),
        "Bash" | "PowerShell" if !get("description").is_empty() => {
            (String::new(), get("description").to_string())
        }
        "Bash" | "PowerShell" => ("Run".to_string(), get("command").to_string()),
        "WebSearch" => ("Search the web:".to_string(), get("query").to_string()),
        "WebFetch" => ("Read".to_string(), get("url").to_string()),
        "Glob" | "Grep" => ("Look for".to_string(), get("pattern").to_string()),
        "Task" | "Agent" => ("Agent:".to_string(), get("description").to_string()),
        "Skill" => ("Skill:".to_string(), get("skill").to_string()),
        "AskUserQuestion" => ("Ask you something".to_string(), String::new()),
        "ExitPlanMode" => ("Show you the plan".to_string(), String::new()),
        "ToolSearch" => ("Look for a tool".to_string(), String::new()),
        // The browser's own server, whose tools the person sees at work beside the chat.
        "mcp__flare-browser__current_page" => ("Read the page".to_string(), String::new()),
        "mcp__flare-browser__snapshot" => ("Look at the page".to_string(), String::new()),
        "mcp__flare-browser__screenshot" => {
            ("Take a picture of the page".to_string(), String::new())
        }
        "mcp__flare-browser__navigate" => ("Go to".to_string(), get("url").to_string()),
        "mcp__flare-browser__open_tab" => ("Open a tab".to_string(), get("url").to_string()),
        "mcp__flare-browser__list_tabs" => ("Look at the tabs".to_string(), String::new()),
        // mcp__server__open_tab
        _ => {
            let name = tool.rsplit("__").next().unwrap_or(tool).replace('_', " ");
            let mut c = name.chars();
            let first = c.next().map(|f| f.to_uppercase().to_string());
            (first.unwrap_or_default() + c.as_str(), String::new())
        }
    };
    let all = format!("{what} {on}");
    let one: Vec<&str> = all.split_whitespace().collect();
    cut(&one.join(" "), TITLE_MAX)
}

pub(crate) fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut t: String = s.chars().take(most - 1).collect();
    t.push('\u{2026}');
    t
}

/// The fields that say what is touched: they come first.
const FIRST: [&str; 5] = ["command", "file_path", "notebook_path", "url", "path"];

/// Everything it would do, for the person who says yes: a name and a value each, nothing left out.
pub(crate) fn detail(input: &Value) -> Vec<(String, String)> {
    let Some(fields) = input.as_object() else {
        return vec![("input".to_string(), shown(&input.to_string()))];
    };
    let mut all: Vec<(String, String)> = fields
        .iter()
        .map(|(k, v)| {
            let v = v.as_str().map_or_else(|| v.to_string(), String::from);
            (shown(k), shown(&v))
        })
        .collect();
    all.sort_by_key(|(k, _)| FIRST.iter().position(|f| f == k).unwrap_or(FIRST.len()));
    all
}

/// Characters that do not show, or that turn the text around, written out: what the person reads is what runs.
pub(crate) fn shown(s: &str) -> String {
    let hidden = |c: char| {
        (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;
