//! The live account switch in the real window controller (rules 1660 to 1667): fake shells and the accounts' fake
//! door. No relay port, real program, login or home is touched.

use super::claude_sessions_tests::*;
use super::*;

const URL: &str = "http://127.0.0.1:4545";

/// The sample's accounts with the relay on, read at start through the window's own queue.
fn with_live_accounts(f: &Fx) -> Arc<crate::accounts::FakeIo> {
    let io = Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.set_no_login("claude", "5be0a7c4");
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
    hub.borrow_mut()
        .set_relay(Some(crate::claude_relay::env_for(URL)));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the accounts", |f| {
        f.ctl
            .borrow()
            .accounts_hub()
            .is_some_and(|h| h.borrow().signed_in("claude", "3fa9c2d1"))
    });
    io
}

fn active(f: &Fx) -> String {
    f.ctl
        .borrow()
        .accounts_hub()
        .map(|h| h.borrow().store().active_id("claude").to_string())
        .unwrap_or_default()
}

/// Rules 1660 and 1662: a tab from before the relay moves once the old way and comes back with the relay's variables;
/// a tab with them is never ended for a switch, and the toast says the tabs follow, with Undo.
#[test]
fn a_live_switch_never_ends_a_relay_tab_and_moves_an_old_one_once() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.open_tabs(&["C:\\old"]);
    idle_claude(&f, "C:\\old");
    let io = with_live_accounts(&f);
    // The tab from before the relay moves once to get its variables.
    f.pump_until("old's exit", |f| written(f, "C:\\old") == "/exit");
    boxed(&f, "C:\\old", "/exit");
    later(&f, crate::claude_sessions::ENTER_AFTER_MS);
    f.pump_until("old's Enter", |f| written(f, "C:\\old") == "/exit\r");
    prompt(&f, "C:\\old");
    f.pump_until("old's new shell", |f| f.made_with("C:\\old").len() == 2);
    let again = &f.made_with("C:\\old")[1];
    assert_eq!(env_var(again, "ANTHROPIC_BASE_URL").as_deref(), Some(URL));
    assert_eq!(
        env_var(again, "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL").as_deref(),
        Some("1")
    );
    assert!(env_var(again, "CLAUDE_CONFIG_DIR").is_none());
    // A tab opened now has the relay's variables.
    f.open_tabs(&["C:\\new"]);
    idle_claude(&f, "C:\\new");
    assert_eq!(
        env_var(&f.made_with("C:\\new")[0], "ANTHROPIC_BASE_URL").as_deref(),
        Some(URL)
    );
    // A pick: the live login is switched, the store follows, and no tab is ended.
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    assert!(io.calls().iter().any(|c| c == "make-live claude 3fa9c2d1"));
    later(&f, 2_000);
    assert!(
        !written(&f, "C:\\new").contains("/exit"),
        "a relay tab is never ended"
    );
    assert_eq!(f.made_with("C:\\new").len(), 1);
    assert_eq!(
        f.made_with("C:\\old").len(),
        2,
        "the moved tab is not moved again"
    );
    let toast = f.h.comp.get_account_toast().to_string();
    assert_eq!(toast, "Switched to work@company.com. Tabs follow in 35 s.");
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "Undo");
    // Undo goes back.
    f.ctl.borrow_mut().account_toast_clicked();
    f.pump_until("back", |f| active(f) == crate::accounts::DEFAULT_ID);
    assert!(io.calls().iter().any(|c| c == "make-live claude default"));
}

/// Rule 1665: a failed switch leaves the account in use and says so, with no Undo.
#[test]
fn a_failed_live_switch_says_it_is_still_on_the_account() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    let io = with_live_accounts(&f);
    *io.live_fails.lock().unwrap() = Some(crate::live_switch::Fail::OwnerUnknown);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the toast", |f| !f.h.comp.get_account_toast().is_empty());
    assert_eq!(
        f.h.comp.get_account_toast().as_str(),
        "Couldn't switch. Still on name@example.com."
    );
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "");
    assert_eq!(active(&f), crate::accounts::DEFAULT_ID);
}

/// Rule 1667: Undo pressed while another switch still runs is never dropped: it runs once that one is done.
#[test]
fn an_undo_pressed_while_a_switch_runs_still_goes_back() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    let io = with_live_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "Undo");
    // Another pick starts a switch; Undo is pressed before it is done.
    f.ctl.borrow_mut().quick_account_picked("5be0a7c4");
    f.ctl.borrow_mut().account_toast_clicked();
    f.pump_until("back to the default", |f| {
        active(f) == crate::accounts::DEFAULT_ID
            && f.ctl
                .borrow()
                .accounts_hub()
                .is_some_and(|h| !h.borrow().live_busy())
    });
    assert_eq!(
        io.live.lock().unwrap().as_str(),
        crate::accounts::DEFAULT_ID
    );
}
