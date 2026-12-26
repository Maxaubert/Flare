//! Issue #61 through the real controller: `sessions.list` answers the person's shell with every tab and an agent's tab
//! with itself only.

use super::*;
use crate::ctl_app::CtlOp;
use serde_json::{Value, json};

/// Two plain tabs and one whose saved Claude comes back.
fn fx() -> Fx {
    let lookup = FixedSessions::new(&[]);
    fx_with(Opts {
        saved: vec![
            ("C:\\a", None),
            ("C:\\b", None),
            ("C:\\c", Some(AgentKind::Claude)),
        ],
        saved_sessions: vec![None, None, Some("new")],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    })
}

fn list(f: &Fx, caller: Option<&str>) -> Result<Value, flare_ctl::CtlError> {
    f.ctl.borrow_mut().ctl_op(CtlOp::SessionsList {
        caller: caller.map(str::to_string),
    })
}

fn names(v: &Value) -> Vec<&str> {
    v["tabs"]
        .as_array()
        .expect("tabs")
        .iter()
        .map(|t| t["name"].as_str().expect("a name"))
        .collect()
}

#[test]
fn it_is_busy_until_the_saved_tabs_are_back() {
    let f = fx();
    assert_eq!(list(&f, None).unwrap_err().code, flare_ctl::code::BUSY);
    f.start_restore_and_wait();
    let v = list(&f, None).unwrap();
    assert_eq!(v["version"], json!(1));
    assert_eq!(v["scope"], "all");
    assert_eq!(names(&v), ["a", "b", "c"]);
}

#[test]
fn the_person_s_shell_sees_every_tab_and_an_agent_s_tab_only_itself() {
    let f = fx();
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    let ids = f.ids();
    f.say("C:\\a", TITLE_IDLE);
    f.say("C:\\a", &osc_session(SID_A));
    f.tick_until("the working Claude", |f| {
        let c = f.ctl.borrow();
        c.hub
            .listed_state(&ids[0])
            .is_some_and(|s| s.0 == "working")
            && c.hub.claude_session(&ids[0]) == Some(SID_A)
    });

    // Asked for outside every tab, and in a tab with no agent: the person.
    for caller in [None, Some(ids[1].as_str())] {
        let v = list(&f, caller).unwrap();
        assert_eq!(v["scope"], "all", "{caller:?}");
        assert_eq!(names(&v), ["a", "b", "c"], "{caller:?}");
        let (a, b) = (&v["tabs"][0], &v["tabs"][1]);
        assert_eq!(a["folder"], "C:\\a");
        assert_eq!(a["agent"], "claude");
        assert_eq!(a["session"], SID_A);
        assert_eq!(a["state"], "working");
        assert_eq!(a["machine"], Value::Null);
        assert_eq!(b["agent"], Value::Null);
        assert_eq!(b["session"], Value::Null);
        assert_eq!(b["state"], "none");
    }

    let v = list(&f, Some(&ids[0])).unwrap();
    assert_eq!(v["scope"], "own");
    assert_eq!(names(&v), ["a"]);
    // A tab whose saved Claude is still coming back is an agent's tab too.
    let v = list(&f, Some(&ids[2])).unwrap();
    assert_eq!(v["scope"], "own");
    assert_eq!(names(&v), ["c"]);

    let gone = list(&f, Some("no-such-tab")).unwrap_err();
    assert_eq!(gone.code, flare_ctl::code::NO_TAB);
}
