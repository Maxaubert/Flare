//! Chat or terminal for a tab that the person opens: the setting "New tabs open in" for a normal click, and the small menu
//! of a folder for the other one. Pointer and keys go the way the real ones go.
//!
//! A Mac's window shows no chat yet, so there all of it stays a terminal and no folder has a menu (`CHATS`).

use super::*;
use crate::appctl::tests::folder_window_tests::{APP, WORK, at_work, home, open_mac, settled};
use crate::appctl::tests::key_release_tests::{tap, type_text};
use crate::appctl::tests::session_search_tests::sessions_answer;
use crate::menus_ui::{OPEN_IN_CHAT, OPEN_IN_TERMINAL, ROW_NEW_TAB};
use crate::past_sessions::PastSession;
use crate::trees_work::TreesMsg;

const CHATS: bool = !cfg!(target_os = "macos");
const PIN: &str = "C:\\pinned";
const RECENT: &str = "C:\\recent";
const MODES: [&str; 2] = ["terminal", "chat"];

fn window(new_tabs: &str) -> Room {
    let r = window_with_chats();
    let p = &r.w.f.prefs;
    set_new_tab_word(p, new_tabs);
    flare_settings::recent_roots::remember_root(p, RECENT);
    flare_settings::recent_roots::toggle_pin(p, PIN);
    r.w.f.h.activate();
    r
}

impl Room {
    fn key(&self, k: &str) {
        tap(&self.w.f, &self.w.kp, KeyEvent::new(k, k));
        self.w.turn();
    }

    fn arrow_menu(&self) {
        self.w
            .f
            .ctl
            .borrow_mut()
            .open_folder_menu(212.0, 400.0, 434.0);
        self.w.turn();
        self.w.f.h.render();
    }

    /// The place of row `path` in the arrow menu.
    fn row(&self, path: &str) -> i32 {
        let c = self.w.f.ctl.borrow();
        let rows = &c.menu.as_ref().expect("a menu").rows;
        let at = rows.iter().position(|(_, p)| p == path).expect(path);
        i32::try_from(at).unwrap()
    }

    fn right_click(&self, x: f32, y: f32) {
        self.w.f.h.right_click(x, y);
        self.w.turn();
        self.w.f.h.render();
    }

    /// The middle of the pinned folder's row: after "Choose a folder" and the line under it.
    fn pin_at(&self) -> (f32, f32) {
        let c = &self.w.f.h.comp;
        (
            c.get_menu_panel_x() + 30.0,
            c.get_menu_panel_y() + 4.0 + 28.0 + 9.0 + 14.0,
        )
    }

    fn small(&self) -> bool {
        let open = self.w.f.h.comp.get_open_in_open();
        assert_eq!(open, self.w.f.ctl.borrow().open_in.is_some());
        open
    }

    fn small_rows(&self) -> Vec<String> {
        let rows = self.w.f.h.comp.get_open_in_rows();
        rows.iter().map(|r| r.label.to_string()).collect()
    }

    /// A click on row `i` of the small menu, where it is drawn.
    fn choose(&self, i: u8) {
        assert!(self.small());
        assert_eq!(self.small_rows(), [OPEN_IN_CHAT, OPEN_IN_TERMINAL]);
        let c = &self.w.f.h.comp;
        let y = c.get_open_in_panel_y() + 5.0 + 14.0 + 28.0 * f32::from(i);
        self.w.f.h.click(c.get_open_in_panel_x() + 30.0, y);
        self.w.turn();
    }

    /// The folder of the tab in front, and whether it is a chat.
    fn front(&self) -> (String, bool) {
        let c = self.w.f.ctl.borrow();
        let id = c.front_id().expect("a tab in front");
        let tab = c.model().state.tabs.iter().find(|t| t.id == id).unwrap();
        (tab.cwd.clone(), c.model().chat_of(&id).is_some())
    }

    fn tabs(&self) -> usize {
        self.w.f.ids().len()
    }

    fn nothing_open(&self) {
        let c = &self.w.f.h.comp;
        assert!(!self.small() && !c.get_menu_open() && !c.get_rfolder_open());
    }
}

// ---- a normal click ---------------------------------------------------------------------------------------------------

#[test]
fn every_way_in_which_the_person_opens_a_tab_follows_the_setting() {
    type Way = (&'static str, fn(&Room), Option<&'static str>);
    let ways: [Way; 11] = [
        (
            "the New tab button",
            |r| r.w.f.h.comp.invoke_new_tab(),
            None,
        ),
        (
            "Ctrl+T",
            |r| r.w.press(KeyEvent::new("t", "KeyT").ctrl()),
            None,
        ),
        (
            "New on the start screen",
            |r| r.w.f.h.comp.invoke_start_new(),
            None,
        ),
        (
            "a folder of the start screen",
            |r| r.w.f.h.comp.invoke_place_picked(PIN.into()),
            Some(PIN),
        ),
        (
            "New tab in the empty space's menu",
            |r| {
                r.w.f.ctl.borrow_mut().open_space_menu(40.0, 300.0);
                let i = r.row(ROW_NEW_TAB);
                r.w.f.h.comp.invoke_menu_picked(i);
            },
            None,
        ),
        (
            "a pinned folder",
            |r| {
                r.arrow_menu();
                let (x, y) = r.pin_at();
                r.w.f.h.click(x, y);
            },
            Some(PIN),
        ),
        (
            "a recent folder",
            |r| {
                r.arrow_menu();
                let i = r.row(RECENT);
                r.w.f.h.comp.invoke_menu_picked(i);
            },
            Some(RECENT),
        ),
        (
            "New tab here in the folder window",
            |r| {
                at_work(&r.w.f);
                r.w.f.h.comp.invoke_rfolder_open_here();
            },
            Some(WORK),
        ),
        (
            "New tab here in a tab's menu",
            |r| {
                let id = r.w.f.ctl.borrow().front_id().unwrap();
                r.w.f.ctl.borrow_mut().open_tab_menu(&id, 40.0, 100.0);
                let i = r.row(TAB_NEW);
                r.w.f.h.comp.invoke_menu_picked(i);
            },
            None,
        ),
        (
            "a folder dropped on the sidebar",
            |r| {
                let m = UiMsg::FolderResolved(APP.into());
                r.w.f.ctl.borrow_mut().on_msg(m);
            },
            Some(APP),
        ),
        (
            "a new worktree",
            |r| {
                let made = Ok(PathBuf::from(APP));
                let m = UiMsg::Trees(TreesMsg::Made { seq: 0, made });
                r.w.f.ctl.borrow_mut().on_msg(m);
            },
            Some(APP),
        ),
    ];
    for mode in MODES {
        let r = window(mode);
        for (what, open, folder) in &ways {
            let before = r.tabs();
            open(&r);
            r.w.turn();
            assert_eq!(r.tabs(), before + 1, "{mode}: {what}");
            let (cwd, chat) = r.front();
            assert_eq!(chat, CHATS && mode == "chat", "{mode}: {what}");
            if let Some(f) = folder {
                assert_eq!(&cwd, f, "{mode}: {what}");
            }
            r.nothing_open();
        }
        assert!(r.starts().is_empty(), "no agent runs before a message");
    }
}

#[test]
fn what_others_ask_for_stays_a_terminal_in_chat_mode() {
    let r = window("chat");
    let f = &r.w.f;
    // A folder from the system (Explorer) or the command line.
    let n = r.tabs();
    f.ctl.borrow_mut().on_msg(UiMsg::Folders(vec![APP.into()]));
    r.w.turn();
    assert_eq!((r.tabs(), r.front()), (n + 1, (APP.to_string(), false)));
    // A closed terminal that comes back.
    let id = f.ctl.borrow().front_id().unwrap();
    f.ctl.borrow_mut().close_now(&id);
    r.w.turn();
    f.ctl.borrow_mut().reopen_closed_tab();
    r.w.turn();
    assert_eq!(r.front(), (APP.to_string(), false));
}

/// A past session goes on in its terminal: nobody knows in which mode it was, so a chat could come back looser (rule 2127).
#[test]
fn a_past_session_opens_in_a_terminal_in_chat_mode() {
    let r = window("chat");
    let f = &r.w.f;
    let hit = PastSession::named(SESSION_B, WORK, None);
    let id = f.ctl.borrow_mut().open_past(&hit).expect("a tab");
    assert!(f.ctl.borrow().model().chat_of(&id).is_none());
}

#[test]
fn the_start_screen_says_what_its_first_row_opens() {
    for mode in MODES {
        let r = window(mode);
        let f = &r.w.f;
        for id in f.ids() {
            f.ctl.borrow_mut().close_now(&id);
        }
        r.w.turn();
        assert_eq!(f.h.comp.get_front_kind(), 2);
        let chat = CHATS && mode == "chat";
        let want = if chat { "New chat" } else { "New terminal" };
        assert_eq!(f.h.comp.get_start_new_name(), want);
    }
}

#[test]
fn a_chat_from_a_folder_says_that_claude_is_not_installed() {
    if !CHATS {
        return;
    }
    let r = window("chat");
    r.there.store(false, Ordering::SeqCst);
    let folder = r.dir.path().to_str().unwrap();
    r.w.f.h.comp.invoke_place_picked(folder.into());
    r.w.turn();
    r.w.page_ready();
    assert!(r.w.has_keys(), "what is typed goes to the chat");
    let id = r.w.f.ctl.borrow().front_id().unwrap();
    r.say(&id, "hello");
    r.failed(&id, NOT_FOUND);
    assert!(r.starts().is_empty());
}

// ---- a right click ----------------------------------------------------------------------------------------------------

#[test]
fn a_right_click_on_a_folder_of_the_arrow_menu_offers_both_in_both_modes() {
    if !CHATS {
        return;
    }
    for mode in MODES {
        let r = window(mode);
        let c = &r.w.f.h.comp;
        for (i, chat) in [(0, true), (1, false)] {
            // A pin, in the menu itself.
            r.arrow_menu();
            let (x, y) = r.pin_at();
            r.right_click(x, y);
            assert!(c.get_menu_open(), "the menu under it stays");
            assert_eq!(
                (c.get_open_in_panel_x(), c.get_open_in_panel_y()),
                (x, y),
                "at the pointer"
            );
            let n = r.tabs();
            r.choose(i);
            assert_eq!((r.tabs(), r.front()), (n + 1, (PIN.to_string(), chat)));
            r.nothing_open();
            // A recent one, in the flyout of "Recent folders".
            r.arrow_menu();
            r.w.f.h.move_to(x, r.pin_at().1 + 28.0);
            r.w.turn();
            r.w.f.h.render();
            assert!(c.get_menu_open_sub() >= 0, "the flyout is up");
            let at = r.row(RECENT) - r.row("") - 1;
            r.right_click(
                c.get_menu_fly_x() + 30.0,
                c.get_menu_fly_y() + 5.0 + 14.0 + 28.0 * at as f32,
            );
            r.choose(i);
            assert_eq!(r.front(), (RECENT.to_string(), chat), "{mode}");
            r.nothing_open();
        }
        // No choice changed the setting.
        r.w.f.h.comp.invoke_new_tab();
        r.w.turn();
        assert_eq!(r.front().1, mode == "chat");
    }
}

#[test]
fn a_right_click_in_the_folder_window_offers_both_in_both_modes() {
    if !CHATS {
        return;
    }
    for mode in MODES {
        let r = window(mode);
        let c = &r.w.f.h.comp;
        for (i, chat) in [(0, true), (1, false)] {
            // The first folder of the list.
            at_work(&r.w.f);
            r.w.f.h.advance(400);
            r.w.f.h.render();
            r.right_click(c.get_rfolder_list_x() + 40.0, c.get_rfolder_list_y() + 20.0);
            assert!(c.get_rfolder_open());
            assert_eq!(c.get_rfolder_path(), WORK, "a right click goes nowhere");
            r.choose(i);
            assert_eq!(r.front(), (APP.to_string(), chat), "{mode}");
            r.nothing_open();
            // "New tab here": the folder shown.
            at_work(&r.w.f);
            r.w.f.h.advance(400);
            r.w.f.h.render();
            r.right_click(
                c.get_rfolder_open_x() + 20.0,
                c.get_rfolder_open_y() + c.get_rfolder_open_h() / 2.0,
            );
            r.choose(i);
            assert_eq!(r.front(), (WORK.to_string(), chat), "{mode}");
            r.nothing_open();
        }
        r.w.f.h.comp.invoke_new_tab();
        r.w.turn();
        assert_eq!(r.front().1, mode == "chat");
    }
}

#[test]
fn escape_closes_only_the_small_menu_and_the_keys_go_on_under_it() {
    if !CHATS {
        return;
    }
    let r = window("terminal");
    let c = &r.w.f.h.comp;
    r.arrow_menu();
    let (x, y) = r.pin_at();
    r.right_click(x, y);
    assert!(r.small());
    r.key("Escape");
    assert!(!r.small() && c.get_menu_open());
    // The arrow menu has the keys again, and its own Escape.
    let was = c.get_menu_kb();
    r.key("ArrowDown");
    assert_ne!(c.get_menu_kb(), was);
    r.key("Escape");
    r.nothing_open();
    // Over the folder window.
    at_work(&r.w.f);
    r.w.f.h.comp.invoke_rfolder_folder_menu(0, 200.0, 200.0);
    r.w.turn();
    assert!(r.small());
    r.key("Escape");
    assert!(!r.small() && c.get_rfolder_open());
    type_text(&r.w.f, &r.w.kp, "d");
    r.w.turn();
    assert_eq!(c.get_rfolder_at(), 1, "a letter jumps to docs");
    // The keys pick in it, too: the second row.
    r.w.f.h.comp.invoke_rfolder_folder_menu(0, 200.0, 200.0);
    r.w.turn();
    r.key("ArrowDown");
    r.key("ArrowDown");
    r.key("Enter");
    assert_eq!(r.front(), (APP.to_string(), false));
    r.nothing_open();
    r.arrow_menu();
    let (x, y) = r.pin_at();
    r.right_click(x, y);
    r.key("ArrowDown");
    r.key("Enter");
    assert_eq!(r.front(), (PIN.to_string(), true));
    r.nothing_open();
}

#[test]
fn a_press_beside_the_small_menu_closes_it_and_a_right_one_goes_on() {
    if !CHATS {
        return;
    }
    let r = window("terminal");
    let c = &r.w.f.h.comp;
    let n = r.tabs();
    r.arrow_menu();
    let (x, y) = r.pin_at();
    r.right_click(x, y);
    // A left press on the menu under it only closes the small one.
    r.w.f.h.click(x, y - 40.0);
    r.w.turn();
    assert!(!r.small() && c.get_menu_open());
    // A right one on another row moves it there or closes it; outside the panel it closes both, as it did before.
    r.right_click(x, y);
    r.right_click(x, y - 40.0);
    assert!(!r.small() && c.get_menu_open(), "that row is no folder");
    r.right_click(x, y);
    r.right_click(x, y);
    assert!(r.small(), "the same spot opens it again");
    r.right_click(700.0, 60.0);
    assert!(!r.small());
    let plus = matches!(
        r.w.f.ctl.borrow().menu.as_ref().map(|m| &m.kind),
        Some(crate::menus_ui::MenuKind::Plus)
    );
    assert!(!plus, "the arrow menu is gone");
    r.w.f.ctl.borrow_mut().close_menu_quietly();
    // Another app in front: both go.
    r.arrow_menu();
    r.right_click(x, y);
    assert!(r.small());
    r.w.f.ctl.borrow_mut().blur();
    r.nothing_open();
    assert_eq!(r.tabs(), n, "nothing opened");
}

#[test]
fn only_a_folder_of_this_computer_has_the_small_menu() {
    for mode in MODES {
        let r = window(mode);
        let f = &r.w.f;
        open_mac(f, |m, _| {
            Ok(match m {
                flare_ctl::Method::RemoteSessions => sessions_answer(Vec::new()),
                flare_ctl::Method::RemotePlaces => json!({"places": []}),
                _ => home(),
            })
        });
        settled(f);
        f.h.advance(400);
        f.h.render();
        let c = &f.h.comp;
        // Its folder window: a folder, and the button.
        r.right_click(c.get_rfolder_list_x() + 40.0, c.get_rfolder_list_y() + 20.0);
        assert!(!r.small());
        r.right_click(c.get_rfolder_open_x() + 20.0, c.get_rfolder_open_y() + 18.0);
        assert!(!r.small() && c.get_rfolder_open());
        // A tab there is a terminal in both modes.
        c.invoke_rfolder_open_here();
        r.w.turn();
        assert!(!r.front().1, "{mode}");
        // The arrow menu: only the pinned and recent folders, not the linked computer, a worktree or a fixed row.
        r.arrow_menu();
        let rows = f.ctl.borrow().menu.as_ref().unwrap().rows.clone();
        let mut with = Vec::new();
        for (i, (_, path)) in rows.iter().enumerate() {
            c.invoke_menu_row_right(i32::try_from(i).unwrap(), 50.0, 50.0);
            if r.small() {
                with.push(path.as_str());
                f.ctl.borrow_mut().close_open_in();
            }
        }
        assert!(rows.iter().any(|(_, p)| p.contains("machine:")));
        assert!(rows.iter().any(|(_, p)| p.contains("worktree:")));
        // "C:\\a" is the folder that the window's first tab was opened in.
        let want: &[&str] = if CHATS { &[PIN, RECENT, "C:\\a"] } else { &[] };
        assert_eq!(with, want);
        // The other menus have none.
        f.ctl.borrow_mut().open_space_menu(40.0, 300.0);
        c.invoke_menu_row_right(0, 50.0, 50.0);
        assert!(!r.small());
    }
}

/// Where no chat can be shown nothing of it is there: no menu, and a new tab is a terminal whatever is stored.
#[test]
fn a_window_that_can_show_no_chat_has_no_small_menu() {
    let (f, _h, _shell) = live(Opts::default());
    set_new_tab_word(&f.prefs, "chat");
    flare_settings::recent_roots::toggle_pin(&f.prefs, PIN);
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    let rows = f.ctl.borrow().menu.as_ref().unwrap().rows.clone();
    for i in 0..rows.len() {
        f.h.comp
            .invoke_menu_row_right(i32::try_from(i).unwrap(), 50.0, 50.0);
        assert!(!f.h.comp.get_open_in_open());
    }
    f.ctl.borrow_mut().open_recent(PIN, OpenAs::Set);
    let id = f.ctl.borrow().front_id().unwrap();
    assert!(f.ctl.borrow().model().chat_of(&id).is_none());
}
