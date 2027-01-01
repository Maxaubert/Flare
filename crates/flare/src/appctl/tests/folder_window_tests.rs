//! The folder window through the real controller and window (rule 1282): this computer's folders and places from a list
//! here, its sessions from files in the test's own folder, and linked computers that answer from a function.

use std::sync::mpsc::channel;

use flare_ctl::Method;
use serde_json::json;

use super::key_release_tests::{tap, type_text};
use super::session_search_tests::{claude_dir, linked, opts, said, sessions_answer, started};
use super::*;
use crate::folder_here::HerePorts;
use crate::past_sessions::Why;
use crate::places::{Place, PlaceKind};
use crate::remote_folder::{Entry, Listing};
use crate::remote_link::LinkError;
use crate::sessions_scene::Told;

// This computer's own paths: the window reads them by the rules of its system.
#[cfg(windows)]
mod disk {
    pub const WORK: &str = "C:\\work";
    pub const APP: &str = "C:\\work\\app";
    pub const SRC: &str = "C:\\work\\app\\src";
    pub const APP_SRC: &str = "app\\src";
    pub const BESIDE: &str = "C:\\workshop";
    pub const ONE: &str = "C:\\";
    pub const TWO: &str = "D:\\";
}
#[cfg(not(windows))]
mod disk {
    pub const WORK: &str = "/work";
    pub const APP: &str = "/work/app";
    pub const SRC: &str = "/work/app/src";
    pub const APP_SRC: &str = "app/src";
    pub const BESIDE: &str = "/workshop";
    pub const ONE: &str = "/";
    pub const TWO: &str = "/Volumes/two";
}
use disk::*;
pub(super) use disk::{APP, WORK};

fn listing(path: &str, names: &[&str]) -> Listing {
    Listing {
        path: path.into(),
        entries: names
            .iter()
            .map(|n| Entry {
                name: (*n).into(),
                dir: true,
            })
            .collect(),
        truncated: false,
    }
}

/// The window on this computer in [`WORK`], which has the folders `app` and `docs`.
pub(super) fn at_work(f: &Fx) {
    let ports = HerePorts {
        list: Arc::new(|dir: &str| match dir {
            WORK => Ok(listing(WORK, &["app", "docs"])),
            APP | ONE | TWO => Ok(listing(dir, &["src"])),
            _ => Err("os error 3".into()),
        }),
        places: Arc::new(|| {
            [
                ("Gone", "C:\\gone", PlaceKind::Folder),
                ("Local Disk (C:)", ONE, PlaceKind::Drive),
                ("USB (D:)", TWO, PlaceKind::Drive),
            ]
            .map(|(name, path, kind)| Place {
                name: name.into(),
                path: path.into(),
                kind,
            })
            .to_vec()
        }),
        ..HerePorts::none()
    };
    f.ctl.borrow_mut().set_here_ports(ports);
    flare_settings::new_tab::set_new_tab_folder(&f.prefs, WORK);
    f.ctl.borrow_mut().choose_folder();
    f.h.advance(0);
    settled(f);
}

pub(super) fn settled(f: &Fx) {
    f.pump_until("the folder window", |f| f.ctl.borrow().past_settled());
    f.h.advance(0);
}

fn folders(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_rfolder_rows();
    rows.iter().map(|r| r.to_string()).collect()
}

fn cards(f: &Fx) -> Vec<crate::SessionSearchRow> {
    f.h.comp.get_rfolder_sessions().iter().collect()
}

fn names(f: &Fx) -> Vec<String> {
    cards(f).iter().map(|c| c.name.to_string()).collect()
}

fn path(f: &Fx) -> String {
    f.h.comp.get_rfolder_path().to_string()
}

#[test]
fn it_opens_at_the_folder_of_a_new_tab_with_its_sessions() {
    let (f, _kp) = started(opts(&[]));
    said(&f, SESSION_A, WORK, "the old one", 7200);
    said(&f, SESSION_B, WORK, "the new one", 10);
    let inside = "33333333-3333-4333-8333-333333333333";
    said(&f, inside, SRC, "one inside", 5);
    let beside = "44444444-4444-4444-8444-444444444444";
    said(&f, beside, BESIDE, "one beside", 1);
    at_work(&f);
    let c = &f.h.comp;
    assert!(c.get_rfolder_open() && c.get_chrome_has_focus());
    assert_eq!(
        (path(&f).as_str(), folders(&f)),
        (WORK, vec!["app".into(), "docs".into()])
    );
    // Its own first, then those of the folders inside, which say where.
    assert_eq!(names(&f), ["the new one", "the old one", "one inside"]);
    assert_eq!(c.get_rfolder_own(), 2);
    assert_eq!(cards(&f)[2].place, APP_SRC);
    assert_eq!(cards(&f)[0].place, "");
    let places: Vec<String> = c
        .get_rfolder_places()
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    assert_eq!(
        places.len(),
        4,
        "a place, the computer, its drives: {places:?}"
    );
    // New tab here.
    c.invoke_rfolder_open_here();
    assert!(!c.get_rfolder_open());
    assert_eq!(f.cwds().last().map(String::as_str), Some(WORK));
}

#[test]
fn a_card_opens_its_session_as_a_new_tab() {
    let (f, _kp) = started(opts(&[SESSION_B]));
    said(&f, SESSION_B, WORK, "a session", 10);
    at_work(&f);
    f.h.comp.invoke_rfolder_session(0);
    f.pump_until("the new tab's shell", |f| !f.made_with(WORK).is_empty());
    assert!(!f.h.comp.get_rfolder_open());
    assert_eq!(
        env_of(&f.made_with(WORK)[0], "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_B)
    );
}

#[test]
fn a_card_whose_session_a_tab_holds_goes_to_that_tab() {
    let (f, _kp) = started(Opts {
        saved: vec![("C:\\a", None), (WORK, Some(AgentKind::Claude))],
        ..opts(&[SESSION_B])
    });
    f.wait_made(WORK);
    said(&f, SESSION_B, WORK, "a session", 10);
    let tabs = f.ids();
    at_work(&f);
    assert!(cards(&f)[0].open);
    f.h.comp.invoke_rfolder_session(0);
    assert!(!f.h.comp.get_rfolder_open());
    assert_eq!(f.ctl.borrow().front_id(), Some(tabs[1].clone()));
    assert_eq!(f.ids(), tabs);
}

#[test]
fn a_session_whose_folder_went_keeps_the_window_and_says_why() {
    let (f, _kp) = started(opts(&[SESSION_B]));
    let there = Arc::new(AtomicBool::new(true));
    f.ctl.borrow_mut().deps.is_dir = {
        let there = there.clone();
        Arc::new(move |_: &str| there.load(Ordering::SeqCst))
    };
    said(&f, SESSION_B, WORK, "a session", 10);
    at_work(&f);
    there.store(false, Ordering::SeqCst);
    f.h.comp.invoke_rfolder_session(0);
    let why = Why::FolderGone.words();
    f.pump_until("the reason", |f| cards(f)[0].why == why.as_str());
    assert!(f.h.comp.get_rfolder_open());
    assert_eq!(f.cwds().len(), 1);
}

#[test]
fn nothing_opens_from_a_card_before_the_saved_tabs_are_back() {
    let f = fx_with(opts(&[SESSION_B]));
    f.ctl
        .borrow_mut()
        .set_convo_claude_dir(Some(claude_dir(&f)));
    said(&f, SESSION_B, WORK, "a session", 10);
    at_work(&f);
    f.h.comp.invoke_rfolder_session(0);
    assert!(f.h.comp.get_rfolder_open());
    f.start_restore_and_wait();
    f.h.comp.invoke_rfolder_session(0);
    f.pump_until("the new tab", |f| !f.h.comp.get_rfolder_open());
    assert_eq!(f.cwds().len(), 2);
}

/// Rule 1299: one click goes in; the second press of a double-click goes nowhere.
#[test]
fn a_double_click_goes_in_once() {
    let (f, _kp) = started(opts(&[]));
    at_work(&f);
    f.h.comp.invoke_rfolder_enter(0);
    settled(&f);
    assert_eq!(path(&f), APP);
    f.h.comp.invoke_rfolder_enter(0);
    assert_eq!(path(&f), APP);
    f.clock.set(f.clock.get() + 600);
    f.h.comp.invoke_rfolder_place(2);
    settled(&f);
    assert_eq!(path(&f), ONE);
}

#[test]
fn the_keys_go_through_the_folders() {
    let (f, _kp) = started(opts(&[]));
    at_work(&f);
    let c = &f.h.comp;
    let key = |k| {
        c.invoke_rfolder_key(k);
        settled(&f);
    };
    assert_eq!((c.get_rfolder_part(), c.get_rfolder_at()), (1, -1));
    key(1);
    key(1);
    assert_eq!(c.get_rfolder_at(), 1);
    c.invoke_rfolder_letter("a".into());
    assert_eq!(c.get_rfolder_at(), 0);
    key(4);
    assert_eq!(path(&f), APP);
    key(3);
    assert_eq!((path(&f).as_str(), c.get_rfolder_at()), (WORK, 0));
    // To the places, and into the last drive with Enter.
    key(6);
    assert_eq!(c.get_rfolder_part(), 0);
    key(1);
    key(1);
    key(1);
    key(4);
    assert_eq!(path(&f), TWO);
    // Enter with no mark takes the folder shown.
    assert_eq!(c.get_rfolder_at(), -1);
    key(4);
    assert!(!c.get_rfolder_open());
    assert_eq!(f.cwds().last().map(String::as_str), Some(TWO));
}

#[test]
fn a_folder_that_does_not_open_is_said_and_no_tab_opens_there() {
    let (f, _kp) = started(opts(&[]));
    at_work(&f);
    let c = &f.h.comp;
    c.invoke_rfolder_place(0);
    settled(&f);
    assert_eq!(c.get_rfolder_error(), "Flare cannot open this folder");
    assert!(!c.get_rfolder_error_line().contains("os error"));
    assert!(!c.get_rfolder_can_open());
    c.invoke_rfolder_open_here();
    assert!(c.get_rfolder_open());
    c.invoke_rfolder_cancel();
    assert!(!c.get_rfolder_open());
    assert_eq!(f.cwds().len(), 1);
    assert!(cards(&f).is_empty(), "nothing said stays on the window");
}

// ---- a linked computer ----

pub(super) fn open_mac(
    f: &Fx,
    answer: impl Fn(Method, &serde_json::Value) -> Result<serde_json::Value, LinkError>
    + Send
    + Sync
    + 'static,
) {
    let mut c = f.ctl.borrow_mut();
    c.on_msg(UiMsg::Machines(vec![linked("mac", "Mac mini")]));
    c.set_far_links(Arc::new(Told(Arc::new(move |_, m, p| answer(m, p)))));
    c.open_remote_folder("mac");
}

pub(super) fn home() -> serde_json::Value {
    json!({"path": "/Users/me", "truncated": false, "entries": [{"name": "proj", "dir": true}]})
}

fn mac_places() -> serde_json::Value {
    json!({"places": [
        {"name": "Desktop", "path": "/Users/me/Desktop", "kind": "desktop"},
        {"name": "Macintosh HD", "path": "/", "kind": "drive"},
    ]})
}

fn there(id: &str, title: &str, folder: &str) -> serde_json::Value {
    json!({"id": id, "agent": "claude", "title": title, "line": "said", "folder": folder,
        "branch": "main", "age": 60, "account": null, "why": null, "held": null, "working": true})
}

#[test]
fn a_linked_computer_shows_its_places_folders_and_sessions() {
    let (f, _kp) = started(opts(&[]));
    open_mac(&f, |m, p| {
        Ok(match m {
            Method::RemotePlaces => mac_places(),
            Method::RemoteSessions if p["inside"].as_bool() == Some(true) => {
                sessions_answer(vec![there(SESSION_B, "inside", "/Users/me/proj/app")])
            }
            Method::RemoteSessions => {
                sessions_answer(vec![there(SESSION_A, "its own", "/Users/me")])
            }
            _ => home(),
        })
    });
    settled(&f);
    let c = &f.h.comp;
    assert_eq!(c.get_rfolder_title(), "Choose a folder on Mac mini");
    assert_eq!(
        (path(&f).as_str(), folders(&f)),
        ("/Users/me", vec!["proj".into()])
    );
    assert_eq!(names(&f), ["its own", "inside"]);
    assert_eq!(cards(&f)[1].place, "proj/app");
    assert!(cards(&f)[0].working, "what runs there");
    c.invoke_rfolder_session(1);
    assert!(!c.get_rfolder_open());
    let front = f.ctl.borrow().front_id().unwrap();
    let ctl = f.ctl.borrow();
    let tag = ctl.model().remote_of(&front).cloned().expect("a tab there");
    assert_eq!(tag.id, "mac");
}

/// An older Flare there lists folders and knows no sessions: a line, no error, and the folders work.
#[test]
fn an_older_flare_there_still_shows_its_folders() {
    let (f, _kp) = started(opts(&[]));
    open_mac(&f, |m, _| match m {
        Method::RemoteLs => Ok(home()),
        _ => Err(LinkError::Refused(flare_ctl::CtlError::new(
            flare_ctl::code::UNKNOWN_METHOD,
            "no such method",
        ))),
    });
    f.pump_until("the line", |f| {
        f.h.comp.get_rfolder_note() == "Mac mini has an older Flare"
    });
    assert!(!f.h.comp.get_rfolder_note_again());
    assert_eq!(folders(&f), ["proj"]);
    assert!(f.h.comp.get_rfolder_can_open());
    let side = |f: &Fx| -> Vec<String> {
        let rows = f.h.comp.get_rfolder_places();
        rows.iter().map(|r| r.name.to_string()).collect()
    };
    f.pump_until("the places", |f| side(f).len() > 1);
    assert_eq!(side(&f), ["Home", "Mac mini", "/"]);
}

/// The answer for the folder before does not land in the next one.
#[test]
fn a_late_answer_for_another_folder_is_dropped() {
    let (f, _kp) = started(opts(&[]));
    let (go, wait) = channel::<()>();
    let wait = Mutex::new(wait);
    open_mac(&f, move |m, p| {
        Ok(match m {
            Method::RemotePlaces => mac_places(),
            Method::RemoteSessions => sessions_answer(Vec::new()),
            _ if p["path"] == "/Users/me/proj" => {
                let _ = wait.lock().unwrap().recv();
                json!({"path": "/Users/me/proj", "truncated": false,
                    "entries": [{"name": "late", "dir": true}]})
            }
            _ => home(),
        })
    });
    settled(&f);
    f.h.comp.invoke_rfolder_enter(0);
    assert!(f.h.comp.get_rfolder_loading() && folders(&f).is_empty());
    f.h.comp.invoke_rfolder_up();
    settled(&f);
    go.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    f.pump();
    assert_eq!(
        (path(&f).as_str(), folders(&f)),
        ("/Users/me", vec!["proj".into()])
    );
}

/// One window at a time, and none under a question.
#[test]
fn it_does_not_open_under_a_question_or_over_the_history_search() {
    let (f, _kp) = started(opts(&[]));
    f.h.comp.set_dialog_open(true);
    f.ctl.borrow_mut().choose_folder();
    assert!(!f.h.comp.get_rfolder_open());
    f.h.comp.set_dialog_open(false);
    f.ctl.borrow_mut().open_session_search();
    f.ctl.borrow_mut().choose_folder();
    assert!(!f.h.comp.get_rfolder_open());
}

/// The app's chords do nothing behind the window, and it keeps the keys.
#[test]
fn the_chords_do_nothing_behind_the_folder_window() {
    let (f, kp) = started(opts(&[]));
    at_work(&f);
    let tabs = f.ids();
    for chord in [
        shift_ctrl("K", "KeyK"),
        ctrl("t", "KeyT"),
        ctrl(",", "Comma"),
    ] {
        tap(&f, &kp, chord);
        f.pump();
        f.h.advance(0);
    }
    assert!(f.h.comp.get_rfolder_open());
    assert_eq!(f.ids(), tabs, "no tab and no Settings behind it");
    type_text(&f, &kp, "d");
    assert_eq!(f.h.comp.get_rfolder_at(), 1, "a letter jumps to docs");
}

#[test]
fn a_hidden_sidebar_stays_away_behind_the_folder_window() {
    let (f, _kp) = started(opts(&[]));
    if !f.h.comp.get_sidebar_collapsed() {
        f.ctl.borrow_mut().toggle_sidebar();
    }
    f.clock.set(f.clock.get() + 1_000);
    f.ctl.borrow_mut().tick();
    at_work(&f);
    for _ in 0..3 {
        f.ctl.borrow_mut().refresh();
        f.clock.set(f.clock.get() + 500);
        f.ctl.borrow_mut().tick();
    }
    assert!(f.h.comp.get_rfolder_open() && f.h.comp.get_sidebar_collapsed());
    assert!(!f.h.comp.get_sidebar_revealed());
}
