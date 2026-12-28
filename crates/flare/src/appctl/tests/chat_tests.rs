//! A tab that is a chat (docs/surfaces/chat-page.md) in the real window controller, over fake shells.

use super::*;

/// One saved Claude chat in `C:\c`, with the "Chat" setting on or off, restored.
fn chat_fx(on: bool) -> Fx {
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
        |p| flare_settings::chat_prefs::set_chat_on(p, on),
    );
    f.start_restore_and_wait();
    f.wait_made("C:\\c");
    f
}

#[test]
fn a_saved_chat_comes_back_over_a_plain_shell_and_stays_a_chat() {
    let f = chat_fx(true);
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
fn with_the_setting_off_a_saved_chat_is_a_terminal_that_resumes() {
    let f = chat_fx(false);
    let id = f.ids()[0].clone();
    assert!(f.ctl.borrow().model().chat_of(&id).is_none());
    let shell = &f.made_with("C:\\c")[0];
    assert_eq!(env_of(shell, "FLARE_RESUME_ID").as_deref(), Some(SESSION_A));
    assert!(!f.ctl.borrow().model().saved().tabs[0].chat);
}
