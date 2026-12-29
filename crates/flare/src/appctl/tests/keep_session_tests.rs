//! A tab's Claude, Codex or agy that ended with no sign of the person keeps its place in `tabs.json` for a while, so the
//! end of the computer's session never loses it (Windows ends the console programs seconds before it tells Flare).

use super::claude_sessions_tests::*;
use super::*;
use flare_agent::kinds::DetectedAgent;

/// Past the time in which a key counts as the end of an agent.
const LONG_AGO: u64 = 60_000;
/// Past the time an agent that left is remembered.
const FORGOTTEN: u64 = 125_000;

type Saved = (Option<AgentKind>, Option<String>);

fn hooks_fx() -> Fx {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f
}

/// What `tabs.json` on the disk says of the tab in `cwd`.
fn on_disk(f: &Fx, cwd: &str) -> Option<Saved> {
    let raw = std::fs::read_to_string(f.dir.path().join("tabs.json")).ok()?; // sync-ok: test code only
    let tabs = flare_tabs::restore::parse_tabs(&raw).tabs;
    let t = tabs.into_iter().find(|t| t.cwd == cwd)?;
    Some((t.agent, t.session))
}

fn claude(session: &str) -> Saved {
    (Some(AgentKind::Claude), Some(session.to_string()))
}

/// The person typed `text` in the tab of `cwd`.
fn types(f: &Fx, cwd: &str, text: &str) {
    let id = id_of(f, cwd);
    f.ctl.borrow().handle_of(&id).unwrap().send_text(text);
    let n = f.ctl.borrow().hub.typed_count(&id);
    // Typing wakes nobody: the program's echo does.
    f.say(cwd, " ");
    f.pump_until("the typing", |f| f.ctl.borrow().hub.typed_count(&id) > n);
}

/// The prompt hook of a turn in `session`, then its end.
fn turn(f: &Fx, cwd: &str, session: &str) {
    let id = id_of(f, cwd);
    f.say(
        cwd,
        &format!("\x1b]777;flare-agent;state=working;session={session}\x07"),
    );
    f.pump_until("the turn", |f| {
        f.ctl.borrow().hub.claude_session(&id) == Some(session)
    });
    rests(f, cwd);
}

/// A tab in which the person started Claude by hand, sent a prompt and saw it answered a while ago; saved.
fn used_claude(f: &Fx, cwd: &str) -> String {
    f.open_tabs(&[cwd]);
    started_by_hand(f, cwd)
}

fn started_by_hand(f: &Fx, cwd: &str) -> String {
    types(f, cwd, "claude\r");
    let id = f.claude_in(cwd);
    f.ctl
        .borrow()
        .hub
        .queue_poll_answer(&id, true, Some(DetectedAgent::Claude));
    f.ctl.borrow_mut().host_wake();
    types(f, cwd, "hello\r");
    turn(f, cwd, SID);
    later(f, LONG_AGO);
    f.pump_until("the session saved", |f| {
        on_disk(f, cwd) == Some(claude(SID))
    });
    id
}

/// The poll no longer finds the agent; then its title goes.
fn killed(f: &Fx, id: &str, cwd: &str) {
    f.agent_exits(id);
    f.say(cwd, "\x1b]0;\x07");
    f.pump_until("the agent gone", |f| !f.agent_here(id));
}

/// The log of 2026-12-29: Windows ends Claude in a tab, the tabs are saved, then the shells end and the hold comes.
#[test]
fn a_claude_the_session_end_took_first_comes_back() {
    let f = hooks_fx();
    f.open_tabs(&["C:\\z"]);
    let a = used_claude(&f, "C:\\a");
    killed(&f, &a, "C:\\a");
    settle(&f);
    assert_eq!(
        on_disk(&f, "C:\\a"),
        Some(claude(SID)),
        "saved between the end and the hold"
    );
    let dbg = flare_win::session_end::DBG_TERMINATE_PROCESS;
    f.made_with("C:\\z")[0].exit(dbg);
    f.pump_until("the hold", |f| f.ctl.borrow().session_hold);
    f.made_with("C:\\a")[0].exit(dbg);
    settle(&f);
    assert_eq!(on_disk(&f, "C:\\a"), Some(claude(SID)));
    // A quit that still comes writes the same.
    f.ctl.borrow_mut().finish();
    assert_eq!(on_disk(&f, "C:\\a"), Some(claude(SID)));
}

/// A prompt sent just before the restart is no end: its turn began.
#[test]
fn a_prompt_sent_just_before_is_no_end() {
    let f = hooks_fx();
    let a = used_claude(&f, "C:\\a");
    types(&f, "C:\\a", "one more\r");
    turn(&f, "C:\\a", SID);
    // Nor is a draft, or an arrow key.
    types(&f, "C:\\a", "half a thou");
    types(&f, "C:\\a", "\x1b[A");
    killed(&f, &a, "C:\\a");
    settle(&f);
    assert_eq!(on_disk(&f, "C:\\a"), Some(claude(SID)));
}

/// A tool's report that was on its way when the person ended Claude does not make the end look like none; one that comes
/// later (a question was answered with that key) does.
#[test]
fn a_late_report_does_not_hide_the_persons_end() {
    for (key, wait, kept) in [
        ("\x03", 0, false),
        ("/exit\r", 0, false),
        ("\r", 3_000, true),
    ] {
        let f = hooks_fx();
        let a = used_claude(&f, "C:\\a");
        types(&f, "C:\\a", key);
        later(&f, wait);
        working(&f, "C:\\a");
        killed(&f, &a, "C:\\a");
        settle(&f);
        let want = if kept { claude(SID) } else { (None, None) };
        assert_eq!(on_disk(&f, "C:\\a"), Some(want), "{key:?}");
    }
}

/// What the person ended stays ended, also when the poll says so 20 s later and the session ends right after.
#[test]
fn what_the_person_ended_stays_ended() {
    for key in ["/exit\r", "\x03", "\x04"] {
        let f = hooks_fx();
        f.open_tabs(&["C:\\z"]);
        let a = used_claude(&f, "C:\\a");
        types(&f, "C:\\a", key);
        later(&f, 20_000);
        killed(&f, &a, "C:\\a");
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some((None, None)), "{key:?}");
        f.made_with("C:\\z")[0].exit(flare_win::session_end::DBG_TERMINATE_PROCESS);
        f.pump_until("the hold", |f| f.ctl.borrow().session_hold);
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some((None, None)), "{key:?}");
    }
}

/// Another app refused the shutdown: the agent that left is forgotten after a while, and the tabs are saved again,
/// although a shell had ended with it. While the session is ending nothing is forgotten.
#[test]
fn a_cancelled_shutdown_leaves_nothing_false() {
    let f = hooks_fx();
    f.open_tabs(&["C:\\z"]);
    let b = used_claude(&f, "C:\\b");
    f.ctl.borrow_mut().session_ending = || true;
    f.made_with("C:\\z")[0].exit(flare_win::session_end::DBG_TERMINATE_PROCESS);
    f.pump_until("the hold", |f| f.ctl.borrow().session_hold);
    killed(&f, &b, "C:\\b");
    later(&f, FORGOTTEN);
    later(&f, FORGOTTEN);
    assert_eq!(
        f.ctl.borrow().model().saved().tabs[1].session.as_deref(),
        Some(SID),
        "still ending"
    );
    f.ctl.borrow_mut().session_ending = || false;
    later(&f, FORGOTTEN);
    f.pump_until("the end forgotten", |f| {
        on_disk(f, "C:\\b") == Some((None, None))
    });
    f.open_tabs(&["C:\\new"]);
    f.pump_until("later changes saved", |f| on_disk(f, "C:\\new").is_some());
    assert_eq!(f.rows(), 3, "no tab closed");
}

/// Codex and agy keep their place the same way.
#[test]
fn codex_and_agy_come_back_too() {
    for (kind, seen) in [
        (AgentKind::Codex, DetectedAgent::Codex),
        (AgentKind::Agy, DetectedAgent::Agy),
    ] {
        let f = hooks_fx();
        f.open_tabs(&["C:\\a"]);
        let a = id_of(&f, "C:\\a");
        types(&f, "C:\\a", "agent\r");
        f.ctl.borrow().hub.queue_poll_answer(&a, true, Some(seen));
        f.ctl.borrow_mut().host_wake();
        later(&f, LONG_AGO);
        f.agent_exits(&a);
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some((Some(kind), None)));
        later(&f, FORGOTTEN);
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some((None, None)), "but not for long");
    }
}

/// One conversation is one tab's: another tab that is in it takes it from the tab its Claude left.
#[test]
fn a_session_another_tab_is_in_is_not_kept() {
    let f = hooks_fx();
    let a = used_claude(&f, "C:\\a");
    killed(&f, &a, "C:\\a");
    used_claude(&f, "C:\\b");
    settle(&f);
    assert_eq!(on_disk(&f, "C:\\a"), Some((None, None)));
    // Also the other way round: both were in it when one ended.
    let b = id_of(&f, "C:\\b");
    started_by_hand(&f, "C:\\a");
    killed(&f, &b, "C:\\b");
    settle(&f);
    assert_eq!(on_disk(&f, "C:\\a"), Some(claude(SID)));
    assert_eq!(on_disk(&f, "C:\\b"), Some((None, None)));
}

/// A look at the processes that missed Claude once (a command line that could not be read) loses no session; a Claude
/// the person starts after one ended is a new one.
#[test]
fn a_look_that_missed_claude_loses_no_session() {
    for typed in [false, true] {
        let f = hooks_fx();
        let a = used_claude(&f, "C:\\a");
        f.agent_exits(&a);
        assert!(!f.agent_here(&a));
        if typed {
            types(&f, "C:\\a", "claude\r");
        }
        f.ctl
            .borrow()
            .hub
            .queue_poll_answer(&a, true, Some(DetectedAgent::Claude));
        f.ctl.borrow_mut().host_wake();
        settle(&f);
        let want = if typed { "new" } else { SID };
        assert_eq!(on_disk(&f, "C:\\a"), Some(claude(want)), "typed: {typed}");
    }
}

/// A tab that came back as a plain shell and in which the person started Claude again is saved with it, at a quit as at
/// a restart of the computer, with the hooks and without (no session is known then, rule 1286).
#[test]
fn a_claude_started_again_by_hand_is_saved() {
    for hooks in [true, false] {
        let f = fx_with(Opts {
            saved: vec![("C:\\a", None), ("C:\\b", None)],
            shells: Some(vec![resume_pwsh()]),
            plugin_dir: hooks.then(|| "C:\\plugin".into()),
            ..Opts::default()
        });
        f.start_restore_and_wait();
        f.wait_made("C:\\a");
        let a = id_of(&f, "C:\\a");
        types(&f, "C:\\a", "claude\r");
        f.claude_in("C:\\a");
        f.ctl
            .borrow()
            .hub
            .queue_poll_answer(&a, true, Some(DetectedAgent::Claude));
        f.ctl.borrow_mut().host_wake();
        let want = if hooks {
            types(&f, "C:\\a", "hello\r");
            turn(&f, "C:\\a", SID);
            claude(SID)
        } else {
            (Some(AgentKind::Claude), None)
        };
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some(want.clone()), "hooks: {hooks}");
        f.ctl.borrow_mut().finish();
        f.agent_exits(&a);
        settle(&f);
        assert_eq!(on_disk(&f, "C:\\a"), Some(want), "after the quit");
    }
}
