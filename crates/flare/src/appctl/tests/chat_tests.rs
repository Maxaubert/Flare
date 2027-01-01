//! A tab that is a chat (docs/surfaces/chat-page.md) in the real window controller, over fake shells.

use super::claude_sessions_tests::{SID, later, plain_shell, prompt, written};
use super::*;
use crate::agent_send::{CHAT_CANNOT, ChatPort, ChatSend};
use crate::claude_sessions::Pick;
use flare_tabs::restore::ChatTab;
use flare_term::handle::FixedLine;

/// One saved Claude chat in `C:\c`, with new tabs in chats or in terminals, restored.
fn chat_fx(new_tabs: &str) -> Fx {
    let lookup = FixedSessions::new(&[SESSION_A]);
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\c", Some(AgentKind::Claude))],
            saved_sessions: vec![Some(SESSION_A)],
            saved_chat: vec![0],
            lookup: lookup_of(&lookup),
            shells: Some(vec![resume_pwsh()]),
            plugin_dir: Some("C:\\plugin".into()),
            ..Opts::default()
        },
        |p| flare_settings::chat_prefs::set_new_tab_word(p, new_tabs),
    );
    f.start_restore_and_wait();
    f.wait_made("C:\\c");
    f
}

#[test]
fn a_saved_chat_comes_back_over_a_plain_shell_and_stays_a_chat() {
    let f = chat_fx("chat");
    let id = f.ids()[0].clone();
    let shell = &f.made_with("C:\\c")[0];
    assert!(
        env_of(shell, "FLARE_RESUME_ID").is_none(),
        "a second writer"
    );
    let line = shell.spec().args.last().cloned().unwrap_or_default();
    assert!(!line.contains("claude"), "{line}");
    // The shell has no agent: the sync leaves the chat's own agent and session alone.
    f.ctl.borrow_mut().sync_model_agents();
    let c = f.ctl.borrow();
    let chat = c.model().chat_of(&id).cloned().unwrap();
    assert_eq!(chat.agent, AgentKind::Claude);
    assert_eq!(chat.session.as_deref(), Some(SESSION_A));
    let saved = c.model().saved().tabs.remove(0);
    assert!(saved.chat);
    assert_eq!(saved.session.as_deref(), Some(SESSION_A));
}

#[test]
fn a_saved_chat_stays_one_after_a_restart_while_new_tabs_are_terminals() {
    let f = chat_fx("terminal");
    let id = f.ids()[0].clone();
    let chat = f.ctl.borrow().model().chat_of(&id).cloned();
    assert_eq!(chat.expect("a chat").session.as_deref(), Some(SESSION_A));
    let shell = &f.made_with("C:\\c")[0];
    assert!(
        env_of(shell, "FLARE_RESUME_ID").is_none(),
        "a second writer"
    );
    assert!(f.ctl.borrow().model().saved().tabs[0].chat);
}

/// A chat that keeps what it is handed, or refuses it.
#[derive(Default)]
struct FakeChat {
    got: RefCell<Vec<String>>,
    no: Cell<Option<&'static str>>,
}

impl ChatPort for FakeChat {
    fn send(&self, tab: &str, what: ChatSend<'_>) -> Result<(), &'static str> {
        if let Some(why) = self.no.get() {
            return Err(why);
        }
        let what = match what {
            ChatSend::Draft(t) => format!("draft {t}"),
            ChatSend::Message(t) => format!("message {t}"),
            ChatSend::Files(p) => format!("files {}", p.join("|")),
            ChatSend::Compact => "compact".to_string(),
            ChatSend::End { now } => format!("end {now}"),
            ChatSend::Start => "start".to_string(),
            ChatSend::Answer { id, answer, .. } => format!("answer {id} {}", answer.describe()),
        };
        self.got.borrow_mut().push(format!("{tab}: {what}"));
        Ok(())
    }
}

/// One Claude chat in `C:\a` in front, over a shell at its prompt.
fn chat_tab() -> (Fx, String) {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let id = plain_shell(&f, "C:\\a");
    let chat = ChatTab {
        agent: AgentKind::Claude,
        session: Some(SID.to_string()),
    };
    assert!(f.ctl.borrow_mut().set_tab_chat(&id, Some(chat)));
    f.pump();
    (f, id)
}

/// The same with the chat's own code there.
fn chat_tab_with_port() -> (Fx, String, Rc<FakeChat>) {
    let (f, id) = chat_tab();
    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    (f, id, port)
}

/// What the chat got since the last look, without its tab.
fn got(port: &FakeChat, id: &str) -> Vec<String> {
    let all = std::mem::take(&mut *port.got.borrow_mut());
    all.iter()
        .map(|s| {
            let what = s.strip_prefix(&format!("{id}: ")).expect("its own tab");
            what.to_string()
        })
        .collect()
}

/// The words of the note over the tab, which is then taken away.
fn said(f: &Fx) -> String {
    let words = f.h.comp.get_ask_note().to_string();
    f.h.comp.set_ask_note("".into());
    words
}

/// Lets every timer and every waiting Enter come due: the shell behind the chat still has not one byte.
fn nothing_typed(f: &Fx, what: &str) {
    for _ in 0..4 {
        later(f, 1_000);
    }
    assert_eq!(written(f, "C:\\a"), "", "{what}");
}

#[test]
fn the_session_rows_reach_the_chat_and_never_its_shell() {
    let (f, id) = chat_tab();
    for pick in [Pick::CompactTab, Pick::EndTab, Pick::StartTab] {
        f.ctl.borrow_mut().session_pick(&id, pick);
        assert_eq!(said(&f), CHAT_CANNOT, "{pick:?}");
    }
    for pick in [Pick::CompactAll, Pick::EndAll, Pick::StartAll] {
        f.ctl.borrow_mut().session_pick("", pick);
        assert_eq!(
            said(&f),
            "",
            "{pick:?}: a chat that takes nothing is left out"
        );
    }
    nothing_typed(&f, "with no chat to take it");

    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    for (pick, want) in [
        (Pick::CompactTab, "compact"),
        (Pick::EndTab, "end false"),
        (Pick::StartTab, "start"),
    ] {
        f.ctl.borrow_mut().session_pick(&id, pick);
        assert_eq!(got(&port, &id), [want]);
    }
    f.ctl.borrow_mut().session_pick("", Pick::CompactAll);
    f.ctl.borrow_mut().session_pick("", Pick::EndAll);
    assert_eq!(got(&port, &id), ["compact", "end false"]);
    // "Start sessions in all tabs" is for idle shells: the one behind a chat is none.
    f.ctl.borrow_mut().session_pick("", Pick::StartAll);
    assert!(got(&port, &id).is_empty());
    nothing_typed(&f, "with a chat that took it");
}

#[test]
fn start_session_never_starts_a_second_writer_behind_a_chat() {
    let (f, id) = chat_tab();
    let facts = f.ctl.borrow().claude_facts(&id);
    assert!(facts.chat && !facts.local);
    assert!(!facts.can_start_here() && !facts.can_end() && !facts.can_fork());
    assert!(crate::claude_sessions::start_targets(&[facts]).is_empty());
    // An account move neither waits there nor starts a shell that resumes the chat's session.
    f.ctl.borrow_mut().account_moves_switch("other");
    assert!(!f.ctl.borrow().account_moves.has(&id));
    f.ctl
        .borrow_mut()
        .account_respawn(&id, "C:\\a", Some(SID), &[]);
    f.pump();
    assert_eq!(f.made_with("C:\\a").len(), 1, "no new shell");
    // The session is open in this tab: whoever looks for it finds the chat.
    assert_eq!(f.ctl.borrow().hub().claude_session(&id), Some(SID));
    nothing_typed(&f, "starts");
}

#[test]
fn flares_own_lines_go_to_the_chat_whole_or_not_at_all() {
    let (f, id) = chat_tab();
    let pull = FixedLine::PullRequest {
        number: std::num::NonZeroU32::new(7).unwrap(),
        checks: true,
        conflict: false,
        review: false,
    };
    for line in [FixedLine::Continue, pull] {
        assert!(!f.ctl.borrow_mut().claude_say(&id, line));
        nothing_typed(&f, "a line");
    }
    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    for line in [FixedLine::Continue, pull] {
        assert!(f.ctl.borrow_mut().claude_say(&id, line));
        assert_eq!(got(&port, &id), [format!("message {}", line.text())]);
    }
    port.no.set(Some("Not now"));
    assert!(!f.ctl.borrow_mut().claude_say(&id, FixedLine::Continue));
    assert!(f.ctl.borrow().claude_run.line_tabs().is_empty());
    nothing_typed(&f, "lines the chat took");
}

#[test]
fn remote_control_has_no_row_and_no_job_in_a_chat() {
    let (f, id, port) = chat_tab_with_port();
    let all = f.ctl.borrow().claude_all_facts();
    assert!(crate::claude_sessions::rc_listed(&all).is_empty());
    let path = crate::claude_sessions::RcPick::Tab(id.clone()).path();
    f.ctl.borrow_mut().rc_picked(&path, vec![id.clone()]);
    assert!(!f.ctl.borrow().rc_running(&id));
    assert!(got(&port, &id).is_empty());
    nothing_typed(&f, "Remote Control");
}

#[test]
fn ask_agent_and_an_arrow_go_to_the_chats_message_box() {
    let (f, id) = chat_tab();
    f.ctl.borrow_mut().ask_about_grid(&id, "words");
    assert_eq!(said(&f), CHAT_CANNOT);
    f.ctl.borrow_mut().arrow_drawn(&id, "an arrow");
    assert_eq!(said(&f), CHAT_CANNOT);
    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    f.ctl.borrow_mut().ask_about_grid(&id, "words");
    f.ctl.borrow_mut().arrow_drawn(&id, "an arrow");
    let sent = got(&port, &id);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].starts_with("draft ") && sent[0].contains("words"));
    assert_eq!(sent[1], "draft an arrow");
    assert_eq!(said(&f), "");
    nothing_typed(&f, "asks");
}

#[test]
fn picked_and_dropped_files_go_to_the_chat() {
    let (f, id) = chat_tab();
    let file = PathBuf::from("C:\\pick.txt");
    let picks = Rc::new(Cell::new(0));
    let seen = Rc::clone(&picks);
    f.ctl
        .borrow_mut()
        .set_pick_attach(Rc::new(move |_, _, _| seen.set(seen.get() + 1)));
    let give = |f: &Fx| {
        f.ctl
            .borrow_mut()
            .attach(&id, flare_win::pick::PickWhat::Files);
        f.ctl
            .borrow_mut()
            .attached(&id, std::slice::from_ref(&file));
        f.ctl
            .borrow_mut()
            .on_dropped_path(file.clone(), (500.0, 300.0));
    };
    give(&f);
    assert_eq!(said(&f), CHAT_CANNOT);
    assert_eq!(picks.get(), 0, "the picker stays closed");
    nothing_typed(&f, "files with no chat to take them");
    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    give(&f);
    assert_eq!(picks.get(), 1);
    assert_eq!(
        got(&port, &id),
        ["files C:\\pick.txt", "files C:\\pick.txt"]
    );
    nothing_typed(&f, "files");
}

#[test]
fn dictated_words_go_to_the_chat_and_a_send_by_name_never_picks_it() {
    use crate::dictation_ctl::{PasteOutcome, window_host};
    let (f, id) = chat_tab();
    let host = window_host(&f.ctl, &f.h.comp);
    assert_eq!(host.front_session().as_deref(), Some(id.as_str()));
    assert_eq!(host.paste(&id, "one "), PasteOutcome::Refused(CHAT_CANNOT));
    assert!(host.send_tabs().is_empty());
    // A checked send's bytes, also of words held since before the tab was a chat.
    assert!(!host.write_tab(&id, "\x1b[200~two\x1b[201~", false));
    assert!(!host.write_tab(&id, "\r", true));
    let port = Rc::new(FakeChat::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    assert_eq!(host.paste(&id, "one "), PasteOutcome::Done);
    assert!(!host.write_tab(&id, "\r", false));
    assert_eq!(got(&port, &id), ["draft one "]);
    nothing_typed(&f, "dictation");
}

#[test]
fn the_window_s_own_keys_do_not_reach_the_shell_behind_a_chat() {
    let (f, id) = chat_tab();
    let h = f.ctl.borrow().handle_of(&id).unwrap();
    assert!(h.typing_held());
    h.send_text("x");
    h.paste("x");
    nothing_typed(&f, "the handle");
    // A terminal again: it is typed in as before.
    assert!(f.ctl.borrow_mut().set_tab_chat(&id, None));
    h.send_text("x");
    f.pump_until("the key", |f| written(f, "C:\\a") == "x");
    assert!(f.ctl.borrow().claude_facts(&id).local);
}

#[test]
fn the_shell_behind_a_restored_chat_takes_no_typing() {
    let f = chat_fx("chat");
    let id = f.ids()[0].clone();
    assert!(f.ctl.borrow().handle_of(&id).unwrap().typing_held());
    assert!(f.agent_here(&id), "the chat's agent is on the tab");
}

#[test]
fn a_look_under_the_shell_and_a_question_hook_leave_a_chat_alone() {
    let (f, id) = chat_tab();
    f.ctl.borrow().hub.queue_poll_answer(&id, false, None);
    f.ctl.borrow_mut().host_wake();
    prompt(&f, "C:\\a");
    f.say("C:\\a", "\x1b]777;flare-agent;state=question\x07");
    let q = crate::pending_question::HookQuestion::from_params(
        &serde_json::json!({"kind": "permission", "tool": "Bash", "detail": "ls"}),
    )
    .unwrap();
    f.ctl.borrow_mut().hub_mut().on_hook_question(&id, q);
    later(&f, 1_000);
    assert!(f.agent_here(&id));
    assert!(!f.ctl.borrow().hub().question_up(&id));
    assert_eq!(f.ctl.borrow().hub().claude_session(&id), Some(SID));
}

/// Ctrl+Shift+T: a closed chat is a chat again with its own session, over a plain shell. One whose session another tab
/// has since starts with nothing. What new tabs open in says nothing about it.
#[test]
fn a_closed_chat_comes_back_as_a_chat_with_one_writer() {
    const THREAD: &str = "1f8fad5b-d9cb-469f-a165-70867728950e";
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let id = f.ids()[0].clone();
    f.wait_made("C:\\a");
    let chat = ChatTab {
        agent: AgentKind::Codex,
        session: Some(THREAD.to_string()),
    };
    assert!(f.ctl.borrow_mut().set_tab_chat(&id, Some(chat.clone())));
    f.ctl.borrow_mut().close_now(&id);
    assert_eq!(f.ctl.borrow().closed_tabs()[0].chat.as_ref(), Some(&chat));
    let again = |f: &Fx, n: usize| {
        f.ctl.borrow_mut().reopen_closed_tab();
        f.pump_until("the shell", |f| f.made_with("C:\\a").len() == n);
        let line = f.made_with("C:\\a")[n - 1].spec().args.join(" ");
        assert!(!line.contains("codex"), "a second writer: {line}");
        f.ids()[0].clone()
    };
    let back = again(&f, 2);
    assert_eq!(f.ctl.borrow().model().chat_of(&back), Some(&chat));
    assert!(f.ctl.borrow().handle_of(&back).unwrap().typing_held());
    // Another tab has the thread now.
    f.ctl.borrow_mut().close_now(&back);
    let other = f.ids()[0].clone();
    assert!(f.ctl.borrow_mut().set_tab_chat(&other, Some(chat)));
    let back = again(&f, 3);
    let blank = f.ctl.borrow().model().chat_of(&back).cloned().unwrap();
    assert_eq!(blank.session, None);
    // One open beside the setting that was picked last.
    flare_settings::chat_prefs::set_new_tab_word(&f.prefs, "terminal");
    f.ctl.borrow_mut().on_msg(UiMsg::PrefsChanged);
    assert!(f.ctl.borrow().model().chat_of(&back).is_some());
}
