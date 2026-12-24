//! Rule 1827 through the real controller: `open.claude` opens a normal Claude tab whose shell gets the first message once,
//! in front or behind, and saves nothing of the message.

use super::*;
use crate::ctl_app::CtlOp;
use flare_shells::first::FirstStart;

const WORDS: &str = "look at \"it\" & say $(hi)";

fn fx() -> Fx {
    let lookup = FixedSessions::new(&[SESSION_B]);
    fx_with(Opts {
        saved: vec![("C:\\a", None), ("C:\\b", None)],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    })
}

fn op(front: bool) -> CtlOp {
    CtlOp::OpenClaude {
        folder: "C:\\n".into(),
        first: FirstStart::new("C:\\n", true, Some(WORDS)).unwrap(),
        shell: "pwsh".into(),
        front,
        caller: None,
        claim: Arc::default(),
    }
}

fn ask(f: &Fx, front: bool) -> Result<String, flare_ctl::CtlError> {
    let v = f.ctl.borrow_mut().ctl_op(op(front))?;
    Ok(v["tab"].as_str().expect("the tab").to_string())
}

#[test]
fn it_waits_for_the_saved_tabs_then_joins_them_in_front_with_its_message() {
    let f = fx();
    assert_eq!(ask(&f, true).unwrap_err().code, flare_ctl::code::BUSY);
    assert_eq!(f.cwds(), ["C:\\a", "C:\\b"], "nothing opened yet");
    f.start_restore_and_wait();
    // The account in use reaches it as any new tab (rule 1535).
    let account = ("CLAUDE_CONFIG_DIR".to_string(), "C:\\acc".to_string());
    f.ctl
        .borrow()
        .deps
        .host
        .set_account_env(vec![account.clone()]);
    let id = ask(&f, true).unwrap();
    assert_eq!(f.cwds(), ["C:\\a", "C:\\b", "C:\\n"]);
    assert_eq!(f.ctl.borrow().front_id().as_deref(), Some(id.as_str()));
    f.wait_made("C:\\n");
    let made = &f.made_with("C:\\n")[0];
    assert_eq!(env_of(made, &account.0), Some(account.1));
    let line = made.spec().args.join(" ");
    assert!(!line.contains("say"), "{line}");
    let sent = env_of(made, "FLARE_FIRST_MESSAGE").expect("the message");
    assert!(sent.contains("$(hi)"), "{sent}");
    assert!(env_of(made, "FLARE_RESUME_ID").is_none());
}

/// A normal Claude tab: its icon, `new` until its hooks name the session, then that id. Nothing saved holds the message,
/// and a second start of the tab (an account move, a restart) carries none.
#[test]
fn it_is_saved_as_any_claude_tab_and_the_message_is_sent_once() {
    let f = fx();
    f.start_restore_and_wait();
    let id = ask(&f, true).unwrap();
    f.wait_made("C:\\n");
    let session = |f: &Fx| f.ctl.borrow().model().session(&id).map(str::to_string);
    assert_eq!(
        f.ctl.borrow().model().agent_kind(&id),
        Some(AgentKind::Claude)
    );
    assert_eq!(session(&f).as_deref(), Some("new"));
    f.say("C:\\n", TITLE_IDLE);
    f.say("C:\\n", &osc_session(SID_A));
    f.tick_until("the named session saved", |f| {
        session(f).as_deref() == Some(SID_A)
    });
    let saved = f.ctl.borrow().model().saved();
    assert!(!format!("{saved:?}").contains("look at"), "{saved:?}");

    let again = f
        .ctl
        .borrow_mut()
        .deps
        .host
        .respawn_with(&id, "C:\\n", Some(SID_A), Vec::new());
    assert!(again);
    f.pump_until("the second shell", |f| f.made_with("C:\\n").len() == 2);
    let made = &f.made_with("C:\\n")[1];
    assert!(env_of(made, "FLARE_FIRST_MESSAGE").is_none());
    assert_eq!(env_of(made, "FLARE_RESUME_ID").as_deref(), Some(SID_A));
}

/// Rule 301: a Flare that was started hidden shows itself for a tab asked for in front, and for no other: a window that
/// shows is not raised, and an agent's tab behind brings nothing up.
#[test]
fn a_flare_started_hidden_shows_itself_for_a_tab_in_front_only() {
    for (hidden, front, raised) in [(true, true, 1), (true, false, 0), (false, true, 0)] {
        let f = fx();
        f.start_restore_and_wait();
        f.ctl
            .borrow_mut()
            .set_device_gate(Arc::default(), Rc::new(Cell::new(hidden)));
        ask(&f, front).unwrap();
        assert_eq!(
            f.log.borrow().raised,
            raised,
            "hidden {hidden}, front {front}"
        );
    }
}

/// The worker that asked has given up (and may ask again): the late ask opens nothing, so no message is sent twice.
#[test]
fn an_ask_its_caller_gave_up_on_opens_nothing() {
    let f = fx();
    f.start_restore_and_wait();
    let mut late = op(true);
    if let CtlOp::OpenClaude { claim, .. } = &mut late {
        claim.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let e = f.ctl.borrow_mut().ctl_op(late).unwrap_err();
    assert_eq!(e.code, flare_ctl::code::TIMEOUT);
    assert_eq!(f.cwds(), ["C:\\a", "C:\\b"]);
}

/// Asked for inside a tab it opens behind: what the person types goes on reaching the tab in front.
#[test]
fn asked_for_inside_a_tab_it_opens_behind_the_front_one() {
    let f = fx();
    f.start_restore_and_wait();
    let front = f.ctl.borrow().front_id();
    let id = ask(&f, false).unwrap();
    f.wait_made("C:\\n");
    assert_eq!(f.ctl.borrow().front_id(), front);
    assert_ne!(front.as_deref(), Some(id.as_str()));
    f.key(KeyEvent::new("x", "KeyX").text("x"));
    f.pump();
    assert!(f.made_with("C:\\n")[0].written().is_empty());
}
