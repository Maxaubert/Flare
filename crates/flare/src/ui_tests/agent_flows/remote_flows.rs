//! Remote sessions on the host's side, through the real window controller (rules 1302 to 1305 on top of 294 to 296): a
//! `remote.open` makes a hidden session that no sidebar, badge or notification of this window shows; only hidden
//! sessions answer the remote ops; a working one holds the system awake, followed or not; its question rings only on its
//! opener; `remote.close` ends it at once; the quit ask names it for its opener; its agent cannot put anything on this
//! screen. The keep-awake is a counter, the opener a call on the window's own channel.

use flare_settings::agent_prefs::{
    set_keep_awake_on, set_notify_ask_on, set_notify_done_on, set_notify_failed_on,
    set_notify_limit_on,
};
use flare_surfaces::ended::{RUN_GAP_MS, SETTLE_MS};
use flare_surfaces::notify::Toast;
use flare_win::keep_awake::FakeAwake;
use serde_json::Value;

use super::*;
use crate::ctl_app::{CtlOp, CtlRequest, CtlRequestBox};
use crate::remote_host::RemoteHost;

fn ask(f: &Fx, op: CtlOp) -> Result<Value, flare_ctl::CtlError> {
    let (tx, rx) = std::sync::mpsc::channel();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Ctl(CtlRequestBox(CtlRequest {
            op,
            deadline: Instant::now() + Duration::from_secs(5),
            reply: tx,
        })));
    rx.recv_timeout(Duration::from_secs(5)) // sync-ok: test code only
        .expect("an answer")
}

/// The window serves remote sessions, its keep-awake a counter.
fn serving(f: &Fx) -> (Arc<RemoteHost>, FakeAwake) {
    let host = RemoteHost::with_key("k".into());
    let awake = FakeAwake::new();
    let mut c = f.ctl.borrow_mut();
    c.set_remote_host(Arc::clone(&host));
    c.set_keep_awake(Arc::new(awake.clone()));
    (host, awake)
}

/// A `remote.open` of `cwd` from the machine `opener` (None: a bridge that named none), its shell started.
fn open_from(f: &Fx, cwd: &str, opener: Option<&str>, open_id: Option<&str>) -> String {
    let v = ask(
        f,
        CtlOp::RemoteOpen {
            folder: cwd.into(),
            resume: None,
            open_id: open_id.map(str::to_string),
            opener: opener.map(str::to_string),
        },
    )
    .expect("the open");
    let id = v["tab"].as_str().expect("a tab").to_string();
    f.pump_until("the hidden session's shell", |f| {
        f.sp.made().iter().any(|m| m.spec().cwd == cwd)
    });
    // The spawn lands on a worker: an attach before its handle is here is `unavailable` (seen under a loaded run).
    f.pump_until("the hidden session's handle", |f| {
        f.ctl.borrow().handle_of(&id).is_some()
    });
    id
}

fn hidden(f: &Fx, cwd: &str) -> String {
    open_from(f, cwd, Some("Mac Mini"), None)
}

/// A `remote.attach` of the hidden session `tab` on link `conn`. Its shell is made before its session is in the
/// manager (a worker starts it), so `that tab's shell is not running` is tried again for a while; it follows nothing.
fn attach(f: &Fx, tab: &str, conn: u64, viewer: Option<&str>) -> Value {
    let t = Instant::now();
    loop {
        let op = CtlOp::RemoteAttach {
            tab: tab.into(),
            conn,
            viewer: viewer.map(str::to_string),
        };
        match ask(f, op) {
            Ok(v) => return v,
            Err(e)
                if e.code == flare_ctl::code::UNAVAILABLE
                    && t.elapsed() < Duration::from_secs(5) =>
            {
                f.step(20);
            }
            Err(e) => panic!("attach: {e:?}"),
        }
    }
}

/// A Claude in the session `id` (shell in `cwd`), idle.
fn claude_in(f: &Fx, id: &str, cwd: &str) {
    f.say(cwd, &title(T_IDLE));
    f.pump_until("the agent", |f| f.ctl.borrow_mut().hub_mut().agent_here(id));
}

fn working(f: &Fx, id: &str) -> bool {
    f.ctl.borrow_mut().hub_mut().working(id)
}

fn until(f: &Fx, what: &str, mut cond: impl FnMut(&Fx) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        f.step(50);
        if cond(f) {
            return;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    panic!("timed out waiting for {what}");
}

fn hidden_ids(f: &Fx) -> Vec<String> {
    f.ctl
        .borrow()
        .model()
        .hidden()
        .iter()
        .map(|h| h.tab.id.clone())
        .collect()
}

/// Rule 1302: `remote.open` makes a hidden session with the opener's name (or "another computer" when the bridge named
/// none): no sidebar row, nothing in front moves, and `tabs.json` keeps it hidden.
#[test]
fn a_remote_open_makes_a_hidden_session_with_its_opener_name() {
    let f = Fx::new();
    let ids = f.tabs(&["C:\\work"]);
    serving(&f);
    let rows = f.rows();
    let id = hidden(&f, "C:\\there");
    assert_eq!(f.ids(), ids, "the sidebar is as it was");
    assert_eq!(f.rows(), rows, "no row for it");
    assert_eq!(f.front(), ids[0], "nothing in front moved");
    let c = f.ctl.borrow();
    let h = c.model().hidden_of(&id).expect("a hidden session");
    assert_eq!(
        (h.opener.as_str(), h.tab.cwd.as_str()),
        ("Mac Mini", "C:\\there")
    );
    let saved = c.model().saved();
    assert_eq!(saved.tabs.len(), 1);
    assert_eq!(saved.hidden.len(), 1);
    assert_eq!(saved.hidden[0].opener, "Mac Mini");
    drop(c);
    let unnamed = open_from(&f, "C:\\else", None, None);
    assert_eq!(
        f.ctl.borrow().model().hidden_of(&unnamed).unwrap().opener,
        "another computer"
    );
}

/// Rule 1210 with 1302: a `remote.open` sent again with the same open id is answered with the session the first one
/// opened; another id, or none, opens a session of its own; the sidebar never grows. Max 2026-11-19: a 51st is refused.
#[test]
fn a_remote_open_sent_again_with_its_open_id_opens_no_second_session() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let first = open_from(&f, "C:\\there", Some("Mac Mini"), Some("viewer-1"));
    let again = ask(
        &f,
        CtlOp::RemoteOpen {
            folder: "C:\\there".into(),
            resume: None,
            open_id: Some("viewer-1".into()),
            opener: Some("Mac Mini".into()),
        },
    )
    .expect("the open again");
    assert_eq!(again["tab"], first.as_str(), "the same session again");
    assert_eq!(hidden_ids(&f).len(), 1, "one session for one open");
    assert_ne!(
        open_from(&f, "C:\\two", Some("Mac Mini"), Some("viewer-2")),
        first
    );
    assert_ne!(open_from(&f, "C:\\three", Some("Mac Mini"), None), first);
    assert_eq!(hidden_ids(&f).len(), 3);
    assert_eq!(f.ids(), sidebar);
    for i in 3..flare_tabs::restore::MAX_HIDDEN {
        let v = ask(
            &f,
            CtlOp::RemoteOpen {
                folder: format!("C:\\more{i}"),
                resume: None,
                open_id: None,
                opener: Some("Mac Mini".into()),
            },
        );
        assert!(v.is_ok(), "{i}");
    }
    let refused = ask(
        &f,
        CtlOp::RemoteOpen {
            folder: "C:\\fifty-one".into(),
            resume: None,
            open_id: None,
            opener: Some("Mac Mini".into()),
        },
    )
    .expect_err("the 51st");
    assert_eq!(refused.code, flare_ctl::code::BUSY);
    assert!(refused.message.contains("50"), "{}", refused.message);
    // A lost answer of an open made before the cap still gets its session.
    let again = ask(
        &f,
        CtlOp::RemoteOpen {
            folder: "C:\\there".into(),
            resume: None,
            open_id: Some("viewer-1".into()),
            opener: Some("Mac Mini".into()),
        },
    )
    .expect("a retried open is never refused");
    assert_eq!(again["tab"], first.as_str());
}

/// Rule 1303: `remote.status` and `remote.tabs` list only hidden sessions; a sidebar tab of this window and a remote
/// tab it shows are never listed.
#[test]
fn remote_status_and_tabs_list_only_hidden_sessions() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let viewer = f
        .ctl
        .borrow_mut()
        .open_remote("mac", "/Users/max/p", None, false);
    let id = hidden(&f, "C:\\there");
    for op in [CtlOp::RemoteStatus, CtlOp::RemoteTabs] {
        let v = ask(&f, op).expect("the list");
        let tabs: Vec<&str> = v["tabs"]
            .as_array()
            .expect("tabs")
            .iter()
            .map(|t| t["tab"].as_str().unwrap())
            .collect();
        assert_eq!(tabs, [id.as_str()]);
        assert!(!tabs.contains(&sidebar[0].as_str()) && !tabs.contains(&viewer.as_str()));
    }
    let v = ask(&f, CtlOp::RemoteTabs).expect("tabs");
    assert_eq!(v["tabs"][0]["cwd"], "C:\\there");
    assert_eq!(v["tabs"][0]["title"], "there");
}

/// Rules 1303 and 1210: every remote op that names a tab answers `no_tab` for a sidebar tab of this window and for a
/// remote tab it shows (no mirror chains); the hidden session answers. The worker-side ops need a follow, which only an
/// attach of a hidden session makes.
#[test]
fn every_remote_op_refuses_a_tab_that_is_not_hidden() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    let (host, _) = serving(&f);
    let viewer = f
        .ctl
        .borrow_mut()
        .open_remote("mac", "/Users/max/p", None, false);
    let ops = |tab: &str| {
        vec![
            CtlOp::RemoteAttach {
                tab: tab.into(),
                conn: 9,
                viewer: None,
            },
            CtlOp::RemoteInput {
                tab: tab.into(),
                intents: vec![flare_term::handle::RemoteIntent::Text("x".into())],
                question: None,
            },
            CtlOp::RemoteResize {
                tab: tab.into(),
                cols: 61,
                rows: 19,
                viewer: None,
            },
            CtlOp::RemoteRelease { tab: tab.into() },
            CtlOp::RemoteClose { tab: tab.into() },
        ]
    };
    for tab in [sidebar[0].as_str(), viewer.as_str()] {
        for op in ops(tab) {
            let what = format!("{op:?}");
            let e = ask(&f, op).expect_err(&what);
            assert_eq!(e.code, flare_ctl::code::NO_TAB, "{what} on {tab}");
        }
        assert!(!host.is_followed(tab), "{tab} is never followed");
    }
    assert_eq!(f.ids().len(), 2, "nothing closed");
    let id = hidden(&f, "C:\\there");
    attach(&f, &id, 9, None);
    assert!(host.is_followed(&id));
    ask(
        &f,
        CtlOp::RemoteInput {
            tab: id.clone(),
            intents: vec![flare_term::handle::RemoteIntent::Text("x".into())],
            question: None,
        },
    )
    .expect("input");
}

/// Rule 1305: `remote.close` ends a hidden session at once with an agent at work, never asking on this screen, and it
/// never joins this window's reopen list (rule 1236).
#[test]
fn a_remote_close_ends_a_hidden_session_without_asking_on_the_host() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    let (host, _) = serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", W);
    until(&f, "the work", |f| working(f, &id));
    attach(&f, &id, 3, None);
    let v = ask(&f, CtlOp::RemoteClose { tab: id.clone() }).expect("the close");
    assert_eq!(v["closed"], true);
    assert!(f.ctl.borrow().ask_text().is_none(), "no ask here");
    assert!(hidden_ids(&f).is_empty());
    // The kill reaches the shell on a worker of its own.
    f.pump_until("its shell ended", |f| f.shell("C:\\there").killed());
    assert!(!host.is_followed(&id), "its follower hears no_tab");
    f.ctl.borrow_mut().reopen_closed_tab();
    f.pump();
    assert_eq!(f.ids(), sidebar, "Ctrl+Shift+T opens nothing");
    assert!(f.ctl.borrow().model().saved().hidden.is_empty());
}

/// Rules 1302 and 1304: a hidden session's question never rings on this machine, followed or not: no notification,
/// no taskbar badge, never a question tab here; the host's status still says it to the opener. A sidebar tab's question
/// still rings here.
#[test]
fn a_hidden_sessions_question_never_rings_on_the_host_followed_or_not() {
    let f = Fx::new();
    set_notify_ask_on(&f.prefs, true);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    let sidebar = f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", Q);
    until(&f, "the hidden question", |f| {
        let v = ask(f, CtlOp::RemoteStatus).expect("status");
        v["tabs"][0]["state"] == "question"
    });
    for _ in 0..20 {
        f.step(100);
    }
    assert!(
        got.borrow().is_empty(),
        "no notification: {:?}",
        got.borrow()
    );
    assert!(
        f.badge.last().is_none_or(|b| b.0.is_none()),
        "no badge: {:?}",
        f.badge.last()
    );
    assert!(f.ctl.borrow_mut().hub_mut().question_tabs().is_empty());
    // Followed now: still nothing here.
    attach(&f, &id, 4, None);
    for _ in 0..10 {
        f.step(100);
    }
    assert!(got.borrow().is_empty());
    // A sidebar tab's question still rings.
    claude(&f, "C:\\work");
    f.say("C:\\work", Q);
    until(&f, "the sidebar tab's notification", |_| {
        !got.borrow().is_empty()
    });
    assert_eq!(got.borrow()[0].tab, sidebar[0]);
}

/// The notifications shown, with the three switches for an agent that stopped on.
fn end_alerts(f: &Fx) -> Rc<RefCell<Vec<Toast>>> {
    set_notify_done_on(&f.prefs, true);
    set_notify_failed_on(&f.prefs, true);
    set_notify_limit_on(&f.prefs, true);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    got
}

/// A hidden session's end is told by its opener's window (rules 295 and 1304): this one says nothing, followed or not,
/// while a strip tab's end is told here.
#[test]
fn a_hidden_sessions_end_never_notifies_on_its_host() {
    let f = Fx::new();
    let got = end_alerts(&f);
    let strip = f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    let turn = |end: &str| {
        f.say("C:\\there", W);
        until(&f, "the hidden work", |f| working(f, &id));
        f.say("C:\\there", end);
        until(&f, "its end", |f| !working(f, &id));
        f.step(SETTLE_MS);
        f.step(RUN_GAP_MS);
    };
    turn(D);
    turn(F);
    attach(&f, &id, 4, None);
    turn(D);
    assert!(got.borrow().is_empty(), "{:?}", got.borrow());
    claude(&f, "C:\\work");
    f.say("C:\\work", W);
    until(&f, "the strip tab's work", |f| f.working(0));
    f.say("C:\\work", D);
    until(&f, "its end", |f| f.in_set("done", 0));
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 1);
    assert_eq!(got.borrow()[0].tab, strip[0]);
}

/// The viewer tells the end of a remote tab's work from its own mark, once: the same word again, after a silence of the
/// machine too, tells nothing.
#[test]
fn a_remote_tabs_finish_and_limit_notify_on_the_viewer_once() {
    use flare_term::remote_pty::HostStatus;
    let f = Fx::new();
    let got = end_alerts(&f);
    f.tabs(&["C:\\work"]);
    let id = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, false);
    f.visit(0);
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&id)
        .expect("remote")
        .clone();
    let says = |state: &str, failed: Option<&str>| {
        live.set_status(HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            failed: failed.map(str::to_string),
            ..HostStatus::default()
        });
        f.ctl.borrow_mut().host_wake();
    };
    let again = |state: &str, failed: Option<&str>| {
        says(state, failed);
        f.step(SETTLE_MS);
        live.set_silent(true);
        f.ctl.borrow_mut().host_wake();
        live.set_silent(false);
        says(state, failed);
        f.step(SETTLE_MS);
        f.step(RUN_GAP_MS);
    };
    says("working", None);
    assert!(working(&f, &id));
    says("done", None);
    f.step(SETTLE_MS);
    {
        let all = got.borrow();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].tab, id);
        assert_eq!(all[0].title, f.row(1).label.as_str());
        assert_eq!(all[0].body, "Claude finished.");
    }
    again("done", None);
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
    says("working", None);
    says("failed", Some("rate_limit"));
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 2);
    assert_eq!(got.borrow()[1].body, "Claude stopped at its usage limit.");
    again("failed", Some("rate_limit"));
    assert_eq!(got.borrow().len(), 2, "{:?}", got.borrow());
}

/// Rule 294 with 1303: `remote.status` says each hidden session's state word from this window's own marks, with the
/// agent, the question's words only while it asks, and `sized: viewer`.
#[test]
fn remote_status_says_the_windows_own_marks_as_words() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", W);
    until(&f, "the work", |f| working(f, &id));
    let v = ask(&f, CtlOp::RemoteStatus).expect("the status");
    let t = &v["tabs"][0];
    assert_eq!(t["tab"], id.as_str());
    assert_eq!(t["state"], "working");
    assert_eq!(t["kind"], "claude");
    assert_eq!(t["folder"], "C:\\there");
    assert_eq!(t["sized"], "viewer", "its opener sizes it from birth");
    assert!(t.get("question_text").is_none() && t.get("asks").is_none());
    // A hidden session's own hooks report what it asks, and its opener gets the whole question (rule 2111).
    let report = crate::pending_question::HookQuestion::from_params(
        &serde_json::json!({"kind": "choice", "questions": [{"text": "Pick a colour?", "options": [{"label": "Red"}, {"label": "Blue"}]}]}),
    );
    let hooks = CtlOp::HookQuestion {
        tab: id.clone(),
        question: report.expect("a report"),
        plan: None,
    };
    ask(&f, hooks).expect("the report");
    f.say("C:\\there", Q);
    f.say("C:\\there", &paint_owned(&screens("run2-01-question-1")));
    until(&f, "the question's words", |f| {
        let v = ask(f, CtlOp::RemoteStatus).expect("the status");
        v["tabs"][0]["state"] == "question" && v["tabs"][0]["question_text"] == "Pick a colour?"
    });
    let v = ask(&f, CtlOp::RemoteStatus).expect("the status");
    let st = crate::remote_status::status_of(&v, &id).expect("read by the opener");
    let asks = st.asks.expect("the question");
    assert_eq!(asks, v["tabs"][0]["asks"], "nothing lost on the way");
    assert_eq!(asks["text"], "Pick a colour?");
    assert_eq!(
        asks["options"],
        serde_json::json!([{"label": "Red"}, {"label": "Blue"}])
    );
    // An answer's key is typed only while that question shows here: never at another one, nor at a permission prompt
    // that came up on the way.
    let key = |id: &str, kind: &str| {
        ask(
            &f,
            CtlOp::RemoteInput {
                tab: v["tabs"][0]["tab"].as_str().unwrap().into(),
                intents: vec![flare_term::handle::RemoteIntent::Text("1".into())],
                question: Some((id.into(), kind.into())),
            },
        )
    };
    let qid = asks["id"].as_str().unwrap();
    let typed = || f.shell("C:\\there").written();
    let before = typed();
    assert!(key("q0", "choice").is_err() && key(qid, "review").is_err());
    f.say("C:\\there", &paint(&PERMISSION_BOX));
    assert!(key(qid, "choice").is_err(), "a permission prompt shows now");
    assert_eq!(typed(), before);
    f.say("C:\\there", &paint_owned(&screens("run2-01-question-1")));
    until(&f, "the digit", |_| key(qid, "choice").is_ok());
    until(&f, "the digit in the shell", |_| typed().ends_with(b"1"));
    // The words go to the opener only: nothing is said to Sonara on this machine (rule 1304).
    for _ in 0..10 {
        f.step(100);
    }
    assert!(f.posts.lock().unwrap().is_empty(), "no question post here");
}

/// Rule 1814 (issue #393): a hidden session's permission prompt is `question` on its host, and a subagent's hook under
/// the box does not change that word.
#[test]
fn remote_status_says_question_while_a_permission_box_is_up() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    let state = |f: &Fx| {
        ask(f, CtlOp::RemoteStatus).expect("the status")["tabs"][0]["state"]
            .as_str()
            .map(str::to_string)
    };
    f.say("C:\\there", W);
    until(&f, "the work", |f| working(f, &id));
    f.say("C:\\there", &paint(&PERMISSION_BOX));
    f.say("C:\\there", Q);
    until(&f, "the question", |f| {
        state(f).as_deref() == Some("question")
    });
    // Its line goes to the opener under its own key (issue #393), never as the question tool's words.
    until(&f, "the permission line", |f| {
        ask(f, CtlOp::RemoteStatus).expect("the status")["tabs"][0]["permission_text"]
            == "Do you want to proceed?"
    });
    let v = ask(&f, CtlOp::RemoteStatus).expect("the status");
    assert!(v["tabs"][0].get("question_text").is_none());
    f.say("C:\\there", W);
    for _ in 0..10 {
        f.step(100);
        assert_eq!(state(&f).as_deref(), Some("question"));
    }
}

/// Rule 1814 (issue #393) in the viewer's window: a permission prompt on the host with a subagent at work is one question
/// mark and one notification here; and the link is asked for the same status again as long as the mark is out of step,
/// from the output that raised a question and from the timer that read an answer.
#[test]
fn a_remote_permission_prompt_is_one_question_and_one_notification() {
    use flare_term::remote_pty::HostStatus;
    let f = Fx::new();
    set_notify_ask_on(&f.prefs, true);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    f.tabs(&["C:\\work"]);
    let id = f
        .ctl
        .borrow_mut()
        .open_remote("mac", "/Users/max/p", None, false);
    f.visit(0);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&id)
        .expect("remote")
        .clone();
    let says = |state: &str| {
        live.set_status(HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            permission: (state == "question").then(|| "Do you want to proceed?".into()),
            ..HostStatus::default()
        });
        f.ctl.borrow_mut().host_wake();
    };
    let print = |s: &str| {
        f.remote
            .made()
            .last()
            .expect("a remote tab")
            .1
            .push_output(s.as_bytes());
        for _ in 0..10 {
            f.step(50);
            std::thread::sleep(Duration::from_millis(4));
        }
    };
    let asks = || f.ctl.borrow_mut().hub_mut().question_tabs() == [id.as_str()];
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    says("working");
    assert!(!live.status_again_wanted());
    print(Q);
    until(&f, "the question", |_| asks());
    assert!(live.status_again_wanted(), "the host has not said it yet");
    print(W);
    assert!(asks(), "a subagent's hook");
    says("question");
    assert!(!live.status_again_wanted());
    until(&f, "the question in the tooltip", |f| {
        f.row(1).tip == "mac: /Users/max/p\nQuestion: Do you want to proceed?"
    });
    print(W);
    print(Q);
    print(W);
    assert!(asks());
    until(&f, "the notification", |_| !got.borrow().is_empty());
    for _ in 0..20 {
        f.step(100);
    }
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
    assert_eq!(got.borrow()[0].tab, id);
    // An answer key here: the timer takes the mark down, and the host's word is wanted again.
    f.ctl
        .borrow_mut()
        .hub_mut()
        .on_host_events(&[crate::tab_host::HostEvent::AnswerKey {
            id: id.clone(),
            key: "\r".into(),
        }]);
    until(&f, "the answer read", |_| !asks());
    assert!(live.status_again_wanted());
    says("working");
    assert!(working(&f, &id) && !live.status_again_wanted());
}

/// Rule 1440 (question bridge, phase 1): the wide `tabs.list` carries a tab's pending question (its id, kind and words)
/// only when the window is asked for it; without it the tab says `question` and nothing more. A hook's report that
/// comes in through the window (`convo.question`) adds the options of the question on screen. Which caller may ask
/// (`questions: true`) is the grant's, held by `only_a_plugin_with_tabs_and_sessions_asks_for_the_questions`
/// (`ctl_app.rs`); this test drives the window's op directly.
#[test]
fn the_wide_list_carries_the_pending_question_only_for_a_caller_that_may_read_it() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    claude(&f, "C:\\work");
    f.say("C:\\work", Q);
    f.say("C:\\work", &paint_owned(&screens("run2-01-question-1")));
    let asking = |v: &Value| -> Value {
        v["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["folder"] == "C:\\work")
            .cloned()
            .expect("the tab")
    };
    until(&f, "the question's words", |f| {
        let v = ask(f, CtlOp::TabsWide { questions: true }).expect("wide");
        asking(&v)["question"]["text"] == "Pick a colour?"
    });
    let tab = asking(&ask(&f, CtlOp::TabsWide { questions: true }).unwrap());
    assert_eq!(tab["question"]["kind"], "choice");
    let id = tab["question"]["id"].clone();
    assert!(id.as_str().is_some_and(|s| s.starts_with('q')));
    let plain = asking(&ask(&f, CtlOp::TabsWide { questions: false }).unwrap());
    assert_eq!(plain["state"], "question");
    assert!(plain.get("question").is_none());
    let report = crate::pending_question::HookQuestion::from_params(&serde_json::json!({
        "kind": "choice",
        "questions": [
            {"text": "Pick a colour?", "options": [{"label": "Red"}, {"label": "Blue"}]},
            {"text": "Pick a size?", "options": [{"label": "S"}]}
        ]
    }))
    .unwrap();
    ask(
        &f,
        CtlOp::HookQuestion {
            tab: tab["id"].as_str().unwrap().to_string(),
            question: report,
            plan: None,
        },
    )
    .unwrap();
    let tab = asking(&ask(&f, CtlOp::TabsWide { questions: true }).unwrap());
    assert_eq!(
        tab["question"]["id"], id,
        "a report coming later keeps the id"
    );
    assert_eq!(
        tab["question"]["options"],
        serde_json::json!([{"label": "Red"}, {"label": "Blue"}])
    );
}

/// The saved tabs (none) are back: `sessions.list` answers from here on.
fn restored(f: &Fx) {
    AppCtl::start_restore(&f.ctl);
    f.pump_until("the restore", |f| f.ctl.borrow().model().restore_done());
}

/// The row of `sessions.list` for the tab in `folder`, null when there is none.
fn listed(f: &Fx, folder: &str) -> Value {
    let v = ask(f, CtlOp::SessionsList { caller: None }).expect("the session list");
    v["tabs"]
        .as_array()
        .expect("tabs")
        .iter()
        .find(|t| t["folder"] == folder)
        .cloned()
        .unwrap_or(Value::Null)
}

/// Issue #61: the session list says that a tab asks, never what: no question, panel, tab id or tab secret is in it.
#[test]
fn the_session_list_holds_no_question_no_panel_and_no_secret() {
    let f = Fx::new();
    restored(&f);
    let id = f.tabs(&["C:\\work"])[0].clone();
    claude(&f, "C:\\work");
    f.say("C:\\work", Q);
    f.say("C:\\work", &paint_owned(&screens("run2-01-question-1")));
    until(&f, "the question's words", |f| {
        f.ctl.borrow().hub().question_text(&id).as_deref() == Some("Pick a colour?")
    });
    let row = listed(&f, "C:\\work");
    assert_eq!(row["state"], "question");
    let mut fields: Vec<&str> = row
        .as_object()
        .expect("a row")
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "agent",
            "changed_at",
            "folder",
            "machine",
            "name",
            "session",
            "state"
        ]
    );
    let all = ask(&f, CtlOp::SessionsList { caller: None })
        .expect("the session list")
        .to_string();
    // The channel's own secret needs a channel, which this window has not; the fields above leave no place for it.
    let secret = env_of(&f.shell("C:\\work"), "FLARE_TAB_ID").expect("the shell's tab id");
    for private in ["Pick a colour?", id.as_str(), secret.as_str()] {
        assert!(!all.contains(private), "{private} is in {all}");
    }
}

/// Issue #61: a remote tab is listed with its machine and what its host says; a hidden session is another computer's
/// tab, so it is not listed, and the command run inside it is refused.
#[test]
fn the_session_list_names_a_remote_tab_s_machine_and_leaves_hidden_sessions_out() {
    use flare_term::remote_pty::HostStatus;
    let f = Fx::new();
    restored(&f);
    f.tabs(&["C:\\work"]);
    serving(&f);
    let viewer = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, false);
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&viewer)
        .expect("remote")
        .clone();
    live.set_status(HostStatus {
        state: "working".into(),
        agent: Some("claude".into()),
        session: Some(SESSION_A.into()),
        ..HostStatus::default()
    });
    f.ctl.borrow_mut().host_wake();
    let row = listed(&f, "/srv/p");
    assert_eq!(row["machine"], "mac");
    assert_eq!(row["agent"], "claude");
    assert_eq!(row["session"], SESSION_A);
    assert_eq!(row["state"], "working");
    assert_eq!(listed(&f, "C:\\work")["machine"], Value::Null);

    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    assert_eq!(listed(&f, "C:\\there"), Value::Null);
    let e = ask(&f, CtlOp::SessionsList { caller: Some(id) }).expect_err("a hidden session");
    assert_eq!(e.code, flare_ctl::code::UNAVAILABLE);
    assert!(
        e.message.contains("shows on Mac Mini") && e.message.contains("cannot list"),
        "{}",
        e.message
    );
}

/// Rules 1302 and 280: a hidden session is born remote-sized; the opener's resize sizes it and is saved; its last
/// follower going leaves the size as it is (never this window's), and the session runs on.
#[test]
fn a_hidden_session_keeps_its_size_when_its_last_follower_goes() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (host, _) = serving(&f);
    let id = hidden(&f, "C:\\there");
    let size = |f: &Fx| f.ctl.borrow().handle_of(&id).expect("a handle").size();
    attach(&f, &id, 7, None);
    ask(
        &f,
        CtlOp::RemoteResize {
            tab: id.clone(),
            cols: 61,
            rows: 19,
            viewer: None,
        },
    )
    .expect("resize");
    assert_eq!(size(&f), (61, 19));
    assert_eq!(
        f.ctl.borrow().model().hidden_of(&id).unwrap().size,
        Some((61, 19)),
        "saved with it"
    );
    assert_eq!(host.gone(7), std::slice::from_ref(&id));
    ask(&f, CtlOp::RemoteRelease { tab: id.clone() }).expect("the release");
    assert_eq!(size(&f), (61, 19), "the opener's size stays");
    f.ctl.borrow_mut().on_grid_dims(120, 40);
    assert_eq!(size(&f), (61, 19), "this window's refit passes it by");
    let v = ask(&f, CtlOp::RemoteStatus).expect("status");
    assert_eq!(v["tabs"][0]["sized"], "viewer");
    assert!(!f.shell("C:\\there").killed(), "it runs on");
}

/// Rule 1302 (amends 296): a working hidden session holds the system awake with no follower at all; the end of the work
/// lets go, new work holds again, a sidebar tab's work holds nothing.
#[test]
fn a_working_hidden_session_holds_the_host_awake_with_no_follower() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (_host, awake) = serving(&f);
    claude(&f, "C:\\work");
    f.say("C:\\work", W);
    until(&f, "the sidebar tab's work", |f| f.working(0));
    assert_eq!(awake.held(), 0, "a sidebar tab's work holds nothing");
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", W);
    until(&f, "the hold", |_| awake.held() == 1);
    f.say("C:\\there", D);
    until(&f, "the hold let go", |_| awake.held() == 0);
    f.say("C:\\there", W);
    until(&f, "the hold again", |_| awake.held() == 1);
    assert!(f.ctl.borrow().holds_awake());
}

/// Rule 296 (amended 2026-12-25): an agent at work in this machine's own tabs holds the system awake only with the switch
/// on, turned on during the work too, and with no remote host in the run; one hold for all of them.
#[test]
fn a_local_agent_at_work_holds_the_pc_awake_only_with_the_switch_on() {
    let f = Fx::new();
    f.tabs(&["C:\\work", "C:\\more"]);
    let awake = FakeAwake::new();
    f.ctl.borrow_mut().set_keep_awake(Arc::new(awake.clone()));
    for cwd in ["C:\\work", "C:\\more"] {
        claude(&f, cwd);
        f.say(cwd, W);
    }
    until(&f, "both at work", |f| f.working(0) && f.working(1));
    f.step(1_000);
    assert_eq!(awake.taken(), 0, "off by default");
    set_keep_awake_on(&f.prefs, true);
    f.pump();
    assert_eq!((awake.held(), awake.taken()), (1, 1), "on during the work");
    f.say("C:\\more", D);
    until(&f, "one done", |f| !f.working(1));
    f.step(61_000);
    assert!(f.working(0), "the other still works");
    assert_eq!((awake.held(), awake.taken()), (1, 1), "one hold for both");
}

/// Rule 296 (amended 2026-12-25): with the switch on the hold outlives the last work by a minute, so a new turn in that
/// time finds it still held; an agent that is idle, or that waits for an answer, holds nothing after it.
#[test]
fn the_hold_outlives_a_turn_by_a_minute_and_a_waiting_question_does_not_keep_it() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (_host, awake) = serving(&f);
    set_keep_awake_on(&f.prefs, true);
    claude(&f, "C:\\work");
    f.step(1_000);
    assert_eq!(awake.taken(), 0, "an idle agent holds nothing");
    f.say("C:\\work", W);
    until(&f, "the hold", |_| awake.held() == 1);
    f.say("C:\\work", D);
    until(&f, "the end of the turn", |f| !f.working(0));
    f.step(30_000);
    assert_eq!(awake.held(), 1, "between two turns");
    f.say("C:\\work", W);
    until(&f, "the next turn", |f| f.working(0));
    f.step(40_000);
    assert_eq!(
        (awake.held(), awake.taken()),
        (1, 1),
        "the same hold, past the first turn's minute"
    );
    // The turn ended at most 50 ms (one step of `until`) before each of these; `awake_grace` holds the exact minute.
    f.say("C:\\work", D);
    until(&f, "the second end", |f| !f.working(0));
    f.step(59_000);
    assert_eq!(awake.held(), 1);
    f.step(1_000);
    assert_eq!(awake.held(), 0, "a minute after the last work");
    f.say("C:\\work", W);
    until(&f, "the hold again", |_| awake.held() == 1);
    f.say("C:\\work", Q);
    until(&f, "the question", |f| {
        f.in_set("question", 0) && !f.working(0)
    });
    f.step(59_000);
    assert_eq!(awake.held(), 1);
    f.step(1_000);
    assert_eq!(awake.held(), 0, "a question that waits keeps nothing awake");
}

/// Rule 296 (amended 2026-12-25): the switch turned off lets go at once, in a turn or in the minute after one, but never
/// of a remote session at work, whose own end then lets go with no minute, as before the switch.
#[test]
fn turning_the_switch_off_lets_go_at_once_but_never_of_a_remote_session() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (_host, awake) = serving(&f);
    let switch = |on: bool| {
        set_keep_awake_on(&f.prefs, on);
        f.pump();
    };
    claude(&f, "C:\\work");
    switch(true);
    f.say("C:\\work", W);
    until(&f, "the hold", |_| awake.held() == 1);
    switch(false);
    assert_eq!(awake.held(), 0, "off during the work");
    switch(true);
    assert_eq!(awake.held(), 1);
    f.say("C:\\work", D);
    until(&f, "the end of the turn", |f| !f.working(0));
    assert_eq!(awake.held(), 1, "its minute");
    switch(false);
    assert_eq!(awake.held(), 0, "off in the minute");
    switch(true);
    assert_eq!(awake.held(), 0, "the old minute is gone");

    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", W);
    until(&f, "the remote session's hold", |_| awake.held() == 1);
    let taken = awake.taken();
    switch(false);
    assert_eq!(
        (awake.held(), awake.taken()),
        (1, taken),
        "the remote session keeps the hold it has"
    );
    f.say("C:\\there", D);
    until(&f, "its end", |f| !working(f, &id));
    assert_eq!(awake.held(), 0, "with the switch off there is no minute");
}

/// Rule 296 (amended 2026-12-25): a remote tab's agent works on another machine, which keeps itself awake: it never holds
/// this one, the switch on or not.
#[test]
fn a_remote_tabs_work_never_holds_this_machine() {
    use flare_term::remote_pty::HostStatus;
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (_host, awake) = serving(&f);
    set_keep_awake_on(&f.prefs, true);
    let id = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, false);
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&id)
        .expect("remote")
        .clone();
    live.set_status(HostStatus {
        state: "working".into(),
        agent: Some("claude".into()),
        ..HostStatus::default()
    });
    f.ctl.borrow_mut().host_wake();
    f.pump();
    assert!(working(&f, &id) && f.ctl.borrow_mut().hub_mut().agent_here(&id));
    f.ctl.borrow_mut().refresh();
    assert_eq!(awake.taken(), 0, "its own host stays awake for it");
    claude(&f, "C:\\work");
    f.say("C:\\work", W);
    until(&f, "an agent here holds", |_| awake.held() == 1);
}

/// Rule 1392: the host holds App Nap off from the first remote viewer that follows one of its tabs to the last one gone,
/// one hold for all of them, and holds no sleep off for it (only work does, rule 1302).
#[test]
fn the_host_holds_app_nap_off_while_a_remote_viewer_follows_a_tab() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    let (host, awake) = serving(&f);
    let nap = flare_win::app_nap::FakeNoNap::new();
    f.ctl.borrow_mut().set_no_nap(Arc::new(nap.clone()));
    let id = hidden(&f, "C:\\there");
    assert_eq!(nap.held(), 0, "a session nobody follows holds nothing");
    attach(&f, &id, 7, None);
    assert_eq!(nap.held(), 1, "the first follower");
    assert!(f.ctl.borrow().holds_no_nap());
    attach(&f, &id, 8, None);
    assert_eq!(
        (nap.held(), nap.taken()),
        (1, 1),
        "one hold for every follower"
    );
    assert_eq!(awake.held(), 0, "following holds no sleep off");
    assert!(host.gone(7).is_empty(), "one viewer still follows");
    assert_eq!(nap.held(), 1);
    assert_eq!(host.gone(8), std::slice::from_ref(&id));
    ask(&f, CtlOp::RemoteRelease { tab: id.clone() }).expect("the release");
    assert_eq!(nap.held(), 0, "the last follower went");
    assert!(!f.ctl.borrow().holds_no_nap());
}

/// Rule 1302: the quit ask counts a hidden session at work and names it "<folder> (for <opener>)".
#[test]
fn the_quit_ask_names_a_working_hidden_session_for_its_opener() {
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    f.say("C:\\there", W);
    until(&f, "the work", |f| working(f, &id));
    let d = f.ctl.borrow_mut().on_close_requested();
    assert!(matches!(d, crate::appctl::CloseDecision::KeepOpen));
    let (_, body, _) = f.ctl.borrow().ask_text().expect("the quit ask");
    // The body is markdown: its parentheses come escaped.
    assert!(
        body.replace('\\', "").contains("there (for Mac Mini)"),
        "{body}"
    );
}

/// Rule 1302 (Max 2026-11-19): a hidden session's agent cannot put anything on this screen: a panel, a text, a badge or
/// the browser answer `unavailable` naming the opener, and nothing in front moves. Its hooks' `panel.state`, its own
/// `tabs.list` and its folder still answer.
#[test]
fn a_hidden_tabs_agent_cannot_open_a_panel_or_front_the_window() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    let refused = [
        CtlOp::ShowText {
            tab: id.clone(),
            text: "hi".into(),
            title: None,
        },
        CtlOp::BrowserOpen {
            agent: true,
            tab: id.clone(),
            url: "https://example.com/".into(),
        },
        CtlOp::BadgeSet {
            tab: id.clone(),
            source: flare_tabs::decor::Source::Agent,
            key: "k".into(),
            icon: "star".into(),
            tip: "t".into(),
            tone: flare_tabs::decor::Tone::Ink,
            generation: 0,
            own: true,
        },
        CtlOp::PanelClose { tab: id.clone() },
    ];
    for op in refused {
        let what = format!("{op:?}");
        let e = ask(&f, op).expect_err(&what);
        assert_eq!(e.code, flare_ctl::code::UNAVAILABLE, "{what}");
        assert!(e.message.contains("shows on Mac Mini"), "{}", e.message);
    }
    assert_eq!(f.front(), sidebar[0], "nothing in front moved");
    assert!(f.ctl.borrow().panel_snap(&id).is_none_or(|s| !s.open));
    let st = ask(
        &f,
        CtlOp::PanelState {
            tab: id.clone(),
            cwd: Some("C:\\there\\sub".into()),
            tool: false,
        },
    )
    .expect("its hooks' panel.state");
    assert_eq!(st["open"], false);
    assert_eq!(
        f.ctl.borrow().hub().agent_folder(&id),
        Some("C:\\there\\sub")
    );
    let own = ask(
        &f,
        CtlOp::Tabs {
            own: Some(id.clone()),
        },
    )
    .expect("its own tab");
    assert_eq!(own["tabs"][0]["id"], id.as_str());
    assert_eq!(own["tabs"][0]["active"], false);
    let cwd = ask(&f, CtlOp::TabCwd { tab: id.clone() }).expect("its folder");
    assert_eq!(cwd["cwd"], "C:\\there");
    // Its agent's `open.remote` would put a tab on this screen: refused too; `flare open --on` (no caller) is not.
    let e = ask(
        &f,
        CtlOp::OpenRemote {
            machine: "mac".into(),
            folder: "/Users/max".into(),
            resume: None,
            front: false,
            caller: Some(id.clone()),
        },
    )
    .expect_err("an open from the hidden session");
    assert_eq!(e.code, flare_ctl::code::UNAVAILABLE);
    assert!(e.message.contains("shows on Mac Mini"), "{}", e.message);
    // Nor a new Claude here (`flare open <folder> --claude`, rule 1827).
    let e = ask(
        &f,
        CtlOp::OpenClaude {
            folder: "C:\\p".into(),
            first: flare_shells::first::FirstStart::new("C:\\p", true, None).unwrap(),
            shell: "pwsh".into(),
            front: false,
            caller: Some(id.clone()),
            claim: std::sync::Arc::default(),
        },
    )
    .expect_err("a new Claude from the hidden session");
    assert!(e.message.contains("shows on Mac Mini"), "{}", e.message);
    assert_eq!(f.ids(), sidebar, "no tab opened here");
}

/// The ops a plugin may aim at a tab it named, on `tab`; `own` says whether it called with that tab's own token.
fn named_ops(tab: &str, own: bool) -> Vec<CtlOp> {
    let plugin = flare_tabs::decor::Source::Plugin("p".into());
    vec![
        CtlOp::BadgeSet {
            tab: tab.into(),
            source: plugin.clone(),
            key: "k".into(),
            icon: "star".into(),
            tip: "t".into(),
            tone: flare_tabs::decor::Tone::Ink,
            generation: 0,
            own,
        },
        CtlOp::ProgressSet {
            tab: tab.into(),
            source: plugin,
            key: "k".into(),
            value: Some(0.5),
            label: String::new(),
            generation: 0,
            own,
        },
        CtlOp::ShowMod {
            tab: tab.into(),
            mod_id: "p".into(),
            own,
            generation: 0,
        },
        CtlOp::BarShow {
            plugin: "p".into(),
            tab: tab.into(),
            generation: 0,
            own,
        },
        CtlOp::FillPage {
            tab: tab.into(),
            own,
        },
        CtlOp::Fill {
            plugin: "p".into(),
            plugin_name: "P".into(),
            tab: tab.into(),
            login_name: "x".into(),
            login_uris: vec!["https://example.com/".into()],
            values: flare_mods::fill::Values::default(),
            via_call: false,
            generation: 0,
            own,
        },
    ]
}

/// Rule 1306: a plugin that names a hidden session in a badge, progress, panel, bar or fill call gets the very answer a
/// tab that does not exist gets, byte for byte, so it learns neither that the session exists nor its opener's name.
/// Only a call made with the session's own token hears `unavailable` naming the opener.
#[test]
fn a_plugin_naming_a_hidden_tab_hears_what_an_unknown_tab_hears() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    for (on_hidden, on_unknown) in named_ops(&id, false)
        .into_iter()
        .zip(named_ops("no-such-tab", false))
    {
        let what = format!("{on_hidden:?}");
        let e = ask(&f, on_hidden).expect_err(&what);
        let unknown = ask(&f, on_unknown).expect_err(&what);
        assert_eq!(e, unknown, "{what}");
        assert!(!e.message.contains("Mac Mini"), "{what}: {}", e.message);
    }
    // The first two reach the tab check first: the plain `no_tab`.
    for op in named_ops(&id, false).into_iter().take(2) {
        assert_eq!(
            ask(&f, op).unwrap_err(),
            flare_ctl::CtlError::new(flare_ctl::code::NO_TAB, "that tab is closed")
        );
    }
    // Its own token: `unavailable`, naming the opener.
    for op in named_ops(&id, true) {
        let what = format!("{op:?}");
        let e = ask(&f, op).expect_err(&what);
        assert_eq!(e.code, flare_ctl::code::UNAVAILABLE, "{what}");
        assert!(e.message.contains("shows on Mac Mini"), "{}", e.message);
    }
    assert!(!f.ctl.borrow().has_decor(&id));
    assert_eq!(f.ids(), sidebar);
}

/// Rule 1302: plugins never see a hidden session: `tabs.list` for a plugin with `tabs` (and the `tabs` and `agent`
/// events built from it) and `tabs.list` of every tab leave it out.
#[test]
fn plugins_tabs_list_and_events_leave_hidden_sessions_out() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    claude_in(&f, &id, "C:\\there");
    let facts: Vec<String> = f
        .ctl
        .borrow()
        .tab_facts()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(facts, sidebar);
    let wide = ask(&f, CtlOp::TabsWide { questions: true }).expect("tabs.list wide");
    assert_eq!(wide["tabs"].as_array().unwrap().len(), 1);
    let all = ask(&f, CtlOp::Tabs { own: None }).expect("tabs.list");
    assert!(
        all["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["id"] != id.as_str())
    );
    assert!(
        f.ctl.borrow().dictation_tabs().iter().all(|t| t.tab != id),
        "dictation never routes words to it"
    );
}

/// Rule 1302: a hidden session whose shell ends goes: no session is kept with no shell, its followers hear `no_tab`,
/// and nothing of it is saved.
#[test]
fn a_hidden_session_whose_shell_ends_goes() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    let (host, _) = serving(&f);
    let id = hidden(&f, "C:\\there");
    attach(&f, &id, 2, Some("Mac Studio"));
    assert_eq!(
        f.ctl.borrow().model().hidden_of(&id).unwrap().opener,
        "Mac Studio",
        "the attach renames the opener"
    );
    f.shell("C:\\there").exit(0);
    f.pump_until("the session gone", |f| hidden_ids(f).is_empty());
    assert!(!host.is_followed(&id));
    assert_eq!(f.ids(), sidebar);
    assert!(f.ctl.borrow().model().saved().hidden.is_empty());
}

/// A Claude tab in `cwd` of the sidebar, idle.
fn claude(f: &Fx, cwd: &str) {
    f.say(cwd, &title(T_IDLE));
    f.pump_until("the agent", |f| {
        let id = f.ids()[f.cwds().iter().position(|c| c == cwd).unwrap()].clone();
        f.ctl.borrow_mut().hub_mut().agent_here(&id)
    });
}

/// Rule 1302: a hidden session whose shell never starts goes, so its opener hears `no_tab` instead of waiting for it.
#[test]
fn a_hidden_session_whose_shell_never_starts_goes() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    f.sp.fail_next_spawn();
    ask(
        &f,
        CtlOp::RemoteOpen {
            folder: "C:\\there".into(),
            resume: None,
            open_id: None,
            opener: Some("Mac Mini".into()),
        },
    )
    .expect("the open answers");
    f.pump_until("the session gone", |f| hidden_ids(f).is_empty());
    assert_eq!(f.ids(), sidebar);
}

/// Rules 1302 and 1286 through the window: a hidden session saved in `tabs.json` comes back hidden (no placeholder,
/// no sidebar row), at its opener's saved size and remote-sized, resuming its used Claude session; `remote.status` lists
/// it with its opener; and its question rings nowhere here.
#[test]
fn a_restored_hidden_session_comes_back_hidden_at_its_size_and_resumed() {
    let lookup = FixedSessions::new(&[SESSION_A]);
    let l: Arc<dyn SessionLookup> = lookup.clone();
    let f = Fx::with(
        Opts {
            saved: vec![("C:\\p", None)],
            hidden: vec![flare_tabs::restore::SavedHidden {
                cwd: "C:\\h".into(),
                agent: Some(AgentKind::Claude),
                session: Some(SESSION_A.into()),
                opener: "Mac Mini".into(),
                open_id: Some("o-1".into()),
                size: Some((61, 19)),
                accounts: Vec::new(),
            }],
            lookup: Some(l),
            shells: Some(vec![resume_pwsh()]),
            ..Opts::default()
        },
        |_| {},
    );
    set_notify_ask_on(&f.prefs, true);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    serving(&f);
    assert_eq!(f.rows(), 1, "no placeholder for the hidden session");
    AppCtl::start_restore(&f.ctl);
    f.pump_until("the restore", |f| f.ctl.borrow().model().restore_done());
    // Wait for these two by folder: the home shell can be made first, so a count of two is not yet the hidden one.
    f.pump_until("both shells", |f| {
        let made = f.sp.made();
        ["C:\\p", "C:\\h"]
            .iter()
            .all(|c| made.iter().any(|m| m.spec().cwd == *c))
    });
    assert_eq!(f.rows(), 1, "still one row");
    let ids = hidden_ids(&f);
    assert_eq!(ids.len(), 1);
    let id = ids[0].clone();
    assert_eq!(
        env_of(&f.shell("C:\\h"), "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_A),
        "its used session is resumed"
    );
    assert_eq!(
        f.ctl.borrow().handle_of(&id).expect("a handle").size(),
        (61, 19),
        "the opener's saved size"
    );
    let v = ask(&f, CtlOp::RemoteStatus).expect("status");
    assert_eq!(v["tabs"][0]["tab"], id.as_str());
    assert_eq!(v["tabs"][0]["sized"], "viewer");
    {
        let c = f.ctl.borrow();
        let h = c.model().hidden_of(&id).unwrap();
        assert_eq!(
            (h.opener.as_str(), h.open_id.as_deref()),
            ("Mac Mini", Some("o-1"))
        );
    }
    // Rule 1307: its opener finds it under its new id by the open id it saved.
    let v = ask(
        &f,
        CtlOp::RemoteFind {
            open_id: "o-1".into(),
        },
    )
    .expect("found");
    assert_eq!(v["tab"], id.as_str());
    f.say("C:\\h", &title(T_IDLE));
    f.say("C:\\h", Q);
    until(&f, "the question", |f| {
        let v = ask(f, CtlOp::RemoteStatus).expect("status");
        v["tabs"][0]["state"] == "question"
    });
    for _ in 0..10 {
        f.step(100);
    }
    assert!(got.borrow().is_empty(), "no notification here");
    assert!(
        f.badge.last().is_none_or(|b| b.0.is_none()),
        "no badge here"
    );
}

/// Rule 1307: `remote.find` answers only for a hidden session's open id. Before this window restored its saved tabs it
/// is a passing `unavailable` (a session that will come back is not in the list yet); after, an unknown id, a sidebar
/// tab and a session whose shell ended are `no_tab`; it never opens anything and never moves the sidebar.
#[test]
fn remote_find_answers_only_for_a_hidden_sessions_open_id() {
    let f = Fx::new();
    serving(&f);
    let find = |f: &Fx, o: &str| {
        ask(
            f,
            CtlOp::RemoteFind {
                open_id: o.to_string(),
            },
        )
    };
    let e = find(&f, "o-1").expect_err("not restored yet");
    assert_eq!(e.code, flare_ctl::code::UNAVAILABLE);
    AppCtl::start_restore(&f.ctl);
    f.pump_until("the restore", |f| f.ctl.borrow().model().restore_done());
    let sidebar = f.tabs(&["C:\\work"]);
    let id = open_from(&f, "C:\\there", Some("Mac Mini"), Some("o-1"));
    let other = open_from(&f, "C:\\else", Some("Mac Mini"), None);
    let v = find(&f, "o-1").expect("found");
    assert_eq!(v, serde_json::json!({"tab": id}));
    for o in ["o-2", sidebar[0].as_str(), other.as_str()] {
        let e = find(&f, o).expect_err(o);
        assert_eq!(e.code, flare_ctl::code::NO_TAB, "{o}");
    }
    assert_eq!(f.ids(), sidebar, "the sidebar is as it was");
    assert_eq!(hidden_ids(&f).len(), 2, "nothing opened");
    // The session's shell ends on this machine: its opener's find hears `no_tab` (rule 1308's line there).
    f.shell("C:\\there").exit(0);
    f.pump_until("the session gone", |f| !hidden_ids(f).contains(&id));
    let e = find(&f, "o-1").expect_err("ended");
    assert_eq!(e.code, flare_ctl::code::NO_TAB);
}

/// Rule 1317: Claude Code's AskUserQuestion menu on a hidden session, clicked from its opener. Before the program asks
/// for mouse reports a click writes nothing; once it asks (1000 and SGR 1006, as Claude Code does), the click on the
/// option's row reaches the shell as the press and release the program reads, and nothing else.
#[test]
fn a_click_from_the_opener_picks_an_option_in_the_hidden_sessions_menu() {
    use flare_term::handle::{RemoteIntent, RemoteMouse, RemoteMouseAct};
    use flare_term::mouse_report::{MouseButton, MouseMods};
    let f = Fx::new();
    f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    attach(&f, &id, 4, None);
    let click = |act| {
        RemoteIntent::Mouse(RemoteMouse {
            act,
            button: Some(MouseButton::Left),
            col: 4,
            row: 3,
            mods: MouseMods::default(),
        })
    };
    let pick = || {
        ask(
            &f,
            CtlOp::RemoteInput {
                tab: id.clone(),
                intents: vec![click(RemoteMouseAct::Press), click(RemoteMouseAct::Release)],
                question: None,
            },
        )
        .expect("the input")
    };
    let shell = f.shell("C:\\there");
    let before = shell.written();
    let v = pick();
    assert_eq!(v["typed"], 0, "no mouse mode: nothing is written");
    assert_eq!(shell.written(), before);
    f.say(
        "C:\\there",
        "\x1b[?1000h\x1b[?1006hWhich one?\r\n\r\n  1. Red\r\n  2. Blue\r\n",
    );
    f.pump_until("the mouse mode", |f| {
        f.ctl
            .borrow()
            .handle_of(&id)
            .is_some_and(|h| h.mode().sgr_mouse)
    });
    let v = pick();
    assert_eq!(v["typed"], 2);
    let want = b"\x1b[<0;5;4M\x1b[<0;5;4m";
    f.pump_until("the click", |_| {
        shell.written().len() >= before.len() + want.len()
    });
    assert_eq!(&shell.written()[before.len()..], want);
}

/// Rule 1581: `remote.compact` compacts a hidden session's Claude with this window's own runner: "/compact" only into an
/// idle Claude's empty box (`ok`), its Enter only once the box echoes it; `not_claude` with no Claude there; `busy`
/// while it works, with nothing typed; `no_tab` for a sidebar tab. Its status says the context and, by saying it, that it
/// answers `remote.compact`.
#[test]
fn a_remote_compact_types_compact_into_a_hidden_claude_only_at_rest() {
    let f = Fx::new();
    let sidebar = f.tabs(&["C:\\work"]);
    serving(&f);
    let id = hidden(&f, "C:\\there");
    let compact = |tab: &str| ask(&f, CtlOp::RemoteCompact { tab: tab.into() });
    let e = compact(&sidebar[0]).expect_err("a sidebar tab");
    assert_eq!(e.code, flare_ctl::code::NO_TAB);
    assert_eq!(compact(&id).expect("an answer")["result"], "not_claude");
    let v = ask(&f, CtlOp::RemoteStatus).expect("the status");
    assert_eq!(v["tabs"][0]["context"], Value::Null, "said, and not known");
    claude_in(&f, &id, "C:\\there");
    ask(
        &f,
        CtlOp::UsageReport {
            tab: id.clone(),
            report: crate::usage_feed::Report::default(),
            context: crate::usage_feed::ContextNews::Used(62.4),
            about: Default::default(),
        },
    )
    .expect("the report");
    let v = ask(&f, CtlOp::RemoteStatus).expect("the status");
    assert_eq!(v["tabs"][0]["context"], 62);
    let boxed = |text: &str| {
        let rule = "\u{2500}".repeat(40);
        f.say(
            "C:\\there",
            &format!("\r\n{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  auto mode on"),
        );
    };
    boxed("");
    let shell = f.shell("C:\\there");
    let before = shell.written().len();
    assert_eq!(compact(&id).expect("an answer")["result"], "ok");
    until(&f, "/compact", |_| {
        shell.written()[before..].starts_with(b"/compact")
    });
    boxed("/compact");
    until(&f, "the Enter", |_| {
        &shell.written()[before..] == b"/compact\r"
    });
    // At work: busy, and nothing more is typed.
    f.say("C:\\there", W);
    until(&f, "the work", |f| working(f, &id));
    let typed = shell.written().len();
    assert_eq!(compact(&id).expect("an answer")["result"], "busy");
    for _ in 0..10 {
        f.step(100);
    }
    assert_eq!(shell.written().len(), typed, "nothing typed while it works");
}

/// Rules 1613 to 1615 in the viewer's window: a remote tab that showed work shows none once its machine is silent, and no
/// Finished mark; the long silence is one notification, the questions' switch off or not, and none while a tab of that
/// machine is in view; the machine's next word is the tab's state again.
#[test]
fn a_silent_machines_tab_shows_no_old_work_and_is_told_once() {
    use flare_term::remote_pty::{HostStatus, RemoteLive};
    let f = Fx::new();
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    f.tabs(&["C:\\work"]);
    let open = || {
        f.ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/p", None, false)
    };
    let (id, other) = (open(), open());
    let live = |id: &str| -> RemoteLive {
        f.ctl
            .borrow()
            .model()
            .remote_live(id)
            .expect("remote")
            .clone()
    };
    let says = |state: &str| {
        live(&id).set_status(HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            ..HostStatus::default()
        });
        f.ctl.borrow_mut().host_wake();
    };
    let done = |id: &str| {
        f.ctl
            .borrow_mut()
            .hub_mut()
            .indicator()
            .done_ids()
            .contains(id)
    };
    says("working");
    assert!(working(&f, &id));
    // A status from before the silence that the window has not read yet goes with it.
    live(&id).set_status(HostStatus {
        state: "question".into(),
        ..HostStatus::default()
    });
    for t in [&id, &other] {
        assert!(live(t).set_silent(true));
    }
    f.ctl.borrow_mut().host_wake();
    for _ in 0..40 {
        f.step(100);
    }
    assert!(!working(&f, &id), "the old state is gone");
    assert!(!done(&id), "and nobody said the work ended");
    assert!(f.ctl.borrow_mut().hub_mut().question_tabs().is_empty());
    assert!(got.borrow().is_empty());

    live(&id).tell_silence();
    f.ctl.borrow_mut().host_wake();
    f.ctl.borrow_mut().host_wake();
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
    assert_eq!(got.borrow()[0].tab, id);
    assert_eq!(got.borrow()[0].title, "mac is not responding");

    // It answers: working still, then done while nobody looks.
    live(&id).set_silent(false);
    says("working");
    assert!(working(&f, &id));
    live(&id).set_silent(true);
    f.ctl.borrow_mut().host_wake();
    live(&id).set_silent(false);
    says("done");
    assert!(
        !working(&f, &id) && done(&id),
        "the work that ended meanwhile"
    );

    // Another tab of the machine is in view: its own line says it.
    f.ctl.borrow_mut().on_focus(true);
    f.visit(1);
    live(&id).set_silent(true);
    live(&id).tell_silence();
    f.ctl.borrow_mut().host_wake();
    assert_eq!(got.borrow().len(), 1);
}

/// Rules 206 and 1614: a tab has one notification. "<machine> is not responding" on a tab whose question had one takes
/// that one's place, and stays when the silence takes the question down. A question that ends in another way still takes
/// its own back.
#[test]
fn a_machines_silence_notification_is_not_taken_back_with_the_question_it_replaced() {
    use flare_term::remote_pty::HostStatus;
    let f = Fx::new();
    set_notify_ask_on(&f.prefs, true);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let back: Rc<RefCell<Vec<String>>> = Rc::default();
    {
        let mut c = f.ctl.borrow_mut();
        let sink = Rc::clone(&got);
        c.set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
        let sink = Rc::clone(&back);
        c.set_withdraw_sink(Rc::new(move |t: &str| {
            sink.borrow_mut().push(t.to_string());
        }));
    }
    f.tabs(&["C:\\work"]);
    let id = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, false);
    f.visit(0);
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&id)
        .expect("remote")
        .clone();
    let says = |state: &str, question: Option<&str>| {
        live.set_status(HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            question: question.map(str::to_string),
            ..HostStatus::default()
        });
        f.ctl.borrow_mut().host_wake();
    };
    let asks = || f.ctl.borrow_mut().hub_mut().question_tabs() == [id.as_str()];
    says("working", None);
    says("question", Some("Which one?"));
    until(&f, "the first question", |_| got.borrow().len() == 1);
    says("working", None);
    until(&f, "the first one taken back", |_| {
        !back.borrow().is_empty()
    });
    assert_eq!(*back.borrow(), std::slice::from_ref(&id));
    says("question", Some("And now?"));
    until(&f, "the second question", |_| got.borrow().len() == 2);
    assert!(asks());

    // Both at one wake: the message comes before the window has read that the question is gone.
    live.set_silent(true);
    live.tell_silence();
    f.ctl.borrow_mut().host_wake();
    until(&f, "the question down", |_| !asks());
    for _ in 0..10 {
        f.step(100);
    }
    let all = got.borrow().clone();
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(
        (&all[2].tab, all[2].title.as_str()),
        (&id, "mac is not responding")
    );
    assert_eq!(back.borrow().len(), 1, "the machine's message stays");
}
