//! The app keys of rule 1236 through the real controller: Ctrl+Shift+T reopens closed tabs in their places with their
//! agent resumed, Ctrl+Shift+N asks for a folder, Ctrl+Shift+R lists the linked machines, Ctrl+Shift+L opens the
//! browser panel with the address field holding the keys, Ctrl+Shift+E shows the folder in Explorer. A plain shell
//! keeps the same letters without Shift.

use flare_web::fake::FakeWeb;

use super::*;
use crate::menus_ui::NO_MACHINES;
use flare_win::openers::REVEAL_LABEL;

fn shift_ctrl_key(key: &str) -> KeyEvent {
    KeyEvent::new(key, &format!("Key{key}")).ctrl().shift()
}

fn id_in(f: &Fx, cwd: &str) -> String {
    let i = f
        .cwds()
        .iter()
        .position(|c| c == cwd)
        .unwrap_or_else(|| panic!("no tab in {cwd}"));
    f.ids()[i].clone()
}

fn three_tabs() -> Fx {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None), ("C:\\b", None), ("C:\\c", None)],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    // Each restored shell starts on its own worker. A tab closed before its worker ran never gets a shell (review
    // #32), so the tests wait for all three: closing one at once raced its start on a busy runner.
    f.pump_until("the restored shells", |f| {
        ["C:\\a", "C:\\b", "C:\\c"]
            .iter()
            .all(|cwd| !f.made_with(cwd).is_empty())
    });
    f
}

#[test]
fn ctrl_shift_t_walks_back_through_the_closed_tabs_each_in_its_place() {
    let f = three_tabs();
    let b = id_in(&f, "C:\\b");
    f.ctl.borrow_mut().request_close(&b);
    let c = id_in(&f, "C:\\c");
    f.ctl.borrow_mut().request_close(&c);
    assert_eq!(f.cwds(), ["C:\\a"]);
    assert_eq!(f.ctl.borrow().closed_tabs().len(), 2);

    assert_eq!(f.key(shift_ctrl_key("T")), KeyOutcome::Consumed);
    assert_eq!(f.cwds(), ["C:\\a", "C:\\c"], "the last closed comes first");
    assert_eq!(f.key(shift_ctrl_key("T")), KeyOutcome::Consumed);
    assert_eq!(
        f.cwds(),
        ["C:\\a", "C:\\b", "C:\\c"],
        "back in its old place"
    );
    let front = f.ctl.borrow().front_id().unwrap();
    assert_eq!(front, id_in(&f, "C:\\b"), "the reopened tab is in front");
    let t = Instant::now();
    while f.made_with("C:\\b").len() < 2 && t.elapsed() < Duration::from_secs(15) {
        f.pump();
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code waits for the spawn
    }
    let made: Vec<String> = f.sp.made().iter().map(|m| m.spec().cwd.clone()).collect();
    assert_eq!(
        f.made_with("C:\\b").len(),
        2,
        "a new shell for it: {made:?}"
    );

    // Nothing left to reopen: the key is still the app's, and nothing opens.
    assert_eq!(f.key(shift_ctrl_key("T")), KeyOutcome::Consumed);
    assert_eq!(f.cwds().len(), 3);
    // Ctrl+T without Shift is still a new tab.
    assert_eq!(
        f.key(KeyEvent::new("t", "KeyT").ctrl()),
        KeyOutcome::Consumed
    );
    assert_eq!(f.cwds().len(), 4);
}

#[test]
fn the_settings_tab_is_never_kept_as_a_closed_tab() {
    let f = three_tabs();
    f.ctl.borrow_mut().toggle_settings();
    let settings = f.ctl.borrow().front_id().unwrap();
    f.ctl.borrow_mut().close_now(&settings);
    assert!(f.ctl.borrow().closed_tabs().is_empty());
}

#[test]
fn a_closed_claude_tab_comes_back_with_its_session_and_codex_with_its_own_resume() {
    let lookup = FixedSessions::new(&[SESSION_A, SESSION_B]);
    let f = fx_with(Opts {
        saved: vec![
            ("C:\\p", None),
            ("C:\\c", Some(AgentKind::Claude)),
            ("C:\\x", Some(AgentKind::Codex)),
        ],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.pump_until("the spawns", |f| {
        ["C:\\c", "C:\\x"]
            .iter()
            .all(|cwd| !f.made_with(cwd).is_empty())
    });
    let c = id_in(&f, "C:\\c");
    f.ctl.borrow_mut().close_now(&c);
    let x = id_in(&f, "C:\\x");
    f.ctl.borrow_mut().close_now(&x);
    let kept = f.ctl.borrow().closed_tabs().to_vec();
    assert_eq!(kept[0].agent, Some(AgentKind::Claude));
    assert_eq!(kept[1].agent, Some(AgentKind::Codex));

    // Codex first (closed last): `codex resume --last` in its folder.
    f.key(shift_ctrl_key("T"));
    f.pump_until("codex again", |f| f.made_with("C:\\x").len() == 2);
    let codex = &f.made_with("C:\\x")[1];
    assert!(env_of(codex, "FLARE_RESUME_ID").is_none());
    assert!(
        codex
            .spec()
            .args
            .last()
            .is_some_and(|a| a.ends_with("codex resume --last")),
        "{:?}",
        codex.spec().args
    );

    // Claude: the session it had (named by the resume, or found again as the newest no open tab holds).
    f.key(shift_ctrl_key("T"));
    f.pump_until("claude again", |f| f.made_with("C:\\c").len() == 2);
    let claude = &f.made_with("C:\\c")[1];
    assert_eq!(
        env_of(claude, "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_A)
    );
    let back = id_in(&f, "C:\\c");
    assert_eq!(
        f.ctl.borrow().model().agent_kind(&back),
        Some(AgentKind::Claude),
        "it wears Claude's icon from the first frame"
    );
    assert_eq!(
        f.cwds(),
        ["C:\\p", "C:\\c", "C:\\x"],
        "both in their places"
    );
}

/// Rule 1286: a closed Claude tab in which nothing was sent (the hooks on, no session named) opens again as a new blank
/// Claude: plain `claude`, never the folder's newest session, and no worker looks for one.
#[test]
fn a_closed_claude_tab_never_used_comes_back_as_a_new_blank_claude() {
    let lookup = FixedSessions::new(&[SESSION_A, SESSION_B]);
    let f = fx_with(Opts {
        saved: vec![("C:\\p", None)],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\p");
    f.ctl
        .borrow_mut()
        .closed
        .push(crate::appctl::app_keys_glue::ClosedTab {
            cwd: "C:\\d".into(),
            at: 0,
            agent: Some(AgentKind::Claude),
            session: None,
            unused: true,
            machine: None,
            name: None,
            chat: None,
        });
    f.key(shift_ctrl_key("T"));
    f.pump_until("the reopened tab", |f| !f.made_with("C:\\d").is_empty());
    let made = &f.made_with("C:\\d")[0];
    assert!(env_of(made, "FLARE_RESUME_ID").is_none());
    let line = made.spec().args.last().cloned().unwrap_or_default();
    assert!(line.ends_with("; claude"), "{line}");
    assert!(!lookup.asked().contains(&"C:\\d".to_string()));
    let id = id_in(&f, "C:\\d");
    assert_eq!(
        f.ctl.borrow().model().agent_kind(&id),
        Some(AgentKind::Claude)
    );
    assert_eq!(f.ctl.borrow().model().session(&id), Some("new"));
}

#[test]
fn a_claude_tab_whose_session_was_never_named_takes_the_newest_session_no_open_tab_holds() {
    let lookup = FixedSessions::new(&[SESSION_A, SESSION_B]);
    let f = fx_with(Opts {
        saved: vec![("C:\\c", Some(AgentKind::Claude))],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\c");
    // The open tab in C:\c resumed SESSION_A, the newest: the reopened tab must not take it too.
    f.ctl
        .borrow_mut()
        .closed
        .push(crate::appctl::app_keys_glue::ClosedTab {
            cwd: "C:\\d".into(),
            at: 0,
            agent: Some(AgentKind::Claude),
            session: None,
            unused: false,
            machine: None,
            name: None,
            chat: None,
        });
    f.key(shift_ctrl_key("T"));
    f.pump_until("the reopened tab", |f| !f.made_with("C:\\d").is_empty());
    assert_eq!(
        env_of(&f.made_with("C:\\d")[0], "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_B)
    );
    assert!(lookup.asked().contains(&"C:\\d".to_string()));
    assert_eq!(f.cwds(), ["C:\\d", "C:\\c"], "back in its place");
}

#[test]
fn a_named_session_an_open_tab_took_since_is_not_resumed_twice() {
    let lookup = FixedSessions::new(&[SESSION_A, SESSION_B]);
    let f = fx_with(Opts {
        saved: vec![("C:\\c", Some(AgentKind::Claude))],
        lookup: lookup_of(&lookup),
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\c");
    // The closed tab had SESSION_A, but the open tab in C:\c resumed it since: two Claudes on one session never run.
    f.ctl
        .borrow_mut()
        .closed
        .push(crate::appctl::app_keys_glue::ClosedTab {
            cwd: "C:\\d".into(),
            at: 0,
            agent: Some(AgentKind::Claude),
            session: Some(SESSION_A.into()),
            unused: false,
            machine: None,
            name: None,
            chat: None,
        });
    f.key(shift_ctrl_key("T"));
    f.pump_until("the reopened tab", |f| !f.made_with("C:\\d").is_empty());
    assert_eq!(
        env_of(&f.made_with("C:\\d")[0], "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_B)
    );
}

#[test]
fn ctrl_shift_n_opens_the_folder_window_and_new_tab_here_a_tab_there() {
    let f = fx();
    let ports = crate::folder_here::HerePorts {
        list: Arc::new(|dir: &str| {
            Ok(crate::remote_folder::Listing {
                path: dir.to_string(),
                entries: Vec::new(),
                truncated: false,
            })
        }),
        ..crate::folder_here::HerePorts::none()
    };
    f.ctl.borrow_mut().set_here_ports(ports);
    flare_settings::new_tab::set_new_tab_folder(&f.prefs, "C:\\picked");
    f.start_restore_and_wait();
    let before = f.cwds();
    assert_eq!(f.key(shift_ctrl_key("N")), KeyOutcome::Consumed);
    assert!(f.h.comp.get_rfolder_open());
    f.pump_until("the folder", |f| f.h.comp.get_rfolder_can_open());
    f.h.comp.invoke_rfolder_open_here();
    f.pump_until("the tab there", |f| f.cwds().len() == before.len() + 1);
    assert_eq!(f.cwds().last().map(String::as_str), Some("C:\\picked"));
}

#[test]
fn the_folder_menu_shows_ctrl_shift_n_on_choose_a_folder() {
    let f = fx();
    f.start_restore_and_wait();
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    let first = f.h.comp.get_menu_rows().row_data(0).unwrap();
    assert_eq!(first.label.as_str(), CHOOSE_FOLDER);
    assert_eq!(first.hint.as_str(), "Ctrl+Shift+N");
    // A pin clicked in the menu keeps the hint.
    f.ctl.borrow_mut().menu_trailing(1);
    let first = f.h.comp.get_menu_rows().row_data(0).unwrap();
    assert_eq!(first.hint.as_str(), "Ctrl+Shift+N");
}

pub(super) fn mini() -> crate::machines::Machine {
    crate::machines::Machine {
        id: "mac".into(),
        name: "Mac Mini".into(),
        kind: Some(flare_tabs::tabs::Os::Mac),
        ssh: "mini".into(),
        user: None,
        flare: "flare".into(),
        host: None,
        port: None,
        key: None,
        known_hosts: None,
        host_key: None,
        hostname: None,
        own_name: None,
        icon: None,
    }
}

fn menu_labels_now(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_menu_rows();
    (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .map(|r| r.label.to_string())
        .collect()
}

/// Rule 1236; rule 1282: a pick opens the folder window on the machine (here no link answers: nothing is listed
/// yet), and its New tab here a tab there, in the host's home as before.
#[test]
fn ctrl_shift_r_lists_the_linked_machines_and_a_pick_opens_a_tab_there() {
    let f = fx();
    f.start_restore_and_wait();
    // None linked: the menu says so, and the note does nothing.
    assert_eq!(f.key(shift_ctrl_key("R")), KeyOutcome::Consumed);
    assert!(f.h.comp.get_menu_open());
    assert_eq!(menu_labels_now(&f), [NO_MACHINES]);
    assert!(f.h.comp.get_menu_rows().row_data(0).unwrap().disabled);
    f.ctl.borrow_mut().close_menu();

    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mini()]));
    let silent = crate::sessions_scene::Told(Arc::new(|_, _, _| {
        Err(crate::remote_link::LinkError::Down("no answer".into()))
    }));
    f.ctl.borrow_mut().set_far_links(Arc::new(silent));
    f.key(shift_ctrl_key("R"));
    assert_eq!(menu_labels_now(&f), ["Mac Mini"]);
    f.h.comp.invoke_menu_picked(0);
    assert!(!f.h.comp.get_menu_open());
    assert!(f.h.comp.get_rfolder_open(), "the folder window opens");
    f.h.comp.invoke_rfolder_open_here();
    assert!(!f.h.comp.get_rfolder_open());
    let front = f.ctl.borrow().front_id().unwrap();
    let tag = f.ctl.borrow().model().remote_of(&front).cloned();
    assert_eq!(tag.map(|t| t.id), Some("mac".to_string()));
    assert_eq!(
        f.ctl
            .borrow()
            .model()
            .active()
            .map(|t| t.cwd.clone())
            .as_deref(),
        Some(crate::machines::HOST_HOME)
    );
}

#[test]
fn ctrl_shift_e_shows_the_folder_and_a_remote_tab_opens_nothing() {
    let f = three_tabs();
    assert_eq!(f.key(shift_ctrl_key("E")), KeyOutcome::Consumed);
    let t = Instant::now();
    while f.openers.records().is_empty() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code waits for the opener worker
    }
    let front_cwd = f.ctl.borrow().model().active().unwrap().cwd.clone();
    assert_eq!(f.openers.records(), [OpenedRecord::Folder(front_cwd)]);

    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mini()]));
    f.ctl
        .borrow_mut()
        .open_remote("mac", "/Users/max/proj", None, true);
    f.key(shift_ctrl_key("E"));
    std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code gives a wrong opener time to show
    assert_eq!(f.openers.records().len(), 1, "a remote folder is not here");
}

/// Opens `tab`'s menu and gives the place of its row `label`.
fn tab_menu_row(f: &Fx, tab: &str, label: &str) -> usize {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let labels = menu_labels_now(f);
    labels
        .iter()
        .position(|l| l == label)
        .unwrap_or_else(|| panic!("no row {label} in {labels:?}"))
}

fn hint_of(f: &Fx, row: usize) -> String {
    let r = f.h.comp.get_menu_rows().row_data(row).expect("the row");
    r.hint.to_string()
}

#[test]
fn show_in_explorer_opens_the_clicked_tabs_folder_not_the_front_ones() {
    let f = three_tabs();
    let front = f.ctl.borrow().front_id().unwrap();
    let c = id_in(&f, "C:\\c");
    assert_ne!(front, c);
    // The key acts on the tab in front, so only that tab's row names it.
    let key = f.ctl.borrow().key_label_of(ChordId::OpenFolder);
    let row = tab_menu_row(&f, &front, REVEAL_LABEL);
    assert_eq!(hint_of(&f, row), key);
    let row = tab_menu_row(&f, &c, REVEAL_LABEL);
    assert_eq!(hint_of(&f, row), "");
    f.h.comp.invoke_menu_picked(i32::try_from(row).unwrap());
    f.pump_until("the opener worker", |f| !f.openers.records().is_empty());
    assert_eq!(
        f.openers.records(),
        [OpenedRecord::Folder("C:\\c".to_string())]
    );
    assert_eq!(f.ctl.borrow().front_id(), Some(front), "no tab was picked");
}

#[test]
fn new_tab_here_opens_a_tab_in_the_clicked_tabs_folder() {
    let f = three_tabs();
    let c = id_in(&f, "C:\\c");
    let row = tab_menu_row(&f, &c, "New tab here");
    f.h.comp.invoke_menu_picked(i32::try_from(row).unwrap());
    assert!(!f.h.comp.get_menu_open());
    let new = f.ctl.borrow().front_id().unwrap();
    assert_ne!(new, c, "a new tab, in front");
    assert_eq!(f.cwds().iter().filter(|d| *d == "C:\\c").count(), 2);
    assert_eq!(f.cwds().len(), 4);
    // At least: a shell made ahead for the next tab there may stand beside it.
    f.pump_until("its shell", |f| f.made_with("C:\\c").len() >= 2);
}

#[test]
fn settings_has_no_own_rows() {
    let f = three_tabs();
    f.ctl.borrow_mut().toggle_settings();
    let settings = f.ctl.borrow().front_id().unwrap();
    f.ctl.borrow_mut().open_tab_menu(&settings, 10.0, 10.0);
    assert_eq!(menu_labels_now(&f), ["Close tab"]);
}

#[test]
fn a_closed_remote_tab_comes_back_on_its_machine() {
    let f = three_tabs();
    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mini()]));
    let id = f
        .ctl
        .borrow_mut()
        .open_remote("mac", "/Users/max/proj", None, true);
    f.ctl.borrow_mut().close_now(&id);
    let kept = f.ctl.borrow().closed_tabs().last().cloned().unwrap();
    assert_eq!(kept.machine.as_deref(), Some("mac"));
    assert_eq!(kept.agent, None, "the host owns a remote session");
    f.key(shift_ctrl_key("T"));
    let front = f.ctl.borrow().front_id().unwrap();
    assert_eq!(
        f.ctl
            .borrow()
            .model()
            .remote_of(&front)
            .map(|t| t.id.clone()),
        Some("mac".to_string())
    );
    assert_eq!(
        f.ctl.borrow().model().active().unwrap().cwd,
        "/Users/max/proj"
    );
}

#[test]
fn ctrl_shift_l_opens_the_browser_panel_with_the_address_field_holding_the_keys() {
    let (f, _h, _) = live(Opts::default());
    f.ctl.borrow_mut().set_web_factory(Box::new(|sink| {
        let fake = FakeWeb::new(sink);
        Box::new(fake)
    }));
    let id = f.ctl.borrow().front_id().unwrap();
    assert_eq!(f.key(shift_ctrl_key("L")), KeyOutcome::Consumed);
    f.pump();
    f.h.advance(0);
    assert!(f.h.comp.get_panel_open(), "the panel shows");
    assert_eq!(
        f.ctl.borrow().panels.web_target(&id).as_deref(),
        Some("about:blank")
    );
    assert!(
        f.h.comp.get_panel_web_input_focused(),
        "the address field has the keys"
    );

    // Hidden, the page comes back as it was (it is not replaced by an empty one).
    f.ctl.borrow_mut().toggle_front_panel();
    f.pump();
    assert!(!f.h.comp.get_panel_open());
    f.key(shift_ctrl_key("L"));
    f.pump();
    f.h.advance(0);
    assert!(f.h.comp.get_panel_open());
    assert!(f.h.comp.get_panel_web_input_focused());
}

#[test]
fn the_plain_letters_stay_the_shells_in_a_plain_shell() {
    let (f, _h, _) = live(Opts::default());
    // Ctrl+T stays the app's new tab, as ever; the other four letters without Shift go to the shell.
    for key in ["n", "r", "l", "e"] {
        let upper = key.to_uppercase();
        let ev = KeyEvent::new(key, &format!("Key{upper}")).ctrl();
        assert_eq!(f.key(ev), KeyOutcome::Pty, "ctrl+{key}");
    }
    assert!(f.ctl.borrow().closed_tabs().is_empty());
    assert_eq!(f.cwds(), ["C:\\a"]);
}

/// Rule 2078: closing a remote tab writes its close down before its host hears of it; the quit writes none (rule 288).
#[test]
fn a_closed_remote_tab_is_remembered_and_the_quit_remembers_none() {
    let f = fx();
    f.start_restore_and_wait();
    let dir = tempfile::tempdir().unwrap();
    let nobody = crate::sessions_scene::Told(Arc::new(|_, _, _| {
        Err(crate::remote_link::LinkError::Down("no answer".into()))
    }));
    let closes = crate::remote_closes::Closes::new(
        dir.path(),
        Arc::new(nobody),
        crate::remote_closes::Times::default(),
    );
    f.ctl.borrow_mut().set_remote_closes(Arc::clone(&closes));
    let open = |cwd: &str| f.ctl.borrow_mut().open_remote("mac", cwd, None, false);
    let (shut, kept) = (open("/Users/me/a"), open("/Users/me/b"));
    let open_id = |id: &str| f.ctl.borrow().model().remote_live(id).unwrap().open_id();
    let (gone, stays) = (open_id(&shut).unwrap(), open_id(&kept).unwrap());
    f.ctl.borrow_mut().request_close(&shut);
    let names = || -> Vec<(String, String, bool)> {
        let all = closes.pending().into_iter();
        all.map(|c| (c.machine, c.open_id, c.opened)).collect()
    };
    assert_eq!(names(), [("mac".to_string(), gone.clone(), false)]);
    f.ctl.borrow_mut().end();
    assert_eq!(names().len(), 1, "the quit closes nothing");
    let file = std::fs::read_to_string(dir.path().join("remote-closes.json")).unwrap();
    assert!(file.contains(&gone) && !file.contains(&stays), "{file}");
}
