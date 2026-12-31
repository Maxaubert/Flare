//! A real chat from start to end: the page (a stand-in for the browser), the window, the engine and a process of its own.
//! The agent is a stand-in too: this test program, started again as [`stand_in`]. No real one ever runs.

mod codex;

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use flare_chat::chat::{Item, Part, State};
use flare_chat::page::Offers;
use flare_chat::run::Offered;
use flare_chat::{Chat, Command, End, Mode, ModelOffer};
use flare_settings::chat_prefs::{
    chat_mode, folder_trusted, keep_chat_mode, set_chat_on, set_new_agent_tab_word,
};
use flare_shells::first::FirstStart;
use flare_tabs::restore::ChatTab;
use serde_json::{Value, json};
use slint::Global;

use super::chat_view_tests::{World, with_fake};
use super::key_release_tests::key_path_with;
use super::*;
use crate::agent_send::{CHAT_CANNOT, ChatSend};
use crate::chat_ctl::{
    Act, CHAT_BUSY, ChatMsg, ChatMsgBox, Desk, END_MS, FOLDER_NO, MODE_MS, MODE_NO, NO_FOLDER,
    NO_SHELL, NOT_FOUND, Outside, PAST_NO, QUIET_MS, SESSION_BUSY, SHELL_MS, Step, read_past,
};
use crate::shell_drawer::DrawerView;

const ME: &str = "appctl::tests::chat_run_tests::stand_in";
const MARK: &str = "flare-stand-in";
/// Written in the chat's folder, a line for each start with its arguments.
const STARTS: &str = "starts.txt";
/// Written there too: what it heard, a line each ("mode plan", "model opus", "say").
const HEARD: &str = "heard.txt";
/// The modes in this file of the chat's folder are refused; with "silent" none gets an answer.
const REFUSES: &str = "refuses.txt";
const LONG: Duration = Duration::from_secs(30);

// ---- the stand-in -----------------------------------------------------------------------------------------------------

fn out(v: &Value) {
    let mut o = std::io::stdout();
    writeln!(o, "{v}").and_then(|()| o.flush()).expect("a line");
}

fn text(t: &str) {
    out(&json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": t}}}));
    out(
        &json!({"type": "stream_event", "event": {"type": "content_block_start", "content_block": {"type": "text", "text": ""}}}),
    );
    let (a, b) = t.split_at(1);
    for t in [a, b] {
        out(&json!({"type": "stream_event", "event":
            {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}}}));
    }
}

fn done() {
    out(&json!({"type": "result", "subtype": "success", "result": ""}));
}

/// The service refuses the turn for the usage limit: the error is a message of its own, as the published types say.
fn limit() {
    let words = "You reached your limit";
    out(
        &json!({"type": "assistant", "error": "rate_limit", "message": {"id": "limit", "model": "<synthetic>",
        "content": [{"type": "text", "text": words}]}}),
    );
    out(
        &json!({"type": "result", "subtype": "success", "is_error": true, "result": words, "api_error_status": 429}),
    );
}

fn asks(id: &str, tool: &str, input: &Value) {
    out(
        &json!({"type": "control_request", "request_id": id, "request":
        {"subtype": "can_use_tool", "tool_name": tool, "input": input}}),
    );
}

/// Not a test on its own: what the other tests start in the place of the agent. What it does is in the message it gets.
#[test]
fn stand_in() {
    let args = crate::startup::args();
    if !args.iter().any(|a| a == MARK) {
        return;
    }
    let mut starts = std::fs::OpenOptions::new() // sync-ok: test code
        .create(true)
        .append(true)
        .open(STARTS)
        .expect("a file");
    writeln!(starts, "{}", args.join(" ")).expect("a line");
    // The harness has begun a line of its own.
    println!();
    if args.last().is_some_and(|a| a == "app-server") {
        codex::stand_in();
        std::process::exit(0);
    }
    let at = args
        .iter()
        .position(|a| a == "--session-id" || a == "--resume");
    let mut session = args[at.expect("a session") + 1].clone();
    // As the real one: without a word about it, the mode of the person's settings, also for a session that had another.
    let after = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).cloned()
    };
    let mut mode = after("--permission-mode").unwrap_or_else(|| "default".into());
    let model = after("--model").unwrap_or_else(|| "claude-opus-5-6".into());
    let mut heard = std::fs::OpenOptions::new() // sync-ok: test code
        .create(true)
        .append(true)
        .open(HEARD)
        .expect("a file");
    let refuses = std::fs::read_to_string(REFUSES).unwrap_or_default(); // sync-ok: test code
    let status =
        |m: &str| out(&json!({"type": "system", "subtype": "status", "permissionMode": m}));
    let mut asked = 0;
    let mut limited = false;
    for l in std::io::stdin().lines().map_while(Result::ok) {
        let l: Value = serde_json::from_str(&l).expect("json");
        match l["type"].as_str() {
            Some("control_request") if l["request"]["subtype"] == "initialize" => {
                out(
                    &json!({"type": "control_response", "response": {"subtype": "success", "request_id": l["request_id"],
                    "response": {"commands": [{"name": "hi", "description": "Says hi"}], "models": [
                        {"value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default"},
                        {"value": "sonnet", "resolvedModel": "claude-sonnet-5", "displayName": "Sonnet"}]}}}),
                );
            }
            Some("control_request")
                if matches!(
                    l["request"]["subtype"].as_str(),
                    Some("set_model" | "set_permission_mode")
                ) =>
            {
                let r = &l["request"];
                let what = r["mode"].as_str().or(r["model"].as_str()).expect("a word");
                let kind = if r["mode"].is_string() {
                    "mode"
                } else {
                    "model"
                };
                writeln!(heard, "{kind} {what}").expect("a line");
                if refuses.contains("silent") {
                    continue;
                }
                let no = refuses.split_whitespace().any(|m| m == what);
                if kind == "mode" && !no {
                    mode = what.to_string();
                }
                let end = if no { "error" } else { "success" };
                out(
                    &json!({"type": "control_response", "response": {"subtype": end, "request_id": l["request_id"], "error": "Not here"}}),
                );
            }
            Some("control_request") if l["request"]["subtype"] == "interrupt" => {
                out(
                    &json!({"type": "result", "subtype": "error_during_execution", "is_error": true}),
                );
            }
            Some("control_response") => {
                let r = &l["response"]["response"];
                if let Some(m) = r["updatedPermissions"][0]["mode"].as_str() {
                    mode = m.to_string();
                    status(&mode);
                }
                text(
                    &match (r["behavior"].as_str(), &r["updatedInput"]["answers"]) {
                        (Some("allow"), Value::Null) => "It said yes".to_string(),
                        (Some("allow"), a) => format!("It said {a}"),
                        (_, _) => {
                            format!("It said no: {}", r["message"].as_str().unwrap_or_default())
                        }
                    },
                );
                done();
            }
            Some("user") => {
                let c = &l["message"]["content"];
                let said = c.as_str().or_else(|| c[0]["text"].as_str());
                let said = said.unwrap_or_default().to_string();
                writeln!(heard, "say {said}").expect("a line");
                if said == "clear" {
                    session = uuid::Uuid::new_v4().to_string();
                }
                out(
                    &json!({"type": "system", "subtype": "init", "session_id": session, "model": model,
                    "permissionMode": mode}),
                );
                if said == "deaf" {
                    // It never takes it, and ends only when it is ended.
                    std::thread::sleep(LONG); // sync-ok: test code
                }
                out(
                    &json!({"type": "user", "uuid": l["uuid"], "isReplay": true, "message": l["message"]}),
                );
                asked += 1;
                let id = format!("q{asked}");
                limited |= said == "limit";
                if limited {
                    limit();
                    continue;
                }
                match said.as_str() {
                    "run" => asks(&id, "Bash", &json!({"command": "ls"})),
                    "which" => asks(
                        &id,
                        "AskUserQuestion",
                        &json!({"questions": [{"question": "Which?", "header": "",
                        "multiSelect": false, "options": [{"label": "Red", "description": ""}]}]}),
                    ),
                    "plan" => {
                        // It went into its plan mode by itself.
                        mode = "plan".to_string();
                        status(&mode);
                        asks(&id, "ExitPlanMode", &json!({"plan": "First this."}));
                    }
                    "wait" => {}
                    "account" => {
                        let folder = std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_default();
                        let last = folder.rsplit(['/', '\\']).next().unwrap_or_default();
                        text(&format!("account {last}"));
                        done();
                    }
                    "used" => {
                        out(
                            &json!({"type": "stream_event", "event": {"type": "message_start", "message":
                            {"id": "u", "model": "claude-opus-5-6", "usage": {"input_tokens": 40}}}}),
                        );
                        out(
                            &json!({"type": "stream_event", "event": {"type": "message_delta", "usage": {"output_tokens": 2}}}),
                        );
                        out(
                            &json!({"type": "result", "subtype": "success", "result": "Used", "usage": {"input_tokens": 40},
                            "modelUsage": {"claude-opus-5-6": {"contextWindow": 100}}}),
                        );
                    }
                    "die" => {
                        eprintln!("It broke");
                        std::process::exit(3);
                    }
                    "tab" => {
                        text(&format!(
                            "tab {}",
                            std::env::var("FLARE_TAB_ID").unwrap_or_default()
                        ));
                        done();
                    }
                    "behind" => {
                        out(
                            &json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [{"task_id": "a"}]}),
                        );
                        done();
                    }
                    "stays" => {
                        text("Stays");
                        done();
                        std::thread::sleep(LONG); // sync-ok: test code
                    }
                    _ => {
                        text("Hello there");
                        done();
                    }
                }
            }
            _ => {}
        }
    }
    std::process::exit(0);
}

// ---- the room ---------------------------------------------------------------------------------------------------------

/// A window with one chat tab in a real folder, whose page is up.
pub(super) struct Room {
    pub(super) w: World,
    pub(super) dir: tempfile::TempDir,
    /// The chat's tab.
    pub(super) id: String,
    /// The person trusts every folder in the agent itself.
    trusts: Arc<AtomicBool>,
    /// The agent is on this computer.
    there: Arc<AtomicBool>,
    /// How many times the "/" list was read in a process of its own.
    lists: Arc<AtomicUsize>,
    /// Claude's own folder.
    claude: tempfile::TempDir,
    /// The disk is so slow that nothing of a session is read yet.
    slow: Arc<AtomicBool>,
}

/// As Flare's own end: a test that is over while an agent starts would leave that one behind, suspended for ever, and no
/// build could write this program again.
impl Drop for Room {
    fn drop(&mut self) {
        let desk = self.w.f.ctl.try_borrow().ok();
        let desk = desk.and_then(|c| c.chats.as_ref().map(|c| c.desk()));
        if let Some(runs) = desk.and_then(|d| d.try_borrow().ok().map(|d| d.runs())) {
            runs.close();
            runs.wait(LONG); // sync-ok: test code
        }
    }
}

#[test]
fn a_test_that_ends_leaves_no_agent_behind() {
    let r = room();
    r.say(&r.id, "hello");
    r.until("the start", |r| r.running() == 1);
    let runs = r.desk().borrow().runs();
    drop(r);
    assert_eq!(runs.count(), 0);
}

pub(super) fn window_with_chats() -> Room {
    #[cfg(target_os = "macos")]
    flare_proc::guard::use_test_entry("appctl::tests::mods_tests::plugin_install::guard_entry")
        .expect("a guard");
    let (f, h, _shell) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    let trusts = Arc::new(AtomicBool::new(true));
    let there = Arc::new(AtomicBool::new(true));
    let lists = Arc::new(AtomicUsize::new(0));
    let (t, p, l) = (trusts.clone(), there.clone(), lists.clone());
    let slow = Arc::new(AtomicBool::new(false));
    let s = slow.clone();
    let claude = tempfile::tempdir().unwrap();
    f.ctl
        .borrow_mut()
        .set_convo_claude_dir(Some(claude.path().to_path_buf()));
    let n = lists.clone();
    let find = move |_: &Path| {
        let exe = std::env::current_exe().expect("this program");
        p.load(Ordering::SeqCst).then_some(exe)
    };
    f.ctl.borrow_mut().set_chats(Outside {
        find: Arc::new(find.clone()),
        find_codex: Arc::new(find),
        list_codex: Arc::new(move |_, _| {
            n.fetch_add(1, Ordering::SeqCst);
            Some(Offered {
                commands: vec![Command {
                    name: "draw".into(),
                    about: "Draws".into(),
                    args: String::new(),
                }],
                models: Vec::new(),
            })
        }),
        trusts: Arc::new(move |_, _, _| t.load(Ordering::SeqCst)),
        args: Arc::new(|own| {
            let mut a = [ME, "--exact", "--nocapture", "--", MARK]
                .map(String::from)
                .to_vec();
            a.extend(own);
            a
        }),
        list: Arc::new(move |_, _| {
            l.fetch_add(1, Ordering::SeqCst);
            Some(Offered {
                commands: vec![Command {
                    name: "hi".into(),
                    about: "Says hi".into(),
                    args: String::new(),
                }],
                models: vec![ModelOffer {
                    id: "sonnet".into(),
                    resolves: "claude-sonnet-5".into(),
                    ..ModelOffer::default()
                }],
            })
        }),
        past: Arc::new(move |of| {
            let from = Instant::now();
            while s.load(Ordering::SeqCst) && from.elapsed() < LONG {
                std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code
            }
            read_past(of)
        }),
    });
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let id = f.ctl.borrow().front_id().unwrap();
    let w = World { f, made, id, kp };
    let dir = tempfile::tempdir().unwrap();
    Room {
        w,
        dir,
        id: String::new(),
        trusts,
        there,
        lists,
        claude,
        slow,
    }
}

pub(super) fn room() -> Room {
    let mut r = window_with_chats();
    r.id = r.chat_in(r.dir.path());
    r.w.page_ready();
    r
}

impl Room {
    pub(super) fn chat_in(&self, dir: &Path) -> String {
        let dir = dir.to_str().unwrap();
        let id = self.w.f.ctl.borrow_mut().open_folder(dir);
        self.w.f.ctl.borrow_mut().set_chat_tab(&id, true);
        self.w.turn();
        id
    }

    pub(super) fn desk(&self) -> Rc<RefCell<Desk>> {
        self.w.f.ctl.borrow().chats.as_ref().unwrap().desk()
    }

    pub(super) fn page(&self, m: &Value) {
        self.w.fake().chat_says(&m.to_string());
        self.w.turn();
    }

    pub(super) fn say(&self, tab: &str, words: &str) {
        self.page(&json!({"t": "say", "chat": tab, "text": words, "files": []}));
    }

    pub(super) fn reply(&self, tab: &str, id: &str, how: &str) {
        self.page(&json!({"t": "reply", "chat": tab, "id": id, "how": how}));
    }

    /// Time passes for the window.
    pub(super) fn later(&self, ms: u64) {
        self.w.f.clock.set(self.w.f.clock.get() + ms);
        self.w.f.h.advance(ms);
        self.w.turn();
    }

    pub(super) fn until(&self, what: &str, mut is: impl FnMut(&Room) -> bool) {
        let from = Instant::now();
        while from.elapsed() < LONG {
            self.w.turn();
            self.w.f.h.advance(30);
            if is(self) {
                self.w.turn();
                return;
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code
        }
        panic!("timed out waiting for {what}");
    }

    pub(super) fn chat<R>(&self, tab: &str, f: impl FnOnce(&Chat) -> R) -> R {
        let desk = self.desk();
        let desk = desk.borrow();
        f(&desk.talk(tab).expect("a chat").chat)
    }

    pub(super) fn step(&self, tab: &str) -> Step {
        self.desk()
            .borrow()
            .talk(tab)
            .map_or(Step::Off, |t| t.step())
    }

    /// The last answer: its words and its end.
    pub(super) fn answer(&self, tab: &str) -> (String, Option<End>) {
        self.chat(tab, |c| {
            let last = c.items.iter().rev().find_map(|i| match i {
                Item::Answer { parts, end, .. } => Some((parts, end)),
                _ => None,
            });
            last.map_or_else(Default::default, |(parts, end)| {
                let all = parts.iter().filter_map(|p| match p {
                    Part::Text(t) => Some(t.as_str()),
                    Part::Steps(_) => None,
                });
                (all.collect(), end.clone())
            })
        })
    }

    pub(super) fn answered(&self, tab: &str, words: &str) {
        self.until(words, |r| {
            r.answer(tab) == (words.to_string(), Some(End::Done))
                && r.chat(tab, Chat::state) == State::Idle
        });
    }

    pub(super) fn failed(&self, tab: &str, why: &str) {
        self.until(why, |r| match r.answer(tab).1 {
            Some(End::Failed(e)) => e.contains(why),
            _ => false,
        });
    }

    pub(super) fn asked(&self, tab: &str) -> String {
        self.until("a question", |r| r.chat(tab, |c| !c.asks.is_empty()));
        self.chat(tab, |c| c.asks[0].id.clone())
    }

    /// The arguments of each start in the room's folder.
    pub(super) fn starts(&self) -> Vec<String> {
        let all = std::fs::read_to_string(self.dir.path().join(STARTS)); // sync-ok: test code
        all.unwrap_or_default().lines().map(String::from).collect()
    }

    /// What the stand-ins in the room's folder heard.
    fn heard(&self) -> Vec<String> {
        let all = std::fs::read_to_string(self.dir.path().join(HEARD)); // sync-ok: test code
        all.unwrap_or_default().lines().map(String::from).collect()
    }

    fn refuses(&self, modes: &str) {
        std::fs::write(self.dir.path().join(REFUSES), modes).unwrap(); // sync-ok: test code
    }

    fn mode(&self, tab: &str) -> Option<Mode> {
        self.chat(tab, |c| c.mode.clone())
    }

    fn pick(&self, what: &str, id: &str) {
        self.page(&json!({"t": what, "chat": self.id, "id": id}));
    }

    /// A mode is picked and a message sent before the agent's word about the mode can come in between, however slow
    /// this PC is.
    fn pick_and_say(&self, mode: &str, words: &str) {
        for m in [
            json!({"t": "mode", "chat": self.id, "id": mode}),
            json!({"t": "say", "chat": self.id, "text": words, "files": []}),
        ] {
            self.w.fake().chat_says(&m.to_string());
        }
        self.w.turn();
    }

    /// The agent has had nothing to do for so long that it ends.
    fn quiet_end(&self) {
        self.later(QUIET_MS + 1);
        self.until("its end", |r| {
            r.step(&r.id) == Step::Off && r.running() == 0
        });
    }

    /// The page's last word about the chat.
    fn head(&self) -> Value {
        self.later(30);
        self.said(&self.id, "chat").pop().expect("a chat")
    }

    pub(super) fn running(&self) -> usize {
        self.desk().borrow().runs().count()
    }

    pub(super) fn said(&self, tab: &str, t: &str) -> Vec<Value> {
        let all = self.w.posts().into_iter();
        all.filter(|m| m["chat"] == tab && m["t"] == t).collect()
    }
}

// ---- the folder -------------------------------------------------------------------------------------------------------

#[test]
fn nothing_starts_in_a_folder_the_person_said_no_yes_to() {
    let r = room();
    r.trusts.store(false, Ordering::SeqCst);
    // The "/" list is a process too.
    r.page(&json!({"t": "commands", "chat": r.id}));
    r.until("no list", |r| {
        r.desk().borrow().talk(&r.id).unwrap().head.offers == Offers::Failed
    });
    r.say(&r.id, "hello");
    let q = r.asked(&r.id);
    r.page(&json!({"t": "commands", "chat": r.id}));
    assert_eq!(r.step(&r.id), Step::Folder);
    // A yes that comes with the card was meant for something else.
    r.reply(&r.id, &q, "allow");
    assert_eq!(r.step(&r.id), Step::Folder);
    let nothing = |r: &Room| {
        assert!(r.starts().is_empty() && r.running() == 0);
        assert_eq!(r.lists.load(Ordering::SeqCst), 0);
        assert!(!folder_trusted(
            &r.w.f.prefs,
            r.dir.path().to_str().unwrap()
        ));
    };
    nothing(&r);
    r.later(600);
    r.reply(&r.id, &q, "deny");
    r.failed(&r.id, FOLDER_NO);
    nothing(&r);
    // The message comes back, once.
    r.later(30);
    let back = r.said(&r.id, "unsent");
    assert_eq!(back.len(), 1);
    assert_eq!(back[0]["all"][0]["text"], "hello");
    // Asked again for the next message. An old question's answer is no answer.
    r.say(&r.id, "hello");
    let again = r.asked(&r.id);
    r.later(600);
    r.reply(&r.id, &q, "allow");
    assert_eq!(r.step(&r.id), Step::Folder);
    nothing(&r);
    r.reply(&r.id, &again, "allow");
    r.answered(&r.id, "Hello there");
    assert_eq!(r.starts().len(), 1);
    // Once for each folder: another chat there starts at once.
    let two = r.chat_in(r.dir.path());
    r.say(&two, "hello");
    r.answered(&two, "Hello there");
    r.w.shells_heard_nothing();
}

#[test]
fn a_stop_before_the_start_gives_the_message_back_and_starts_nothing() {
    let r = room();
    r.trusts.store(false, Ordering::SeqCst);
    r.say(&r.id, "hello");
    r.asked(&r.id);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.later(30);
    assert_eq!(r.step(&r.id), Step::Off);
    assert_eq!(r.said(&r.id, "unsent").len(), 1);
    assert!(r.starts().is_empty());
    // A no with words: they are the person's, and stay.
    r.say(&r.id, "hello");
    let q = r.asked(&r.id);
    r.later(600);
    r.page(&json!({"t": "reply", "chat": r.id, "id": q, "how": "deny", "words": "not here"}));
    assert!(r.w.put_in(&r.id).contains("not here"));
}

#[test]
fn an_agent_that_is_not_there_is_said() {
    let r = room();
    r.there.store(false, Ordering::SeqCst);
    r.say(&r.id, "hello");
    r.failed(&r.id, NOT_FOUND);
    assert!(r.starts().is_empty());
    r.there.store(true, Ordering::SeqCst);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
}

// ---- talk -------------------------------------------------------------------------------------------------------------

#[test]
fn a_message_starts_the_agent_and_its_answer_comes_in_the_page() {
    let r = room();
    assert_eq!(r.running(), 0, "nothing runs before the first message");
    r.page(&json!({"t": "draft", "chat": r.id, "text": "he"}));
    r.say(&r.id, "hello");
    assert_eq!(r.desk().borrow().talk(&r.id).unwrap().draft, "");
    r.answered(&r.id, "Hello there");
    r.later(30);
    let last = r.said(&r.id, "chat").pop().unwrap();
    assert_eq!(last["state"], "idle");
    let words: String = r.w.posts().iter().map(Value::to_string).collect();
    assert!(
        words.contains("Hello there") || words.contains("ello there"),
        "{words}"
    );
    // It speaks for this tab.
    r.say(&r.id, "tab");
    let mgr = r.w.f.ctl.borrow().deps.host.manager();
    let token = mgr.tab_token(&r.id).unwrap();
    r.answered(&r.id, &format!("tab {token}"));
    // One process for both, in a new session that the tab keeps.
    let starts = r.starts();
    assert_eq!(starts.len(), 1);
    let chat = r.w.f.ctl.borrow().model().chat_of(&r.id).cloned().unwrap();
    assert!(starts[0].contains(&format!("--session-id {}", chat.session.unwrap())));
    // The mode is the person's own: none is given.
    assert!(!starts[0].contains("--permission-mode"));
    r.w.shells_heard_nothing();
}

#[test]
fn a_yes_and_a_no_reach_the_question_they_were_for_and_no_other() {
    let r = room();
    let other = tempfile::tempdir().unwrap();
    let two = r.chat_in(other.path());
    r.say(&r.id, "run");
    r.say(&two, "run");
    // Both agents call theirs "q1".
    assert_eq!((r.asked(&r.id), r.asked(&two)), ("q1".into(), "q1".into()));
    r.later(600);
    let open = |r: &Room, tab: &str| r.chat(tab, |c| c.asks.len());
    r.reply(&r.id, "q2", "allow");
    r.reply("nobody", "q1", "allow");
    assert_eq!((open(&r, &r.id), open(&r, &two)), (1, 1));
    // The one that the message names, also when it is behind.
    r.reply(&r.id, "q1", "allow");
    r.answered(&r.id, "It said yes");
    assert_eq!(open(&r, &two), 1);
    // The same yes again answers nothing.
    r.reply(&r.id, "q1", "allow");
    r.page(&json!({"t": "reply", "chat": two, "id": "q1", "how": "deny", "words": "use rg"}));
    r.until("the no", |r| r.answer(&two).0.contains("use rg"));
    // The question is gone by now: what was written is not.
    let no =
        |tab: &str| json!({"t": "reply", "chat": tab, "id": "q1", "how": "deny", "words": "late"});
    r.page(&no(&two));
    assert_eq!(r.w.put_in(&two), "late");
    r.page(&no(&r.id));
    assert_eq!(r.desk().borrow().talk(&r.id).unwrap().draft, "late");
    r.w.shells_heard_nothing();
}

#[test]
fn questions_and_a_plan_are_answered_from_the_page() {
    let r = room();
    r.say(&r.id, "which");
    let q = r.asked(&r.id);
    r.later(600);
    r.page(&json!({"t": "answers", "chat": r.id, "id": q, "answers": [["Red"]]}));
    r.answered(&r.id, "It said {\"Which?\":\"Red\"}");
    r.say(&r.id, "plan");
    let q = r.asked(&r.id);
    r.later(600);
    // A mode that nobody offered is no yes.
    r.page(
        &json!({"t": "reply", "chat": r.id, "id": q, "how": "allow", "mode": "bypassPermissions"}),
    );
    assert_eq!(r.chat(&r.id, |c| c.asks.len()), 1);
    r.reply(&r.id, &q, "allow");
    r.answered(&r.id, "It said yes");
}

#[test]
fn a_stop_ends_the_turn_and_not_the_agent() {
    let r = room();
    r.say(&r.id, "wait");
    r.until("the turn", |r| {
        r.step(&r.id) == Step::On && r.chat(&r.id, |c| c.items.len() == 1 && c.session.len() == 36)
    });
    r.until("it was taken", |r| {
        r.chat(
            &r.id,
            |c| matches!(&c.items[0], Item::Mine { id, .. } if !c.waits(id)),
        )
    });
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.until("the stop", |r| r.answer(&r.id).1 == Some(End::Stopped));
    assert_eq!(r.step(&r.id), Step::On);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    assert_eq!(r.starts().len(), 1);
}

#[test]
fn an_agent_that_dies_in_a_turn_is_said_and_the_next_message_goes_on_with_its_session() {
    let r = room();
    r.say(&r.id, "die");
    r.failed(&r.id, "It broke");
    r.until("its end", |r| {
        r.running() == 0 && r.step(&r.id) == Step::Off
    });
    r.later(1000);
    assert_eq!(r.starts().len(), 1, "nothing starts by itself");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let starts = r.starts();
    let session = r.chat(&r.id, |c| c.session.clone());
    assert_eq!(starts.len(), 2);
    assert!(starts[0].contains(&format!("--session-id {session}")));
    assert!(starts[1].contains(&format!("--resume {session}")));
}

#[test]
fn a_cleared_session_is_the_tabs_new_one_and_no_other_chat_gets_either() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let old = r.chat(&r.id, |c| c.session.clone());
    r.say(&r.id, "clear");
    r.until("another session", |r| r.chat(&r.id, |c| c.session != old));
    r.until("its answer", |r| r.chat(&r.id, Chat::state) == State::Idle);
    let new = r.chat(&r.id, |c| c.session.clone());
    let kept = r.w.f.ctl.borrow().model().chat_of(&r.id).cloned().unwrap();
    assert_eq!(kept.session.as_deref(), Some(new.as_str()));
    // The process may still write to the old one: nobody else may, until it is gone.
    let two = r.chat_in(r.dir.path());
    r.w.f.ctl.borrow_mut().set_tab_chat(
        &two,
        Some(ChatTab {
            agent: AgentKind::Claude,
            session: Some(old),
        }),
    );
    r.desk().borrow_mut().close(&two);
    r.say(&two, "hello");
    r.failed(&two, SESSION_BUSY);
    assert_eq!(r.starts().len(), 1);
    let id = r.id.clone();
    r.w.f.ctl.borrow_mut().close_now(&id);
    r.until("its end", |r| r.running() == 0);
    r.w.turn();
    r.say(&two, "hello");
    r.answered(&two, "Hello there");
}

#[test]
fn the_list_of_commands_is_read_once_and_comes_from_the_agent_when_it_runs() {
    let r = room();
    let offers = |r: &Room| r.desk().borrow().talk(&r.id).unwrap().head.offers;
    r.page(&json!({"t": "commands", "chat": r.id}));
    r.page(&json!({"t": "commands", "chat": r.id}));
    r.until("the list", |r| offers(r) == Offers::Ready);
    assert_eq!(r.lists.load(Ordering::SeqCst), 1);
    assert_eq!(r.chat(&r.id, |c| c.commands[0].name.clone()), "hi");
    // The models come with it.
    let models = r.desk().borrow().talk(&r.id).unwrap().head.models.clone();
    assert_eq!((models.len(), models[0].name.as_str()), (1, "Sonnet 5"));
    let two = r.chat_in(r.dir.path());
    r.say(&two, "hello");
    r.answered(&two, "Hello there");
    r.page(&json!({"t": "commands", "chat": two}));
    assert_eq!(r.chat(&two, |c| c.commands.len()), 1);
    assert_eq!(r.lists.load(Ordering::SeqCst), 1);
}

#[test]
fn a_session_that_is_named_after_its_first_message_was_taken_is_kept() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let desk = r.desk();
    let mut d = desk.borrow_mut();
    let session = d.talk(&r.id).unwrap().session().unwrap().to_string();
    let n = d.talk(&r.id).unwrap().number();
    d.talk_mut(&r.id).unwrap().forget_session();
    let ready = flare_chat::Event::Ready {
        session: session.clone(),
        model: String::new(),
    };
    d.event(&r.id, n, ready, 0);
    let saved = d.acts().into_iter().find_map(|a| match a {
        Act::Save(_, s) => s,
        _ => None,
    });
    assert_eq!(saved, Some(session));
}

#[test]
fn what_waited_for_a_turn_goes_with_the_agent_that_died_in_it() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let port = r.w.f.ctl.borrow().chat_port.clone().unwrap();
    r.say(&r.id, "wait");
    assert_eq!(port.send(&r.id, ChatSend::Compact), Ok(()));
    r.say(&r.id, "die");
    r.failed(&r.id, "It broke");
    r.until("its end", |r| r.step(&r.id) == Step::Off);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    r.later(1000);
    let all = r.chat(&r.id, |c| format!("{:?}", c.items));
    assert!(!all.contains("/compact"), "{all}");
}

#[test]
fn a_folder_that_is_not_there_is_said_and_nothing_starts() {
    let r = room();
    let desk = r.desk();
    for folder in ["", "not/whole", "/nobody/has/this/folder"] {
        r.trusts.store(folder.is_empty(), Ordering::SeqCst);
        let id = r.w.second_tab();
        r.w.f.ctl.borrow_mut().set_chat_tab(&id, true);
        desk.borrow_mut().close(&id);
        desk.borrow_mut().open(&id, AgentKind::Claude, None, folder);
        r.say(&id, "hello");
        r.failed(&id, NO_FOLDER);
        assert_eq!(r.running(), 0);
    }
}

/// A profile can go to another folder as the shell starts. The agent's folder, the one that is asked about and the one its
/// session is saved with are the tab's own.
#[test]
fn the_shell_behind_a_chat_never_moves_it_to_another_folder() {
    let r = room();
    let dir = r.dir.path().to_str().unwrap().to_string();
    let away = tempfile::tempdir().unwrap();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let seen = |r: &Room| r.w.f.ctl.borrow().hub.prompts_seen(&r.id);
    let before = seen(&r);
    let report = super::claude_sessions_tests::prompt_report(away.path().to_str().unwrap());
    r.w.f.say(&dir, &report);
    r.until("the shell's word", |r| seen(r) > before);
    let folder = |r: &Room| {
        let c = r.w.f.ctl.borrow();
        let tab = c.model().state.tabs.iter().find(|t| t.id == r.id);
        tab.unwrap().cwd.clone()
    };
    assert_eq!(folder(&r), dir);
    // As after a restart: the chat is made anew from what the tab says, and its session is in that folder only.
    r.desk().borrow_mut().close(&r.id);
    r.until("its end", |r| r.running() == 0);
    r.w.turn();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let starts = r.starts();
    assert_eq!(starts.len(), 2);
    assert!(starts[1].contains("--resume"));
}

#[test]
fn a_chat_behind_leaves_the_find_bar_of_the_terminal_in_front_open() {
    let r = room();
    r.say(&r.id, "hello");
    let first = r.w.id.clone();
    r.w.bring(&first);
    r.w.f.key(ctrl("f", "KeyF"));
    r.w.turn();
    assert!(r.w.f.h.comp.get_find_open());
    r.answered(&r.id, "Hello there");
    let kept = r.w.f.ctl.borrow().model().chat_of(&r.id).cloned().unwrap();
    assert!(kept.session.is_some(), "it was saved meanwhile");
    assert!(r.w.f.h.comp.get_find_open());
}

// ---- drafts -----------------------------------------------------------------------------------------------------------

#[test]
fn a_draft_waits_in_its_chat_and_so_does_a_message_that_comes_back_behind() {
    let r = room();
    r.trusts.store(false, Ordering::SeqCst);
    r.page(&json!({"t": "draft", "chat": r.id, "text": "half a"}));
    let other = tempfile::tempdir().unwrap();
    let two = r.chat_in(other.path());
    assert_eq!(r.said(&two, "draft").pop().unwrap()["text"], "");
    // Its last words come after the switch.
    r.page(&json!({"t": "draft", "chat": r.id, "text": "half a line"}));
    r.w.bring(&r.id);
    assert_eq!(r.said(&r.id, "draft").pop().unwrap()["text"], "half a line");
    r.say(&r.id, "hello");
    r.page(&json!({"t": "draft", "chat": r.id, "text": "more"}));
    let q = r.asked(&r.id);
    r.w.bring(&two);
    r.later(600);
    // A click that was on its way at the switch.
    r.reply(&r.id, &q, "deny");
    r.failed(&r.id, FOLDER_NO);
    assert!(r.said(&r.id, "unsent").is_empty());
    let draft = r.desk().borrow().talk(&r.id).unwrap().draft.clone();
    assert_eq!(draft, "more\n\nhello");
    // The page is new after a crash and gets all of it again.
    r.w.bring(&r.id);
    r.w.page_ends();
    r.w.wait(crate::web_ctl::chat::CHAT_BACK_MS);
    r.w.page_ready();
    let last = r.said(&r.id, "chat").pop().unwrap();
    assert_eq!(
        (&last["all"], last["len"].as_u64()),
        (&json!(true), Some(2))
    );
    let words = r.said(&r.id, "draft").pop().unwrap()["text"].clone();
    assert_eq!(words, draft.as_str());
}

/// The page still draws a chat whose tab went behind a terminal, and nothing fills it anew when the tab comes back: it has
/// to hear all of it meanwhile.
#[test]
fn a_chat_behind_a_terminal_is_up_to_date_when_it_comes_back() {
    let r = room();
    let first = r.w.id.clone();
    r.w.bring(&first);
    r.say(&r.id, "run");
    let q = r.asked(&r.id);
    r.later(30);
    let last = |r: &Room| r.said(&r.id, "chat").pop().unwrap();
    assert_eq!(last(&r)["state"], "needs");
    assert_eq!(last(&r)["asks"][0]["id"], q);
    // The card is new to the person when the tab comes back: a click waits.
    assert!(r.said(&r.id, "hold").is_empty());
    r.w.bring(&r.id);
    assert_eq!(r.said(&r.id, "hold").len(), 1);
    r.w.turn();
    assert_eq!(r.said(&r.id, "hold").len(), 1, "once");
    // Words of a no that came too late, and a message that nobody took, are in the field and not in a draft that the page
    // never asks for.
    r.later(600);
    r.reply(&r.id, &q, "allow");
    r.answered(&r.id, "It said yes");
    r.w.bring(&first);
    r.page(&json!({"t": "reply", "chat": r.id, "id": q, "how": "deny", "words": "late"}));
    r.say(&r.id, "deaf");
    r.until("the message", |r| r.step(&r.id) == Step::On);
    let desk = r.desk();
    let n = desk.borrow().talk(&r.id).unwrap().number();
    let dies = flare_chat::Event::Closed { error: None };
    let m = UiMsg::Chat(ChatMsgBox(ChatMsg::Event(r.id.clone(), n, dies)));
    r.w.f.ctl.borrow_mut().on_msg(m);
    assert_eq!(r.said(&r.id, "unsent").len(), 1);
    assert_eq!(desk.borrow().talk(&r.id).unwrap().draft, "");
    r.w.bring(&r.id);
    assert_eq!(r.w.put_in(&r.id), "late");
}

/// The page says its draft once more as it goes to another chat, and that word can come after Flare put something in it.
#[test]
fn what_flare_put_in_a_draft_behind_stays_when_the_page_says_the_draft_late() {
    let r = room();
    let draft = |r: &Room| r.desk().borrow().talk(&r.id).unwrap().draft.clone();
    let two = r.chat_in(r.dir.path());
    r.desk().borrow_mut().draft_more(&r.id, "not here");
    r.page(&json!({"t": "draft", "chat": r.id, "text": "half a line"}));
    assert_eq!(draft(&r), "half a line\n\nnot here");
    r.page(&json!({"t": "draft", "chat": r.id, "text": "half a line more"}));
    assert_eq!(draft(&r), "half a line more\n\nnot here", "once");
    // Sent just before the switch: only what was sent is gone.
    r.say(&r.id, "wait");
    assert_eq!(draft(&r), "not here");
    assert_eq!(r.w.f.ctl.borrow().front_id(), Some(two));
    // The page has it from here on, and what it says is all of it.
    r.w.bring(&r.id);
    assert_eq!(r.said(&r.id, "draft").pop().unwrap()["text"], "not here");
    r.page(&json!({"t": "draft", "chat": r.id, "text": ""}));
    assert_eq!(draft(&r), "");
}

// ---- its end ----------------------------------------------------------------------------------------------------------

#[test]
fn a_quiet_agent_ends_and_the_next_message_starts_it_again() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    r.later(QUIET_MS - 60_000);
    assert_eq!(r.step(&r.id), Step::On);
    r.later(61_000);
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    assert!(
        r.chat(&r.id, |c| c.items.len() == 2),
        "no word of it in the chat"
    );
    r.say(&r.id, "hello");
    r.until("an answer", |r| {
        r.chat(&r.id, |c| c.items.len() == 4 && c.state() == State::Idle)
    });
    assert!(r.starts()[1].contains("--resume"));
    // A message on the way out waits for the next one, and is not given back.
    r.later(QUIET_MS + 1);
    r.say(&r.id, "hello");
    r.until("an answer", |r| {
        r.chat(&r.id, |c| c.items.len() == 6 && c.state() == State::Idle)
    });
    assert!(r.said(&r.id, "unsent").is_empty());
    assert_eq!(r.starts().len(), 3);
}

#[test]
fn an_agent_with_a_question_a_turn_or_work_behind_is_never_quiet() {
    let r = room();
    for words in ["run", "wait", "behind"] {
        let dir = tempfile::tempdir().unwrap();
        let id = r.chat_in(dir.path());
        r.say(&id, words);
        r.until(words, |r| match words {
            "run" => r.chat(&id, |c| !c.asks.is_empty()),
            "behind" => r.step(&id) == Step::On && r.chat(&id, Chat::state) == State::Idle,
            _ => r.step(&id) == Step::On,
        });
        for _ in 0..3 {
            r.later(QUIET_MS);
        }
        assert_eq!(r.step(&id), Step::On, "{words}");
        // Its tab's end is its own end.
        r.w.f.ctl.borrow_mut().close_now(&id);
        r.until("its end", |r| r.running() == 0);
    }
}

#[test]
fn a_quiet_agent_that_does_not_end_by_itself_is_ended() {
    let r = room();
    r.say(&r.id, "stays");
    r.answered(&r.id, "Stays");
    r.later(QUIET_MS + 1);
    assert_eq!(r.step(&r.id), Step::End);
    r.later(END_MS + 1);
    r.until("its end", |r| {
        r.running() == 0 && r.step(&r.id) == Step::Off
    });
}

#[test]
fn a_tab_or_flare_that_closes_leaves_no_agent_behind_also_in_a_start() {
    // In the middle of a start, whenever that is.
    for wait in [0, 1, 20, 200] {
        let r = room();
        r.say(&r.id, "deaf");
        r.until("the start", |r| r.running() == 1);
        std::thread::sleep(Duration::from_millis(wait)); // sync-ok: test code
        let id = r.id.clone();
        r.w.f.ctl.borrow_mut().close_now(&id);
        r.until("its end", |r| r.running() == 0);
    }
    for wait in [0, 200] {
        let r = room();
        r.say(&r.id, "deaf");
        r.until("the start", |r| r.running() == 1);
        std::thread::sleep(Duration::from_millis(wait)); // sync-ok: test code
        r.w.f.ctl.borrow_mut().finish();
        let runs = r.desk().borrow().runs();
        assert!(runs.wait(LONG), "one is left");
        // Nothing starts any more.
        r.desk().borrow_mut().say(&r.id, "hello", 0);
        assert_eq!(runs.count(), 0);
    }
}

#[test]
fn a_word_of_an_older_process_changes_nothing() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let n = r.desk().borrow().talk(&r.id).unwrap().number();
    let items = r.chat(&r.id, |c| c.items.len());
    let m = |e| UiMsg::Chat(ChatMsgBox(ChatMsg::Event(r.id.clone(), n - 1, e)));
    for e in [
        flare_chat::Event::Text("old".into()),
        flare_chat::Event::Closed { error: None },
        flare_chat::Event::Gone,
    ] {
        r.w.f.ctl.borrow_mut().on_msg(m(e));
    }
    assert_eq!(r.chat(&r.id, |c| c.items.len()), items);
    assert_eq!(r.step(&r.id), Step::On);
}

#[test]
fn a_tab_whose_shell_never_runs_says_so() {
    let r = room();
    let desk = r.desk();
    desk.borrow_mut()
        .open("x", AgentKind::Claude, None, "C:\\x");
    desk.borrow_mut().say("x", "hello", 0);
    assert!(!desk.borrow_mut().shell("x", None, SHELL_MS - 1));
    assert_eq!(desk.borrow().waiting(), ["x"]);
    assert!(desk.borrow_mut().shell("x", None, SHELL_MS));
    r.failed("x", NO_SHELL);
    // The "/" list waits for the shell as well, and no longer.
    let offers = || desk.borrow().talk("x").unwrap().head.offers;
    desk.borrow_mut().commands("x");
    assert!(!desk.borrow_mut().list("x", None, 100));
    assert!(!desk.borrow_mut().list("x", None, 99 + SHELL_MS));
    assert_eq!(
        (offers(), desk.borrow().lists_waiting()),
        (Offers::Asked, vec!["x".to_string()])
    );
    assert!(desk.borrow_mut().list("x", None, 100 + SHELL_MS));
    assert_eq!(offers(), Offers::Failed);
    assert!(desk.borrow().lists_waiting().is_empty());
}

// ---- the rest of Flare ------------------------------------------------------------------------------------------------

#[test]
fn what_flare_gives_a_chat_never_answers_a_question_and_never_reaches_the_shell() {
    let r = room();
    let port = r.w.f.ctl.borrow().chat_port.clone().unwrap();
    assert_eq!(port.send(&r.id, ChatSend::Draft("a note")), Ok(()));
    assert_eq!(r.w.put_in(&r.id), "", "it only queues");
    r.w.turn();
    assert_eq!(r.w.put_in(&r.id), "a note");
    assert_eq!(r.chat(&r.id, |c| c.items.len()), 0, "it is not sent");
    // Nothing to compact yet.
    assert_eq!(port.send(&r.id, ChatSend::Compact), Err(CHAT_CANNOT));
    r.say(&r.id, "run");
    let q = r.asked(&r.id);
    r.later(600);
    assert_eq!(port.send(&r.id, ChatSend::Message("yes")), Err(CHAT_BUSY));
    let answer = crate::plugin_answer::AnswerReq::from_params(
        &json!({"kind": "permission", "answer": "allow_once", "tool": "Bash"}),
    )
    .unwrap();
    let yes = ChatSend::Answer {
        id: &q,
        digest: "x",
        answer: &answer,
    };
    assert_eq!(port.send(&r.id, yes), Err(CHAT_CANNOT));
    assert_eq!(r.chat(&r.id, |c| c.asks.len()), 1);
    // After the turn, and then the end.
    assert_eq!(port.send(&r.id, ChatSend::Compact), Ok(()));
    assert_eq!(port.send(&r.id, ChatSend::End { now: false }), Ok(()));
    r.w.turn();
    assert_eq!(r.chat(&r.id, |c| c.items.len()), 1);
    r.reply(&r.id, "q1", "allow");
    r.until("the end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    let mine: Vec<String> = r.chat(&r.id, |c| {
        let all = c.items.iter().filter_map(|i| match i {
            Item::Mine { text, .. } => Some(text.clone()),
            _ => None,
        });
        all.collect()
    });
    assert_eq!(mine, ["run", "/compact"]);
    // The picker of files stays closed: the chat takes none yet.
    let picks = Rc::new(Cell::new(0));
    let seen = Rc::clone(&picks);
    let mut c = r.w.f.ctl.borrow_mut();
    c.set_pick_attach(Rc::new(move |_, _, _| seen.set(seen.get() + 1)));
    c.attach(&r.id, flare_win::pick::PickWhat::Files);
    drop(c);
    assert_eq!(picks.get(), 0);
    r.w.shells_heard_nothing();
}

#[test]
fn a_new_claude_is_a_chat_only_when_the_setting_says_so() {
    let r = window_with_chats();
    let f = &r.w.f;
    let dir = r.dir.path().to_str().unwrap();
    let open = |far: bool| {
        let first = FirstStart::new(dir, far, Some("hello to you")).unwrap();
        let id = f.ctl.borrow_mut().open_claude(dir, first, "pwsh", true);
        r.w.turn();
        let chat = f.ctl.borrow().model().chat_of(&id).is_some();
        (id, chat)
    };
    assert!(!open(false).1);
    set_new_agent_tab_word(&f.prefs, "chat");
    assert!(!open(false).1, "Chat is off");
    set_chat_on(&f.prefs, true);
    assert!(!open(true).1, "Remote Control is the terminal's");
    // Its first message waits for the folder question as any other.
    r.trusts.store(false, Ordering::SeqCst);
    let (id, chat) = open(false);
    assert!(chat);
    let q = r.asked(&id);
    assert!(r.starts().is_empty());
    r.later(600);
    r.w.page_ready();
    r.reply(&id, &q, "allow");
    r.answered(&id, "Hello there");
    for s in f.made_with(dir) {
        let has = env_of(&s, "FLARE_FIRST_MESSAGE").is_some();
        let own = env_of(&s, flare_shells::env::TAB_ID_VAR)
            == f.ctl.borrow().deps.host.manager().tab_token(&id);
        assert!(!(has && own), "the shell behind the chat has the message");
    }
}

/// The owner's choice of 2026-12-29. Before it a new tab was a terminal whatever the setting said.
#[test]
fn a_new_tab_is_a_chat_when_agent_tabs_open_in_chat_and_a_folder_of_the_arrow_menu_a_terminal() {
    let r = window_with_chats();
    let f = &r.w.f;
    let is_chat = |id: &str| f.ctl.borrow().model().chat_of(id).is_some();
    let new = || {
        f.ctl.borrow_mut().new_tab();
        r.w.turn();
        f.ctl.borrow().front_id().unwrap()
    };
    let by_key = || {
        r.w.press(KeyEvent::new("t", "KeyT").ctrl());
        f.ctl.borrow().front_id().unwrap()
    };
    set_new_agent_tab_word(&f.prefs, "chat");
    assert!(!is_chat(&new()), "Chat is off");
    set_chat_on(&f.prefs, true);
    // A Mac's window cannot show a chat yet.
    let chats = !cfg!(target_os = "macos");
    let id = new();
    assert_eq!(is_chat(&id), chats);
    if chats {
        r.w.page_ready();
        assert!(r.w.has_keys(), "what is typed goes to the chat");
    }
    assert_eq!(is_chat(&by_key()), chats);
    assert!(r.starts().is_empty(), "no agent runs before a message");
    // The arrow menu's folders.
    let folder = r.dir.path().to_str().unwrap();
    f.ctl.borrow_mut().open_recent(folder);
    r.w.turn();
    let id = f.ctl.borrow().front_id().unwrap();
    assert!(!is_chat(&id));
    set_new_agent_tab_word(&f.prefs, "terminal");
    assert!(!is_chat(&new()) && !is_chat(&by_key()));
}

// ---- the model and the mode -----------------------------------------------------------------------------------------

#[test]
fn a_model_and_a_mode_are_picked_before_the_first_message_and_while_it_runs() {
    let r = room();
    let had = r.head();
    assert_eq!(
        (&had["mode"], &had["model"]),
        (&json!(""), &json!("")),
        "nobody knows them yet"
    );
    assert_eq!(had["models"].as_array().unwrap().len(), 3);
    r.pick("model", "sonnet");
    r.pick("mode", "acceptEdits");
    // Nothing that the chat does not offer.
    r.pick("model", "nope");
    r.pick("mode", "bypassPermissions");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let start = r.starts().remove(0);
    assert!(
        start.contains("--model sonnet") && start.contains("--permission-mode acceptEdits"),
        "{start}"
    );
    assert_eq!(r.heard(), ["mode acceptEdits", "say hello"]);
    let m = r.head();
    assert_eq!(
        (&m["model"], &m["model_name"]),
        (&json!("sonnet"), &json!("Sonnet 5"))
    );
    assert_eq!(m["mode"], "acceptEdits");
    // While it runs: on when it says so.
    r.pick("mode", "plan");
    r.until("the mode", |r| r.mode(&r.id) == Some(Mode::Plan));
    r.pick("model", "default");
    r.until("the model", |r| {
        r.heard().last().is_some_and(|l| l == "model default")
    });
    r.until("its name", |r| r.head()["model_name"] == "Opus 5.6");
    // One that it refuses changes nothing, and the chat says so.
    r.quiet_end();
    r.refuses("auto");
    r.say(&r.id, "hello");
    r.until("an answer", |r| {
        r.starts().len() == 2 && r.chat(&r.id, Chat::state) == State::Idle
    });
    let notes = r.chat(&r.id, |c| {
        c.items
            .iter()
            .filter(|i| matches!(i, Item::Note(_)))
            .count()
    });
    r.pick("mode", "auto");
    r.until("a note", |r| {
        r.chat(&r.id, |c| {
            c.items
                .iter()
                .filter(|i| matches!(i, Item::Note(_)))
                .count()
        }) == notes + 1
    });
    assert_eq!(r.mode(&r.id), Some(Mode::Plan));
}

#[test]
fn a_session_that_goes_on_has_its_mode_before_it_hears_a_word() {
    let r = room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    r.pick("mode", "plan");
    r.until("the mode", |r| r.mode(&r.id) == Some(Mode::Plan));
    r.pick("model", "sonnet");
    r.until("the model", |r| {
        r.heard().iter().any(|l| l == "model sonnet")
    });
    r.quiet_end();
    r.say(&r.id, "hello");
    r.say(&r.id, "hello");
    r.until("both", |r| {
        r.heard().iter().filter(|l| *l == "say hello").count() == 3
    });
    let second = r.starts()[1].clone();
    assert!(
        second.contains("--resume") && second.contains("--model sonnet"),
        "{second}"
    );
    assert!(
        !second.contains("--permission-mode"),
        "it would end a plan mode"
    );
    assert_eq!(r.heard()[3..], ["mode plan", "say hello", "say hello"]);
    r.until("rest", |r| r.chat(&r.id, Chat::state) == State::Idle);
    assert_eq!(r.mode(&r.id), Some(Mode::Plan));
    // Flare starts anew: the session still knows it.
    let session = r
        .desk()
        .borrow()
        .talk(&r.id)
        .unwrap()
        .session()
        .unwrap()
        .to_string();
    assert_eq!(chat_mode(&r.w.f.prefs, &session).as_deref(), Some("plan"));
}

#[test]
fn a_chat_of_the_last_time_is_never_looser_than_it_was() {
    let r = room();
    let session = "0b6f0f0e-1111-4222-8333-444455556666";
    keep_chat_mode(&r.w.f.prefs, session, "auto");
    let dir = r.dir.path().to_str().unwrap();
    let id = r.w.f.ctl.borrow_mut().open_folder(dir);
    r.w.f.ctl.borrow_mut().set_tab_chat(
        &id,
        Some(ChatTab {
            agent: AgentKind::Claude,
            session: Some(session.into()),
        }),
    );
    r.w.turn();
    assert_eq!(r.mode(&id), Some(Mode::Auto), "shown before anything runs");
    // It does not take that one any more: it asks about everything then, and says so.
    r.refuses("auto");
    r.say(&id, "hello");
    r.answered(&id, "Hello there");
    assert_eq!(r.heard(), ["mode auto", "mode default", "say hello"]);
    assert_eq!(r.mode(&id), Some(Mode::Ask));
    assert!(r.chat(&id, |c| c.items.iter().any(
        |i| matches!(i, Item::Note(n) if n.contains("Auto is not available"))
    )));
}

#[test]
fn a_mode_that_nobody_said_yes_to_sends_no_message() {
    let r = room();
    // Asking would be looser than a plan mode that is refused.
    r.refuses("plan");
    r.pick_and_say("plan", "hello");
    r.failed(&r.id, MODE_NO);
    assert_eq!(r.heard(), ["mode plan"]);
    r.later(30);
    assert_eq!(r.said(&r.id, "unsent").len(), 1, "the message comes back");
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    // One that says nothing about it.
    r.refuses("silent");
    r.say(&r.id, "hello");
    r.until("the question", |r| r.heard().len() == 2);
    // A stop gives the message back at once.
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.later(30);
    assert_eq!(r.said(&r.id, "unsent").len(), 2);
    r.say(&r.id, "hello");
    r.later(MODE_MS - 1000);
    assert_eq!(r.step(&r.id), Step::On);
    r.later(1001);
    r.failed(&r.id, MODE_NO);
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    assert_eq!(r.heard(), ["mode plan", "mode plan"]);
    // With another mode it goes on.
    r.refuses("plan");
    r.pick("mode", "default");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
}

#[test]
fn a_message_after_a_picked_mode_waits_for_the_yes() {
    let r = room();
    r.refuses("plan auto");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let unsent = |r: &Room| {
        r.later(30);
        r.said(&r.id, "unsent").len()
    };
    // The person sends it at once, before anybody knows that this mode is not to be had.
    r.pick_and_say("plan", "hello");
    r.until("the message is back", |r| {
        r.chat(&r.id, Chat::state) == State::Idle && unsent(r) == 1
    });
    assert_eq!(r.heard(), ["say hello", "mode plan"]);
    assert_eq!((r.mode(&r.id), r.step(&r.id)), (Some(Mode::Ask), Step::On));
    // To be asked is no less than what "Auto" would have been.
    r.pick("mode", "auto");
    r.say(&r.id, "hello");
    r.until("both", |r| r.heard().len() == 4);
    assert_eq!(r.heard()[2..], ["mode auto", "say hello"]);
    r.answered(&r.id, "Hello there");
    // One that is taken.
    r.pick("mode", "acceptEdits");
    r.say(&r.id, "hello");
    r.until("both", |r| r.heard().len() == 6);
    assert_eq!(r.heard()[4..], ["mode acceptEdits", "say hello"]);
    r.answered(&r.id, "Hello there");
    assert_eq!((r.mode(&r.id), unsent(&r)), (Some(Mode::AcceptEdits), 1));
}

#[test]
fn a_picked_mode_with_no_answer_holds_nothing_for_ever_and_is_the_next_ones() {
    let r = room();
    r.refuses("silent");
    // In a turn that runs: a stop ends that turn too, and the message comes back.
    r.say(&r.id, "wait");
    r.until("the turn", |r| r.heard() == ["say wait"]);
    r.pick("mode", "plan");
    r.say(&r.id, "hello");
    r.until("the pick", |r| r.heard().len() == 2);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.until("the end of the turn", |r| {
        r.chat(&r.id, Chat::state) == State::Idle
    });
    r.later(30);
    assert_eq!(r.said(&r.id, "unsent").len(), 1);
    assert_eq!(r.answer(&r.id).1, Some(End::Stopped));
    // No word at all: it is said after a minute, and the agent goes on.
    r.say(&r.id, "hello");
    r.later(MODE_MS + 1);
    r.later(30);
    assert_eq!(r.said(&r.id, "unsent").len(), 2);
    assert!(r.chat(&r.id, |c| {
        c.items
            .iter()
            .any(|i| matches!(i, Item::Note(n) if n == MODE_NO))
    }));
    assert_eq!(r.step(&r.id), Step::On);
    assert_eq!(r.heard(), ["say wait", "mode plan"]);
    // It ends before it said yes: the next one is told the mode that was picked.
    r.pick("mode", "plan");
    r.until("the pick", |r| r.heard().len() == 3);
    let port = r.w.f.ctl.borrow().chat_port.clone().unwrap();
    assert_eq!(port.send(&r.id, ChatSend::End { now: true }), Ok(()));
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    assert_eq!(r.mode(&r.id), Some(Mode::Plan));
    r.refuses("");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    assert_eq!(r.heard()[3..], ["mode plan", "say hello"]);
}

#[test]
fn an_end_while_it_waits_for_its_mode_starts_no_other_one() {
    let r = room();
    r.refuses("silent");
    r.pick("mode", "plan");
    r.say(&r.id, "hello");
    r.until("the question", |r| r.heard().len() == 1);
    let port = r.w.f.ctl.borrow().chat_port.clone().unwrap();
    assert_eq!(port.send(&r.id, ChatSend::End { now: true }), Ok(()));
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    r.later(30);
    assert_eq!(r.said(&r.id, "unsent").len(), 1);
    assert_eq!((r.starts().len(), r.heard().len()), (1, 1));
    // Stopped: nothing waits any more, so its silence is no failure of a message.
    r.say(&r.id, "hello");
    r.until("the question", |r| r.heard().len() == 2);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.later(MODE_MS + 1);
    r.until("its end", |r| {
        r.step(&r.id) == Step::Off && r.running() == 0
    });
    assert_eq!(r.answer(&r.id).1, Some(End::Stopped));
}

#[test]
fn the_last_picked_mode_wins_and_a_refused_one_holds_up_no_end() {
    let end = |now| crate::chat_ctl::PortDo::End { now };
    let off = |r: &Room| {
        r.until("its end", |r| {
            r.step(&r.id) == Step::Off && r.running() == 0
        });
    };
    // The agent says nothing about the first one, and is on its way out when the second one is picked.
    let r = room();
    r.refuses("silent");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    {
        let desk = r.desk();
        let mut d = desk.borrow_mut();
        d.pick_mode(&r.id, "acceptEdits", 0);
        d.port(&r.id, &end(true), 0);
        d.pick_mode(&r.id, "plan", 0);
    }
    off(&r);
    assert_eq!(r.mode(&r.id), Some(Mode::Plan));
    // It was to end after the message that came back.
    let r = room();
    r.refuses("plan");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    {
        let desk = r.desk();
        let mut d = desk.borrow_mut();
        d.pick_mode(&r.id, "plan", 0);
        d.say(&r.id, "hello", 0);
        d.port(&r.id, &end(false), 0);
    }
    off(&r);
    assert_eq!(r.heard(), ["say hello", "mode plan"]);
}

#[test]
fn a_yes_to_a_plan_asks_for_nothing_when_the_mode_before_it_refused_all() {
    let r = room();
    r.said_before(1);
    keep_chat_mode(&r.w.f.prefs, OLD, "dontAsk");
    let id = r.comes_back();
    r.say(&id, "plan");
    let q = r.asked(&id);
    r.later(600);
    r.reply(&id, &q, "allow");
    r.answered(&id, "It said yes");
    assert_eq!(r.mode(&id), Some(Mode::DontAsk));
}

#[test]
fn a_yes_to_a_plan_is_never_looser_than_the_mode_before_it() {
    for (before, after) in [
        (None, Mode::Ask),
        (Some("acceptEdits"), Mode::AcceptEdits),
        (Some("plan"), Mode::Ask),
    ] {
        let r = room();
        if let Some(m) = before {
            r.pick("mode", m);
        }
        r.say(&r.id, "plan");
        let q = r.asked(&r.id);
        assert_eq!(r.mode(&r.id), Some(Mode::Plan), "it says that it plans");
        r.later(600);
        r.reply(&r.id, &q, "allow");
        assert_eq!(r.mode(&r.id), Some(after.clone()), "{before:?}");
        r.answered(&r.id, "It said yes");
        assert_eq!(r.mode(&r.id), Some(after), "{before:?}");
    }
    // Another one is the person's own pick.
    let r = room();
    r.say(&r.id, "plan");
    let q = r.asked(&r.id);
    r.later(600);
    r.page(&json!({"t": "reply", "chat": r.id, "id": q, "how": "allow", "mode": "auto"}));
    r.answered(&r.id, "It said yes");
    assert_eq!(r.mode(&r.id), Some(Mode::Auto));
}

#[test]
fn the_title_is_the_persons_own_name_or_the_first_message_and_never_the_folder_again() {
    let r = room();
    let title = |r: &Room| r.head()["title"].clone();
    assert_eq!(title(&r), "");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    assert_eq!(title(&r), "hello");
    r.w.f.ctl.borrow_mut().model.set_name(&r.id, "Mine");
    r.w.f.ctl.borrow_mut().refresh();
    assert_eq!(title(&r), "Mine");
    r.w.f.ctl.borrow_mut().model.set_name(&r.id, "");
    r.w.f.ctl.borrow_mut().refresh();
    assert_eq!(title(&r), "hello");
}

#[test]
fn the_page_hears_of_another_look_once() {
    let r = room();
    r.w.turn();
    let had = r.said(&r.id, "theme").len();
    crate::Theme::get(&r.w.f.h.comp).set_accent_solid(slint::Color::from_rgb_u8(1, 2, 3));
    r.w.f.ctl.borrow_mut().on_look_changed();
    r.w.f.ctl.borrow_mut().on_look_changed();
    let all = r.said(&r.id, "theme");
    assert_eq!(all.len(), had + 1);
    let last = all.last().unwrap();
    assert!(last["tokens"].to_string().contains("#010203"), "{last}");
}

#[test]
fn a_chat_message_never_shows_its_words_in_a_log() {
    let m = UiMsg::Chat(ChatMsgBox(ChatMsg::Page("secret".into())));
    assert_eq!(format!("{m:?}"), "Chat(ChatMsg::Page)");
}

// ---- what was said before ---------------------------------------------------------------------------------------------

const OLD: &str = "0b6f0f0e-1111-4222-8333-444455556666";

impl Room {
    /// Claude's file of the session [`OLD`], in the room's folder.
    fn file(&self) -> PathBuf {
        let folder = self.dir.path().to_str().unwrap();
        flare_convo::transcript_path_in(self.claude.path(), folder, OLD).unwrap()
    }

    /// `turns` turns in it: "Say 0", "It is 0" and so on.
    fn said_before(&self, turns: usize) {
        let mut all = String::new();
        for n in 0..turns {
            for m in [
                json!({"type": "user", "uuid": format!("m{n}"), "message": {"role": "user", "content": format!("Say {n}")}}),
                json!({"type": "assistant", "uuid": format!("a{n}"), "message": {"content": [{"type": "text", "text": format!("It is {n}")}]}}),
            ] {
                all.push_str(&format!("{m}\n"));
            }
        }
        std::fs::create_dir_all(self.file().parent().unwrap()).unwrap(); // sync-ok: test code
        std::fs::write(self.file(), all).unwrap(); // sync-ok: test code
    }

    /// A tab whose chat goes on with that session, as after a new start of Flare.
    fn comes_back(&self) -> String {
        let dir = self.dir.path().to_str().unwrap();
        let id = self.w.f.ctl.borrow_mut().open_folder(dir);
        let chat = ChatTab {
            agent: AgentKind::Claude,
            session: Some(OLD.into()),
        };
        self.w.f.ctl.borrow_mut().set_tab_chat(&id, Some(chat));
        self.w.turn();
        id
    }

    fn items(&self, tab: &str) -> usize {
        self.chat(tab, |c| c.items.len())
    }

    /// What the page has of `tab`, from all that it was told: the words by their numbers.
    fn drawn(&self, tab: &str) -> std::collections::BTreeMap<u64, String> {
        let mut has = std::collections::BTreeMap::new();
        for m in self.said(tab, "chat") {
            if m["all"] == true {
                has.clear();
            }
            for s in m["set"].as_array().unwrap() {
                let words = s[1]["text"].as_str().or(s[1]["parts"][0]["text"].as_str());
                has.insert(
                    s[0].as_u64().unwrap(),
                    words.unwrap_or_default().to_string(),
                );
            }
        }
        has
    }
}

#[test]
fn a_chat_that_comes_back_shows_what_was_said_and_starts_nothing() {
    let r = room();
    r.said_before(250);
    let before = std::fs::read(r.file()).unwrap(); // sync-ok: test code
    let id = r.comes_back();
    r.until("the newest part", |r| r.items(&id) == 200);
    assert_eq!(r.chat(&id, Chat::state), State::Idle);
    assert_eq!((r.step(&id), r.running()), (Step::Off, 0));
    r.later(30);
    let head = r.said(&id, "chat").pop().unwrap();
    assert_eq!(
        (&head["older"], &head["loading"], &head["title"]),
        (&json!(true), &json!(false), &json!("Say 0"))
    );
    let has = r.drawn(&id);
    assert_eq!(has.len(), 200);
    assert_eq!(has.values().next().unwrap(), "Say 150");
    let last = *has.keys().last().unwrap();
    // The older ones come as they are asked for, above it, and nothing changes its number.
    for (n, more) in [(400, true), (500, false)] {
        r.page(&json!({"t": "older", "chat": id}));
        r.until("an older part", |r| r.items(&id) == n);
        let head = r.said(&id, "chat").pop().unwrap();
        assert_eq!(
            (&head["older"], &head["title"]),
            (&json!(more), &json!("Say 0"))
        );
    }
    let has = r.drawn(&id);
    assert_eq!((has.len(), has.keys().last()), (500, Some(&last)));
    let all: Vec<&String> = has.values().collect();
    assert_eq!((all[0], all[499]), (&"Say 0".into(), &"It is 249".into()));
    assert_eq!(std::fs::read(r.file()).unwrap(), before); // sync-ok: test code
    assert!(r.starts().is_empty());

    // The next message goes on under it.
    r.say(&id, "hello");
    r.answered(&id, "Hello there");
    assert_eq!(r.items(&id), 502);
    assert!(r.starts()[0].contains(&format!("--resume {OLD}")));
}

#[test]
fn a_part_with_nothing_to_draw_does_not_end_the_older_ones() {
    let r = room();
    r.said_before(100);
    let newer = std::fs::read_to_string(r.file()).unwrap(); // sync-ok: test code
    let line = |id: &str, after: &str, text: &str| {
        let message = json!({"role": "user", "content": text});
        json!({"type": "user", "uuid": id, "parentUuid": after, "message": message}).to_string()
    };
    // A very long message that the person took back, right above the newest part.
    let long = "x".repeat(4_200_000);
    let (_, newer) = newer.split_once('\n').unwrap();
    let all = [
        &line("first", "root", "First"),
        &line("long", "first", &long),
        &line("m0", "first", "Say 0"),
        newer,
    ]
    .join("\n");
    std::fs::write(r.file(), all).unwrap(); // sync-ok: test code
    let id = r.comes_back();
    r.until("the newest part", |r| r.items(&id) == 200);
    r.page(&json!({"t": "older", "chat": id}));
    r.until("the first one", |r| r.items(&id) == 202);
    assert_eq!(r.drawn(&id).values().next().unwrap(), "First");
}

#[test]
fn nothing_writes_to_a_session_before_it_is_read_and_each_message_stands_there_once() {
    let r = room();
    r.said_before(2);
    r.slow.store(true, Ordering::SeqCst);
    let id = r.comes_back();
    r.say(&id, "hello");
    // Its shell runs by now, so nothing else holds the start.
    r.until("the shell", |r| {
        r.w.f.ctl.borrow().deps.host.agent_env(&id).is_some()
    });
    r.later(1000);
    assert!(matches!(r.step(&id), Step::Shell(_)), "it waits");
    assert_eq!((r.running(), r.items(&id)), (0, 1));
    r.slow.store(false, Ordering::SeqCst);
    r.answered(&id, "Hello there");
    r.later(30);
    let has = r.drawn(&id);
    let all: Vec<&str> = has.values().map(String::as_str).collect();
    assert_eq!(
        all,
        [
            "Say 0",
            "It is 0",
            "Say 1",
            "It is 1",
            "hello",
            "Hello there"
        ]
    );

    // It died in a turn: what is here stays, and is not read again.
    r.say(&id, "die");
    r.failed(&id, "It broke");
    r.until("its end", |r| r.running() == 0);
    assert_eq!(r.items(&id), 8);

    // A read that was for this tab before it was closed and opened again says nothing any more.
    let late = flare_chat::history::Past {
        items: vec![Item::Note("late".into())],
        ..Default::default()
    };
    r.desk().borrow_mut().past(&id, 1, Some(late));
    assert_eq!(r.items(&id), 8);
}

#[test]
fn a_session_that_cannot_be_read_is_said_once_and_the_chat_goes_on() {
    let r = room();
    // No file at all, and one with nothing that is known in it.
    for file in [None, Some("no json\n{}\n")] {
        if let Some(text) = file {
            r.said_before(0);
            std::fs::write(r.file(), text).unwrap(); // sync-ok: test code
        }
        let id = r.comes_back();
        r.until("a note", |r| r.items(&id) == 1);
        r.later(30);
        assert_eq!(r.drawn(&id).values().next().unwrap(), PAST_NO);
        let head = r.said(&id, "chat").pop().unwrap();
        assert_eq!(head["older"], json!(false));
        r.desk().borrow_mut().close(&id);
    }
    // One that goes away while the person reads it.
    let r = room();
    r.said_before(150);
    let id = r.comes_back();
    r.until("the newest part", |r| r.items(&id) == 200);
    std::fs::write(r.file(), "{}\n").unwrap(); // sync-ok: test code
    r.page(&json!({"t": "older", "chat": id}));
    r.until("a note", |r| r.items(&id) == 201);
    let head = r.said(&id, "chat").pop().unwrap();
    assert_eq!(head["older"], json!(false), "no button that does nothing");
    r.say(&id, "hello");
    r.answered(&id, "Hello there");
}
