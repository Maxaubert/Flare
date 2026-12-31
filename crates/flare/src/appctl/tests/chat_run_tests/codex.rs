//! The same with Codex. Its stand-in speaks `codex app-server`'s JSON lines, as recorded from codex-cli 0.180.0.

use flare_agent::kinds::AgentKind;

use super::*;
use crate::appctl::tests::auto_msg_tests::{RESET, T0, WORDS, go_to, switch, usage, wall};
use crate::appctl::tests::chat_state_tests::account_room_at;
use crate::auto_msg::AFTER_RESET_S;

/// Written in the chat's folder: how each start opened its session, and in which folder it ran and was told.
const OPENS: &str = "opens.txt";
/// When one of these is in the folder, the stand-in is not signed in, or says that another Codex has the session.
const SIGNED_OUT: &str = "signed-out";
const BUSY: &str = "busy";
/// When its used-up limit resets: not when Claude's does.
const CODEX_RESET: i64 = RESET + 7_200;

// ---- the stand-in -----------------------------------------------------------------------------------------------------

struct Fake {
    thread: String,
    turns: u32,
    items: u32,
}

impl Fake {
    fn tells(&self, method: &str, mut p: Value) {
        p["threadId"] = json!(self.thread);
        out(&json!({"method": method, "params": p}));
    }

    fn turn(&self) -> String {
        format!("t{}", self.turns)
    }

    fn takes(&self, l: &Value) {
        let id = &l["params"]["clientUserMessageId"];
        let item = json!({"type": "userMessage", "id": "u", "clientId": id});
        self.tells("item/started", json!({"item": item}));
    }

    fn text(&mut self, t: &str) {
        self.items += 1;
        let id = format!("a{}", self.items);
        let item = json!({"type": "agentMessage", "id": id, "text": ""});
        self.tells("item/started", json!({"item": item}));
        let (a, b) = t.split_at(1);
        for t in [a, b] {
            self.tells("item/agentMessage/delta", json!({"itemId": id, "delta": t}));
        }
    }

    fn ends(&self, status: &str, error: &Value) {
        let turn = json!({"id": self.turn(), "status": status, "error": error});
        self.tells("turn/completed", json!({"turn": turn}));
    }

    fn answers(&mut self, t: &str) {
        self.text(t);
        self.ends("completed", &Value::Null);
    }

    /// The person's message `said` began a turn.
    fn does(&mut self, said: &str) {
        match said {
            "wait" => {}
            "die" => {
                eprintln!("It broke");
                std::process::exit(3);
            }
            "run" => {
                let item = json!({"type": "commandExecution", "id": "c", "command": "ls", "status": "inProgress"});
                self.tells("item/started", json!({"item": item}));
                let how = "item/commandExecution/requestApproval";
                let p = json!({"threadId": self.thread, "itemId": "c", "command": "ls"});
                out(&json!({"id": self.turns, "method": how, "params": p}));
            }
            "limit" => {
                let w = |used: u64, at: i64| json!({"usedPercent": used, "resetsAt": at});
                let all = json!({"limitId": "codex", "primary": w(100, CODEX_RESET), "secondary": w(4, CODEX_RESET + 9_000)});
                out(
                    &json!({"method": "account/rateLimits/updated", "params": {"rateLimits": all}}),
                );
                let error = json!({"message": "You are out of messages", "codexErrorInfo": "usageLimitExceeded"});
                self.ends("failed", &error);
            }
            "hello" => self.answers("Hello there"),
            other => self.answers(&format!("Heard: {other}")),
        }
    }
}

pub(super) fn stand_in() {
    let mut f = Fake {
        thread: String::new(),
        turns: 0,
        items: 0,
    };
    let has = |file: &str| Path::new(file).exists(); // sync-ok: test code
    for l in std::io::stdin().lines().map_while(Result::ok) {
        let l: Value = serde_json::from_str(&l).expect("json");
        let (id, p) = (&l["id"], &l["params"]);
        let ok = |r: Value| out(&json!({"id": id, "result": r}));
        let said = p["input"][0]["text"].as_str().unwrap_or_default();
        match l["method"].as_str() {
            Some("initialize") => ok(json!({"userAgent": "x"})),
            Some("account/read") if has(SIGNED_OUT) => {
                ok(json!({"account": null, "requiresOpenaiAuth": true}));
            }
            Some("account/read") => ok(json!({"account": {"type": "chatgpt"}})),
            Some(how @ ("thread/start" | "thread/resume")) => {
                let mut opens = std::fs::OpenOptions::new() // sync-ok: test code
                    .create(true)
                    .append(true)
                    .open(OPENS)
                    .expect("a file");
                let old = p["threadId"].as_str().unwrap_or("-");
                let own = std::env::current_dir().expect("a folder");
                let told = p["cwd"].as_str().expect("a folder");
                writeln!(opens, "{how}|{old}|{}|{told}", own.display()).expect("a line");
                if has(BUSY) {
                    let e =
                        json!({"message": format!("thread {old} already has an active writer")});
                    out(&json!({"id": id, "error": e}));
                    continue;
                }
                f.thread = match old {
                    "-" => uuid::Uuid::new_v4().to_string(),
                    old => old.to_string(),
                };
                ok(json!({"thread": {"id": f.thread}, "model": "gpt-6.3-astra"}));
            }
            Some("turn/start") => {
                f.turns += 1;
                ok(json!({"turn": {"id": f.turn()}}));
                f.tells("turn/started", json!({"turn": {"id": f.turn()}}));
                f.takes(&l);
                f.does(said);
            }
            Some("turn/steer") => {
                ok(json!({"turnId": f.turn()}));
                f.takes(&l);
                f.answers(&format!("Also: {said}"));
            }
            Some("turn/interrupt") => {
                ok(json!({}));
                f.ends("interrupted", &Value::Null);
            }
            Some(_) => {}
            // The person's answer to its question.
            None => {
                let how = l["result"]["decision"].as_str().expect("a decision");
                let status = if how == "accept" {
                    "completed"
                } else {
                    "declined"
                };
                let item = json!({"type": "commandExecution", "id": "c", "command": "ls", "status": status});
                f.tells("item/completed", json!({"item": item}));
                f.answers(&format!("It said {how}"));
            }
        }
    }
}

// ---- the room ---------------------------------------------------------------------------------------------------------

fn codex_room() -> Room {
    let mut r = window_with_chats();
    r.id = r.codex_in(r.dir.path());
    r.w.page_ready();
    r
}

impl Room {
    fn codex_in(&self, dir: &Path) -> String {
        let dir = dir.to_str().unwrap();
        let id = self.w.f.ctl.borrow_mut().open_folder(dir);
        let codex = Some(AgentKind::Codex);
        self.w.f.ctl.borrow_mut().set_chat_tab_of(&id, codex);
        self.w.turn();
        id
    }

    /// How each start opened its session: the method, the old session, and the folder it runs in and was told.
    fn opens(&self) -> Vec<Vec<String>> {
        let all = std::fs::read_to_string(self.dir.path().join(OPENS)); // sync-ok: test code
        let one = |l: &str| l.split('|').map(String::from).collect();
        all.unwrap_or_default().lines().map(one).collect()
    }

    /// The person's last message was taken, and the turn runs.
    fn taken(&self) {
        self.until("it was taken", |r| {
            r.chat(&r.id, |c| match c.items.last() {
                Some(Item::Mine { id, .. }) => !c.session.is_empty() && !c.waits(id),
                _ => false,
            })
        });
    }

    fn has(&self, file: &str) {
        std::fs::write(self.dir.path().join(file), "").expect("a file"); // sync-ok: test code
    }

    fn kept(&self) -> Option<String> {
        let c = self.w.f.ctl.borrow();
        c.model().chat_of(&self.id).cloned().unwrap().session
    }
}

// ---- the tests --------------------------------------------------------------------------------------------------------

#[test]
fn codex_asks_about_the_folder_first_and_then_runs_in_it() {
    let r = codex_room();
    r.trusts.store(false, Ordering::SeqCst);
    r.say(&r.id, "hello");
    let q = r.asked(&r.id);
    let card = r.chat(&r.id, |c| format!("{:?}", c.asks[0]));
    assert!(card.contains("Start Codex in this folder?"), "{card}");
    assert!(!card.contains("Claude"), "{card}");
    r.later(600);
    r.reply(&r.id, &q, "deny");
    r.failed(&r.id, "Codex was not started");
    assert!(r.starts().is_empty() && r.opens().is_empty() && r.running() == 0);
    r.say(&r.id, "hello");
    let q = r.asked(&r.id);
    r.later(600);
    r.reply(&r.id, &q, "allow");
    r.answered(&r.id, "Hello there");
    let starts = r.starts();
    assert_eq!(starts.len(), 1);
    assert!(starts[0].ends_with(" app-server"), "{starts:?}");
    let opens = r.opens();
    assert_eq!(opens[0][..2], ["thread/start", "-"]);
    let dir = r.dir.path().to_str().unwrap();
    assert_eq!(opens[0][3], dir);
    assert_eq!(
        std::fs::canonicalize(&opens[0][2]).unwrap(), // sync-ok: test code
        std::fs::canonicalize(dir).unwrap()           // sync-ok: test code
    );
    r.w.shells_heard_nothing();
}

#[test]
fn a_message_into_a_turn_of_codexs_steers_it_and_a_stop_ends_only_the_turn() {
    let r = codex_room();
    r.say(&r.id, "wait");
    r.taken();
    r.say(&r.id, "more");
    r.answered(&r.id, "Also: more");
    r.say(&r.id, "wait");
    r.taken();
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.until("the stop", |r| r.answer(&r.id).1 == Some(End::Stopped));
    assert_eq!(r.step(&r.id), Step::On);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    assert_eq!((r.starts().len(), r.opens().len()), (1, 1));
}

#[test]
fn a_command_of_codexs_waits_for_the_person() {
    let r = codex_room();
    for (how, says) in [("allow", "It said accept"), ("deny", "It said decline")] {
        r.say(&r.id, "run");
        let q = r.asked(&r.id);
        let title = r.chat(&r.id, |c| format!("{:?}", c.asks[0].kind));
        assert!(title.contains("Run a command"), "{title}");
        r.later(600);
        assert_eq!(r.chat(&r.id, Chat::state), State::NeedsYou);
        r.reply(&r.id, &q, how);
        r.answered(&r.id, says);
    }
    let steps = r.chat(&r.id, |c| {
        let parts = c.items.iter().filter_map(|i| match i {
            Item::Answer { parts, .. } => Some(parts),
            _ => None,
        });
        parts
            .flatten()
            .filter(|p| matches!(p, Part::Steps(_)))
            .count()
    });
    assert_eq!(steps, 2);
}

#[test]
fn a_codex_that_dies_goes_on_in_its_own_session_with_the_next_message() {
    let r = codex_room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let session = r.kept().expect("Codex named it, and the tab keeps it");
    r.say(&r.id, "die");
    r.failed(&r.id, "It broke");
    r.until("its end", |r| {
        r.running() == 0 && r.step(&r.id) == Step::Off
    });
    r.later(1000);
    assert_eq!(r.opens().len(), 1, "nothing starts by itself");
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    assert_eq!(r.opens()[1][..2], ["thread/resume", session.as_str()]);
    // Nobody else writes to it meanwhile.
    let two = r.codex_in(r.dir.path());
    let chat = ChatTab {
        agent: AgentKind::Codex,
        session: Some(session),
    };
    r.w.f.ctl.borrow_mut().set_tab_chat(&two, Some(chat));
    r.desk().borrow_mut().close(&two);
    r.say(&two, "hello");
    r.failed(&two, SESSION_BUSY);
    assert_eq!(r.opens().len(), 2);
}

#[test]
fn a_session_that_another_codex_has_open_says_so_and_is_kept() {
    let r = codex_room();
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    let session = r.kept();
    r.say(&r.id, "die");
    r.until("its end", |r| r.step(&r.id) == Step::Off);
    r.has(BUSY);
    r.say(&r.id, "hello");
    r.failed(&r.id, SESSION_BUSY);
    assert!(session.is_some() && r.kept() == session);
}

#[test]
fn a_codex_that_is_not_there_or_not_signed_in_is_said() {
    let r = codex_room();
    r.there.store(false, Ordering::SeqCst);
    r.say(&r.id, "hello");
    r.failed(&r.id, "Codex was not found on this computer.");
    r.there.store(true, Ordering::SeqCst);
    r.has(SIGNED_OUT);
    r.say(&r.id, "hello");
    r.failed(&r.id, "codex login");
    assert!(r.opens().is_empty());
}

/// Codex takes such a folder without a word, and its first command fails.
#[test]
fn codex_does_not_start_in_a_folder_with_a_line_end_behind_it() {
    let r = codex_room();
    let folder = format!("{}\r", r.dir.path().to_str().unwrap());
    let desk = r.desk();
    desk.borrow_mut().close(&r.id);
    desk.borrow_mut()
        .open(&r.id, AgentKind::Codex, None, &folder);
    r.say(&r.id, "hello");
    r.failed(&r.id, NO_FOLDER);
    assert!(r.starts().is_empty());
}

/// Its limit is not Claude's: it has its own time, and no message after Claude's reset.
#[test]
fn codexs_limit_says_its_own_time_and_not_claudes() {
    let r = codex_room();
    let f = &r.w.f;
    switch(f, true);
    let at = wall(f);
    usage(f, T0 + 10, 100.0, RESET);
    r.say(&r.id, "limit");
    r.limited(&r.id);
    let time = f.ctl.borrow().auto_time(CODEX_RESET);
    assert_eq!(
        r.notes(&r.id),
        [format!("The usage limit resets at {time}.")]
    );
    go_to(f, &at, RESET);
    usage(f, RESET + 5, 2.0, RESET + 18_000);
    go_to(f, &at, RESET + AFTER_RESET_S);
    r.later(60_000);
    assert_eq!(r.sent(&r.id, WORDS), 0);
    assert!(!r.tip(&r.id).contains("Continues at"), "{}", r.tip(&r.id));
}

/// As `a_chats_limit_switches_the_account_by_itself`, where the chat is Claude's.
#[test]
fn codexs_limit_leaves_claudes_account_as_it_is() {
    let (mut r, clock) = account_room_at(true);
    flare_settings::agent_prefs::set_auto_switch_on(&r.w.f.prefs, true);
    r.id = r.codex_in(r.dir.path());
    let account = |r: &Room| {
        let hub = r.w.f.ctl.borrow().accounts_hub().unwrap();
        hub.borrow().store().active_id("claude").to_string()
    };
    let before = account(&r);
    r.say(&r.id, "limit");
    r.limited(&r.id);
    r.w.f.ctl.borrow_mut().claude_step();
    // As long as Claude's own limit would need.
    clock.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(2) {
        r.w.f.ctl.borrow_mut().claude_step();
        r.w.turn();
        r.w.f.h.advance(30);
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code
    }
    assert_eq!(account(&r), before);
}

/// Codex never says its skills by itself: they are read beside it, also while it runs.
#[test]
fn codexs_skills_are_read_while_it_runs_and_not_in_a_folder_with_no_yes() {
    let r = codex_room();
    let offers = |r: &Room| r.desk().borrow().talk(&r.id).unwrap().head.offers;
    let list = json!({"t": "commands", "chat": r.id});
    r.trusts.store(false, Ordering::SeqCst);
    r.page(&list);
    r.until("no list", |r| offers(r) == Offers::Failed);
    r.say(&r.id, "hello");
    let q = r.asked(&r.id);
    r.page(&list);
    assert_eq!(offers(&r), Offers::Failed);
    assert_eq!(r.lists.load(Ordering::SeqCst), 0);
    r.later(600);
    r.reply(&r.id, &q, "allow");
    r.answered(&r.id, "Hello there");
    r.page(&list);
    r.until("the list", |r| offers(r) == Offers::Ready);
    assert_eq!(r.lists.load(Ordering::SeqCst), 1);
    assert_eq!(r.chat(&r.id, |c| c.commands[0].name.clone()), "draw");
    r.say(&r.id, "/draw a cat");
    r.answered(&r.id, "Heard: $draw a cat");
    // It has no "/compact".
    let port = r.w.f.ctl.borrow().chat_port.clone().unwrap();
    assert_eq!(port.send(&r.id, ChatSend::Compact), Err(CHAT_CANNOT));
}

#[test]
fn a_codex_tab_that_closes_leaves_nothing_behind_also_in_a_start() {
    for wait in [0, 1, 20, 200] {
        let r = codex_room();
        r.say(&r.id, "wait");
        r.until("the start", |r| r.running() == 1);
        std::thread::sleep(Duration::from_millis(wait)); // sync-ok: test code
        let id = r.id.clone();
        r.w.f.ctl.borrow_mut().close_now(&id);
        r.until("its end", |r| r.running() == 0);
    }
}

#[test]
fn each_agent_is_looked_for_by_its_own_name() {
    let out = Outside {
        find: Arc::new(|_| Some("claude".into())),
        find_codex: Arc::new(|_| Some("codex".into())),
        ..Outside::real()
    };
    let finds = |codex| out.finds(codex, Path::new("home"));
    assert_eq!(finds(false), Some("claude".into()));
    assert_eq!(finds(true), Some("codex".into()));
}

#[test]
fn the_test_switch_can_open_codex() {
    let r = window_with_chats();
    {
        let mut c = r.w.f.ctl.borrow_mut();
        c.chat_tabs.test = true;
        c.chat_tabs.test_agent = AgentKind::Codex;
    }
    let id = r.w.second_tab();
    let c = r.w.f.ctl.borrow();
    assert_eq!(c.model().chat_of(&id).unwrap().agent, AgentKind::Codex);
}
