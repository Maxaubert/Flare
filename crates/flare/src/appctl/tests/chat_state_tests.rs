//! What the rest of the window knows of a chat: its mark, its notifications, its context, its limit and its account. The
//! agent is the stand-in of `chat_run_tests`.

use std::sync::atomic::AtomicI64;

use flare_chat::chat::{Item, State};
use flare_settings::agent_prefs::{set_notify_ask_on, set_notify_done_on, set_notify_limit_on};
use serde_json::json;

use super::auto_msg_tests::{RESET, T0, WORDS, go_to, switch, usage, wall};
use super::chat_run_tests::{Room, room, window_with_chats};
use super::claude_sessions_tests::with_accounts;
use super::live_switch_tests::with_accounts_live;
use super::*;
use crate::auto_msg::AFTER_RESET_S;
use crate::chat_ctl::Step;

const LIMIT: Option<&str> = Some("rate_limit");
const OTHER: &str = "3fa9c2d1";

impl Room {
    fn word(&self, tab: &str) -> &'static str {
        self.w
            .f
            .ctl
            .borrow()
            .hub
            .listed_state(tab)
            .expect("a tab")
            .0
    }

    fn becomes(&self, tab: &str, word: &str) {
        self.until(word, |r| r.word(tab) == word);
    }

    pub(super) fn tip(&self, tab: &str) -> String {
        let i = self.w.f.ids().iter().position(|t| t == tab).unwrap();
        self.w.f.row(i).tip.to_string()
    }

    /// How many messages of these words the chat has.
    pub(super) fn sent(&self, tab: &str, words: &str) -> usize {
        let is = |i: &&Item| matches!(i, Item::Mine { text, .. } if text == words);
        self.chat(tab, |c| c.items.iter().filter(is).count())
    }

    pub(super) fn notes(&self, tab: &str) -> Vec<String> {
        self.chat(tab, |c| {
            let all = c.items.iter().filter_map(|i| match i {
                Item::Note(n) => Some(n.clone()),
                _ => None,
            });
            all.collect()
        })
    }

    pub(super) fn limited(&self, tab: &str) {
        self.until("the limit", |r| {
            r.w.f.ctl.borrow().hub.failed_kind(tab) == LIMIT
        });
    }
}

type Toasts = Rc<RefCell<Vec<(String, String, String)>>>;

fn toasts(r: &Room) -> Toasts {
    let got = Toasts::default();
    let keep = got.clone();
    let mut c = r.w.f.ctl.borrow_mut();
    c.set_toast_sink(Rc::new(move |t: &flare_surfaces::notify::Toast| {
        let one = (t.tab.clone(), t.title.clone(), t.body.clone());
        keep.borrow_mut().push(one);
    }));
    got
}

#[test]
fn a_chat_behind_shows_its_work_its_question_and_its_end_and_tells_each_once() {
    let r = room();
    let first = r.w.id.clone();
    for set in [set_notify_ask_on, set_notify_done_on, set_notify_limit_on] {
        set(&r.w.f.prefs, true);
    }
    let got = toasts(&r);
    r.say(&r.id, "wait");
    r.becomes(&r.id, "working");
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.becomes(&r.id, "idle");
    r.w.bring(&first);
    assert!(got.borrow().is_empty());

    r.say(&r.id, "which");
    r.becomes(&r.id, "question");
    r.later(1_000);
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
    assert!(got.borrow()[0].2.contains("Which?"));
    assert!(r.tip(&r.id).contains("Which?"), "{}", r.tip(&r.id));
    // What the hooks of the same agent say of it adds nothing.
    let hook = crate::pending_question::HookQuestion::Permission {
        tool: "Bash".into(),
        detail: None,
    };
    r.w.f.ctl.borrow_mut().hub.on_hook_question(&r.id, hook);
    r.later(5_000);
    assert_eq!(got.borrow().len(), 1);
    let q = r.asked(&r.id);
    r.page(&json!({"t": "answers", "chat": r.id, "id": q, "answers": [["Red"]]}));
    r.becomes(&r.id, "finished");
    // An end is told once it stood for three seconds.
    r.later(4_000);
    let ends = |id: &str| got.borrow().iter().filter(|t| t.0 == id).count();
    assert_eq!(ends(&r.id), 2, "{:?}", got.borrow());
    // Looked at, the mark goes.
    r.w.bring(&r.id);
    assert_eq!(r.word(&r.id), "idle");

    // A stop is the person's own.
    r.say(&r.id, "wait");
    r.becomes(&r.id, "working");
    r.w.bring(&first);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.becomes(&r.id, "idle");
    r.later(4_000);
    assert_eq!(ends(&r.id), 2);

    // The look at the processes finds no agent under the shell.
    r.say(&r.id, "wait");
    r.becomes(&r.id, "working");
    r.w.f.ctl.borrow().hub.queue_poll_answer(&r.id, false, None);
    r.w.f.ctl.borrow_mut().host_wake();
    assert_eq!(r.word(&r.id), "working");
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.becomes(&r.id, "idle");

    r.say(&r.id, "die");
    r.becomes(&r.id, "failed");
    r.say(&r.id, "limit");
    r.limited(&r.id);
    r.later(4_000);
    assert_eq!(ends(&r.id), 3, "{:?}", got.borrow());
    r.w.shells_heard_nothing();
}

#[test]
fn a_chat_at_work_keeps_the_pc_awake_and_what_it_left_behind_does_not() {
    use flare_settings::agent_prefs::set_keep_awake_on;
    let r = room();
    let awake = flare_win::keep_awake::FakeAwake::new();
    r.w.f
        .ctl
        .borrow_mut()
        .set_keep_awake(Arc::new(awake.clone()));
    set_keep_awake_on(&r.w.f.prefs, true);
    r.w.turn();
    r.say(&r.id, "wait");
    r.becomes(&r.id, "working");
    assert_eq!(awake.held(), 1);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.becomes(&r.id, "idle");
    r.later(61_000);
    assert_eq!(awake.held(), 0);
    r.say(&r.id, "behind");
    r.until("its turn's end", |r| {
        r.chat(&r.id, |c| c.items.len() == 4 && c.state() == State::Idle)
    });
    r.later(61_000);
    assert_eq!((awake.held(), r.step(&r.id)), (0, Step::On));
}

#[test]
fn the_context_and_the_model_come_from_the_chat_and_no_status_line_changes_them() {
    let r = room();
    r.say(&r.id, "used");
    let about = |r: &Room| {
        let c = r.w.f.ctl.borrow();
        let about = c.usage.about_of(&r.id).cloned().unwrap_or_default();
        (c.usage.context_of(&r.id), about.model, about.effort)
    };
    r.until("the numbers", |r| about(r).0 == Some(42));
    let says = json!({"context": 7.0, "model": "Other", "effort": "high"});
    super::claude_sessions_tests::usage_report(&r.w.f, &r.id, says);
    assert_eq!(
        about(&r),
        (Some(42), Some("Opus 5.6".into()), Some("high".into()))
    );
    let hint = |r: &Room| {
        let c = r.w.f.ctl.borrow();
        let f = c.claude_facts(&r.id);
        let rows = crate::claude_sessions::tab_rows(Some(&f), false, None, 0);
        rows[1].0.hint.to_string()
    };
    assert_eq!(hint(&r), "42%");
    // Another session starts with none.
    r.say(&r.id, "clear");
    r.until("the new session", |r| about(r).0.is_none());
}

/// Also in the chat that the person looks at. Three in a row, then Flare waits for the person.
#[test]
fn a_chat_at_its_limit_says_when_it_resets_and_goes_on_after_it_three_times() {
    let r = room();
    let f = &r.w.f;
    let at = wall(f);
    switch(f, true);
    r.say(&r.id, "limit");
    r.limited(&r.id);
    assert_eq!(r.word(&r.id), "idle", "no mark on what the person looks at");
    assert!(r.notes(&r.id).is_empty(), "not known yet");
    let mut reset = RESET;
    for n in 1..=3 {
        usage(f, at.get() + 10, 100.0, reset);
        r.w.turn();
        assert_eq!(r.notes(&r.id).len(), n, "{:?}", r.notes(&r.id));
        assert!(r.notes(&r.id)[n - 1].starts_with("The usage limit resets at "));
        assert!(r.tip(&r.id).contains("Continues at"), "{}", r.tip(&r.id));
        go_to(f, &at, reset);
        usage(f, reset + 5, 2.0, reset + 18_000);
        r.w.turn();
        assert_eq!(r.sent(&r.id, WORDS), n - 1, "not at once");
        go_to(f, &at, reset + AFTER_RESET_S);
        r.until("Continue", |r| r.sent(&r.id, WORDS) == n);
        r.until("the next stop", |r| {
            r.chat(&r.id, |c| c.state() == State::Idle)
        });
        r.limited(&r.id);
        reset = at.get() + 3_600;
    }
    assert!(at.get() > T0);
    usage(f, at.get() + 10, 100.0, reset);
    go_to(f, &at, reset);
    usage(f, reset + 5, 2.0, reset + 18_000);
    go_to(f, &at, reset + AFTER_RESET_S);
    r.later(60_000);
    assert_eq!(r.sent(&r.id, WORDS), 3);
    assert!(r.tip(&r.id).contains("paused after 3"), "{}", r.tip(&r.id));
    // The person's own message ends the pause.
    r.say(&r.id, "again");
    r.until("the stop", |r| r.chat(&r.id, |c| c.state() == State::Idle));
    r.later(100);
    assert!(!r.tip(&r.id).contains("paused"), "{}", r.tip(&r.id));
    r.w.shells_heard_nothing();
}

// ---- the account ------------------------------------------------------------------------------------------------------

fn pick_account(r: &Room) {
    r.w.f.ctl.borrow_mut().quick_account_picked(OTHER);
    r.until("the account", |r| {
        let hub = r.w.f.ctl.borrow().accounts_hub().unwrap();
        hub.borrow().store().active_id("claude") == OTHER
    });
}

pub(super) fn account_room(live: bool) -> Room {
    account_room_at(live).0
}

/// The same, with the clock of the accounts (`live` only).
pub(super) fn account_room_at(live: bool) -> (Room, Arc<AtomicI64>) {
    let mut r = window_with_chats();
    let clock = Arc::new(AtomicI64::new(1_000_000));
    if live {
        with_accounts_live(&r.w.f, false, Some(clock.clone()));
    } else {
        with_accounts(&r.w.f);
    }
    r.id = r.chat_in(r.dir.path());
    r.w.page_ready();
    (r, clock)
}

/// A chat whose account has a folder of its own cannot follow by itself: it ends once it rests, and the next message goes
/// on in the same session under the new account. In the middle of a turn nothing ends.
#[test]
fn a_chat_with_a_folder_of_its_own_goes_on_under_the_new_account_once_it_rests() {
    let r = account_room(false);
    r.say(&r.id, "account");
    r.answered(&r.id, "account ");
    r.say(&r.id, "wait");
    r.becomes(&r.id, "working");
    pick_account(&r);
    r.later(1_000);
    assert_eq!((r.step(&r.id), r.starts().len()), (Step::On, 1), "it works");
    let folder = r.dir.path().to_str().unwrap().to_string();
    assert_eq!(r.w.f.made_with(&folder).len(), 1);
    r.page(&json!({"t": "stop", "chat": r.id}));
    r.until("its end", |r| r.step(&r.id) == Step::Off);
    r.until("the new shell", |r| r.w.f.made_with(&folder).len() == 2);
    let shell = &r.w.f.made_with(&folder)[1];
    let resumes = super::claude_sessions_tests::env_var(shell, "FLARE_RESUME_ID");
    assert_eq!(resumes, None, "no second writer");
    let accounts = r.w.f.ctl.borrow().model().accounts_of(&r.id).to_vec();
    assert_eq!(accounts, [("claude".to_string(), OTHER.to_string())]);
    assert!(r.w.f.ctl.borrow().handle_of(&r.id).unwrap().typing_held());
    r.say(&r.id, "account");
    r.answered(&r.id, &format!("account {OTHER}"));
    let starts = r.starts();
    assert_eq!(starts.len(), 2);
    let session =
        r.w.f
            .ctl
            .borrow()
            .model()
            .chat_of(&r.id)
            .unwrap()
            .session
            .clone();
    let resume = format!("--resume {}", session.unwrap());
    assert!(starts[1].contains(&resume) && starts[1].contains("--allow-account-switch"));
    r.w.shells_heard_nothing();
}

/// A message while the old process ends is for the one under the new account.
#[test]
fn a_message_in_the_middle_of_an_account_switch_has_the_new_account() {
    let r = account_room(false);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    pick_account(&r);
    // The account may still be made ready: until then the old process goes on.
    r.until("its end", |r| r.step(&r.id) != Step::On);
    r.say(&r.id, "account");
    r.answered(&r.id, &format!("account {OTHER}"));
    assert_eq!(r.starts().len(), 2);
    assert!(r.said(&r.id, "unsent").is_empty());
}

/// A chat that reads the live login follows with its next message, as a terminal does (rule 1734).
#[test]
fn a_chat_that_reads_the_live_login_keeps_its_process_at_a_switch() {
    let r = account_room(true);
    r.say(&r.id, "hello");
    r.answered(&r.id, "Hello there");
    pick_account(&r);
    r.later(1_000);
    r.say(&r.id, "account");
    r.answered(&r.id, "account ");
    assert_eq!((r.starts().len(), r.step(&r.id)), (1, Step::On));
}

/// Rule 1733 with a chat, also the one in front: its limit switches the account when that is on.
#[test]
fn a_chats_limit_switches_the_account_by_itself() {
    let (r, clock) = account_room_at(true);
    flare_settings::agent_prefs::set_auto_switch_on(&r.w.f.prefs, true);
    r.say(&r.id, "limit");
    r.limited(&r.id);
    r.w.f.ctl.borrow_mut().claude_step();
    // No reading of the usage came to judge it.
    clock.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
    r.until("the switch", |r| {
        r.w.f.ctl.borrow_mut().claude_step();
        let hub = r.w.f.ctl.borrow().accounts_hub().unwrap();
        hub.borrow().store().active_id("claude") == OTHER
    });
}
