//! Past sessions through the real controller, for this computer's own windows, for a linked computer that asks, and for
//! one that is asked: what runs now is known, and a session is never started a second time.

use std::path::Path;
use std::sync::mpsc::channel;

use flare_ctl::code;
use serde_json::Value;

use super::session_search_tests::{
    LISTED, REMOVED, WORK, claude_dir, opts, relinks, said, said_in, started, with_profile,
};
use super::*;
use crate::accounts::{CLAUDE_VAR, account_dir};
use crate::past_far::{FarAnswer, FarAsk};
use crate::past_host::Facts;
use crate::past_sessions::{Found, Held, PastSession, Want, Why};
use crate::remote_link::{Connector, Link, LinkError};

fn remote(f: &Fx, op: CtlOp) -> Result<Value, flare_ctl::CtlError> {
    f.ctl.borrow_mut().ctl_remote(op)
}

/// What a worker of the host sends once it looked at the session.
fn resume(
    f: &Fx,
    id: &str,
    account: Option<&str>,
    open_id: &str,
) -> Result<Value, flare_ctl::CtlError> {
    let op = CtlOp::RemoteResume {
        folder: WORK.into(),
        session: id.into(),
        account: account.map(str::to_string),
        open_id: Some(open_id.into()),
        opener: Some("Laptop".into()),
    };
    remote(f, op)
}

fn facts(f: &Fx) -> Facts {
    Facts::parse(&remote(f, CtlOp::RemotePast).expect("the facts"))
}

/// A session of linked computer `mac`.
fn far(id: &str) -> PastSession {
    PastSession {
        machine: Some("mac".into()),
        ..PastSession::named(id, "/work/p", None)
    }
}

#[test]
fn this_computers_sessions_are_listed_by_folder_and_one_opens_once() {
    let (f, _kp) = started(opts(&[SESSION_A, SESSION_B]));
    said(&f, SESSION_A, WORK, "the older", 90);
    said(&f, SESSION_B, "C:\\other", "elsewhere", 10);
    let (tx, rx) = channel();
    let post = Arc::new(move |m| {
        let _ = tx.send(m);
    });
    let looking = f.ctl.borrow().past_list(Want::in_folder(WORK, 9), post);
    let mut rows = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("the look") {
            Found::Session(s) => rows.push(*s),
            Found::Done { capped, .. } => {
                assert!(!capped);
                break;
            }
        }
    }
    drop(looking);
    assert_eq!(rows.len(), 1);
    let mut s = rows.remove(0);
    assert_eq!((s.id.as_str(), s.machine.as_deref()), (SESSION_A, None));
    f.ctl.borrow().past_now(&mut s);
    assert_eq!((s.held, &s.why), (Held::None, &None));
    let tab = f.ctl.borrow_mut().open_past(&s).expect("it opens");
    f.pump_until("the new tab", |f| f.made_with(WORK).len() == 1);
    f.ctl.borrow().past_now(&mut s);
    assert_eq!(s.held, Held::Tab);
    let front = f.ids()[0].clone();
    f.ctl.borrow_mut().model.pick(&front);
    // Its folder is gone meanwhile: a tab holds it, so it is gone to all the same.
    s.why = Some(Why::FolderGone);
    assert_eq!(f.ctl.borrow_mut().open_past(&s), Ok(tab.clone()));
    assert_eq!(f.ctl.borrow().front_id(), Some(tab));
    assert_eq!(f.made_with(WORK).len(), 1);
}

#[test]
fn a_linked_computer_hears_what_runs_here_and_resumes_a_session_once() {
    let (f, _kp) = started(opts(&[SESSION_A, SESSION_B]));
    let front = f.ids()[0].clone();
    f.ctl
        .borrow_mut()
        .hub
        .on_spawned(&front, "C:\\a", Some(SESSION_A));
    f.ctl
        .borrow_mut()
        .model
        .set_agent(&front, Some(AgentKind::Claude));
    let now = facts(&f);
    assert_eq!(now.claude_dir, Some(claude_dir(&f)));
    assert_eq!(now.held.get(SESSION_A).map(|h| h.0), Some(Held::Tab));
    let e = resume(&f, SESSION_A, None, "o-1").expect_err("a tab holds it");
    assert_eq!(e.message, Why::OpenThere.words());
    let v = resume(&f, SESSION_B, None, "o-2").expect("it opens");
    f.pump_until("its shell", |f| f.made_with(WORK).len() == 1);
    assert_eq!(f.cwds().len(), 1, "never a strip tab");
    assert_eq!(
        facts(&f).held.get(SESSION_B).map(|h| h.0),
        Some(Held::Hidden)
    );
    let made = &f.made_with(WORK)[0];
    assert_eq!(env_of(made, "FLARE_RESUME_ID").as_deref(), Some(SESSION_B));
    // The same open again is answered with it; another one is refused.
    assert_eq!(
        resume(&f, SESSION_B, None, "o-2").expect("again")["tab"],
        v["tab"]
    );
    let e = resume(&f, SESSION_B, None, "o-3").expect_err("it runs");
    assert_eq!(e.message, Why::HiddenHere.words());
    assert_eq!(f.made_with(WORK).len(), 1);
}

#[test]
fn nothing_is_told_or_resumed_before_the_saved_tabs_are_back() {
    let f = fx_with(opts(&[SESSION_B]));
    let e = remote(&f, CtlOp::RemotePast).expect_err("restoring");
    assert_eq!(e.code, code::UNAVAILABLE);
    let e = resume(&f, SESSION_B, None, "o-1").expect_err("restoring");
    assert_eq!(e.code, code::UNAVAILABLE);
    f.start_restore_and_wait();
    assert!(remote(&f, CtlOp::RemotePast).is_ok());
}

/// The session is in the account's own folder: it runs under that account, is saved with it, and the folder is not
/// linked again, which would set the session aside (rule 1543).
#[test]
fn an_accounts_own_session_resumes_under_it_for_a_linked_computer() {
    let (f, _kp) = started(opts(&[SESSION_B]));
    let (_, profile) = with_profile(&f, |_| {});
    let own = account_dir(&profile, "claude", LISTED).unwrap();
    said_in(&own.join("projects"), SESSION_B, WORK, "a needle", 10);
    let e = resume(&f, SESSION_B, Some(REMOVED), "o-1").expect_err("not listed");
    assert_eq!(e.message, Why::Apart.words());
    resume(&f, SESSION_B, Some(LISTED), "o-2").expect("it opens");
    f.pump_until("its shell", |f| f.made_with(WORK).len() == 1);
    let made = &f.made_with(WORK)[0];
    assert_eq!(
        env_of(made, CLAUDE_VAR),
        Some(own.to_string_lossy().into_owned())
    );
    let saved = f.ctl.borrow().model().saved();
    assert_eq!(
        saved.hidden[0].accounts,
        [("claude".to_string(), LISTED.to_string())]
    );
    assert!(own.join("projects").join(encoded(WORK)).is_dir());
}

fn encoded(cwd: &str) -> String {
    let name = flare_agent::resume::encode_cwd(cwd);
    assert!(!Path::new(&name).is_absolute());
    name
}

#[test]
fn a_linked_computers_session_opens_in_one_tab_and_the_host_is_told_it_was_picked() {
    let (f, _kp) = started(opts(&[]));
    let mut s = far(SESSION_B);
    s.account = Some(LISTED.into());
    let tab = f.ctl.borrow_mut().open_past(&s).expect("a tab");
    let dead = tab.clone();
    assert_eq!(f.ctl.borrow().front_id(), Some(tab.clone()));
    f.ctl.borrow().past_now(&mut s);
    assert_eq!(s.held, Held::Tab);
    let front = f.ids()[0].clone();
    f.ctl.borrow_mut().model.pick(&front);
    // The host says that a session for another computer holds it: this one's own tab.
    s.why = Some(Why::HiddenHere);
    assert_eq!(f.ctl.borrow_mut().open_past(&s), Ok(tab.clone()));
    assert_eq!(f.ctl.borrow().front_id(), Some(tab));
    assert_eq!(f.ids().len(), 2);
    // The same id on another computer is another session, and one that does not open says why.
    let mut other = far(SESSION_B);
    other.machine = Some("pc".into());
    f.ctl.borrow().past_now(&mut other);
    assert_eq!(other.held, Held::None);
    other.why = Some(Why::OpenThere);
    assert_eq!(f.ctl.borrow_mut().open_past(&other), Err(Why::OpenThere));
    assert_eq!(f.ids().len(), 2);
    // A tab whose link ended (the open was refused) shows the session no more: it opens anew.
    let live = f.ctl.borrow().model.remote_live(&dead).cloned();
    live.expect("a link")
        .set_link(flare_term::remote_pty::LinkState::Ended);
    let mut again = far(SESSION_B);
    again.account = Some(LISTED.into());
    f.ctl.borrow().past_now(&mut again);
    assert_eq!(again.held, Held::None);
    let new = f.ctl.borrow_mut().open_past(&again).expect("a new tab");
    assert_ne!(new, dead);
    assert_eq!(f.ids().len(), 3);
}

struct Empty;

impl Link for Empty {
    fn call(&mut self, _: flare_ctl::Method, _: Value, _: Duration) -> Result<Value, LinkError> {
        Ok(serde_json::json!({"places": []}))
    }
}

impl Connector for Empty {
    fn connect(&self, _: &str) -> Result<Box<dyn Link>, LinkError> {
        Ok(Box::new(Empty))
    }
}

#[test]
fn a_desk_is_only_for_a_linked_computer() {
    let (f, _kp) = started(opts(&[]));
    let (tx, rx) = channel();
    let post: Arc<dyn Fn(crate::past_far::FarMsg) + Send + Sync> = Arc::new(move |m| {
        let _ = tx.send(m);
    });
    f.ctl.borrow_mut().set_far_links(Arc::new(Empty));
    assert!(f.ctl.borrow().far_desk("mac", post.clone()).is_none());
    let list = crate::remote_link::parse_machines(
        r#"{"machines":[{"id":"mac","name":"Mac Mini","ssh":"mac"}]}"#,
    );
    f.ctl.borrow_mut().set_machines(list);
    let desk = f.ctl.borrow().far_desk("mac", post).expect("a desk");
    desk.ask(FarAsk::Places);
    let m = rx.recv_timeout(Duration::from_secs(30)).expect("an answer");
    assert!(matches!(m.answer, FarAnswer::Places(_)));
}

/// What a row says of the running sessions is new each time, and an old reason never keeps a session shut.
#[test]
fn a_row_forgets_a_holder_that_is_gone_and_a_folder_that_is_back() {
    let (f, _kp) = started(opts(&[SESSION_B]));
    let v = resume(&f, SESSION_B, None, "o-1").expect("it opens");
    f.pump_until("its shell", |f| f.made_with(WORK).len() == 1);
    let mut s = PastSession::named(SESSION_B, WORK, None);
    f.ctl.borrow().past_now(&mut s);
    assert_eq!((s.held, &s.why), (Held::Hidden, &Some(Why::HiddenHere)));
    assert_eq!(f.ctl.borrow_mut().open_past(&s), Err(Why::HiddenHere));
    let tab = v["tab"].as_str().unwrap().to_string();
    remote(&f, CtlOp::RemoteClose { tab }).expect("closed");
    f.ctl.borrow().past_now(&mut s);
    assert_eq!((s.held, &s.why), (Held::None, &None));
    s.why = Some(Why::FolderGone);
    assert!(f.ctl.borrow_mut().open_past(&s).is_ok());
    f.pump_until("the new tab", |f| f.made_with(WORK).len() == 2);

    let mut there = far(SESSION_A);
    let tab = f.ctl.borrow_mut().open_past(&there).expect("a tab");
    f.ctl.borrow().past_now(&mut there);
    assert_eq!(there.held, Held::Tab);
    f.ctl.borrow_mut().far_sessions.remove(&tab);
    f.ctl.borrow().past_now(&mut there);
    assert_eq!(there.held, Held::None);
    (there.held, there.why) = (Held::Tab, Some(Why::OpenThere));
    f.ctl.borrow().past_now(&mut there);
    assert_eq!(there.held, Held::Tab, "the host's own word stays");
}

/// A hidden session saved under an account comes back under it with nothing linked again; one whose account was
/// removed meanwhile does not start in that account's folder.
#[test]
fn a_restored_hidden_session_runs_under_its_account_when_it_is_still_listed() {
    let f = fx_with(opts(&[SESSION_A, SESSION_B]));
    let (io, profile) = with_profile(&f, |_| {});
    let hidden = |cwd: &str, id: &str, account: &str| flare_tabs::restore::SavedHidden {
        cwd: cwd.into(),
        agent: Some(AgentKind::Claude),
        session: Some(id.into()),
        opener: "Laptop".into(),
        open_id: None,
        size: None,
        accounts: vec![("claude".into(), account.into())],
    };
    f.ctl.borrow_mut().boot_saved.hidden = vec![
        hidden(WORK, SESSION_A, LISTED),
        hidden("C:\\left", SESSION_B, REMOVED),
    ];
    let before = relinks(&io);
    f.start_restore_and_wait();
    f.pump_until("both shells", |f| {
        f.made_with(WORK).len() + f.made_with("C:\\left").len() == 2
    });
    let own = |id: &str| {
        let dir = account_dir(&profile, "claude", id).unwrap();
        Some(dir.to_string_lossy().into_owned())
    };
    let listed = &f.made_with(WORK)[0];
    assert_eq!(env_of(listed, CLAUDE_VAR), own(LISTED));
    assert_eq!(
        env_of(listed, "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_A)
    );
    assert_ne!(
        env_of(&f.made_with("C:\\left")[0], CLAUDE_VAR),
        own(REMOVED)
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(relinks(&io), before);
}
