//! The chat's page in the window, with a stand-in for the browser: no key typed for the chat reaches a shell, and none
//! is lost, whatever comes or goes over the page (the plan's 2.2). The shells are fakes too: what they were sent is
//! read back.

use std::sync::Mutex;

use flare_settings::tab_switch::{TabSwitch, set_tab_switch};
use flare_term::fake::FakeState;
use flare_web::fake::{Call, FakeWeb};
use flare_web::{KeyPress, Slot, WebEvent};
use serde_json::Value;
use slint::winit_030::EventResult;

use super::key_release_tests::{key_path_with, type_text};
use super::*;
use crate::shell_drawer::{DrawerView, Typing};
use crate::web_ctl::chat::{
    CHAT_BACK_MS, ENDED_LINE, FAILED_LINE, HOLD_MAX, NONE_LINE, RUNTIME_LINE, STARTING_LINE,
    STILL_DRAWN_MS,
};
use crate::window::{KeyPath, ime_text, typing_now};

pub(super) type Made = Rc<RefCell<Vec<FakeWeb>>>;

/// Gives the window a browser of the stand-in's; `prep` sees it before its first call.
pub(super) fn with_fake(f: &Fx, prep: impl Fn(&FakeWeb) + 'static) -> Made {
    let made: Made = Rc::default();
    let keep = made.clone();
    f.ctl.borrow_mut().set_web_factory(Box::new(move |sink| {
        let fake = FakeWeb::new(sink);
        prep(&fake);
        keep.borrow_mut().push(fake.clone());
        Box::new(fake)
    }));
    made
}

/// One tab with a running shell that shows its chat.
pub(super) struct World {
    pub f: Fx,
    pub made: Made,
    pub id: String,
    pub kp: KeyPath,
}

fn world_with(opts: Opts, prep: impl Fn(&FakeWeb) + 'static) -> World {
    let (f, h, _shell) = live(opts);
    let made = with_fake(&f, prep);
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    w.f.drain_writes();
    w.f.ctl.borrow_mut().set_chat_tab(&w.id, true);
    w.turn();
    w
}

/// The page is up and has the keyboard.
fn world() -> World {
    let w = world_with(Opts::default(), |_| {});
    w.page_ready();
    assert!(w.has_keys());
    w
}

impl World {
    /// The messages that wait and the window's own changes.
    pub(super) fn turn(&self) {
        for _ in 0..3 {
            self.f.pump();
            self.f.h.advance(0);
        }
        self.f.pump();
    }

    pub(super) fn fake(&self) -> FakeWeb {
        self.made
            .borrow()
            .last()
            .cloned()
            .expect("a browser was made")
    }

    pub(super) fn page_ready(&self) {
        self.fake().chat_says(r#"{"t":"ready"}"#);
        self.turn();
        self.answer_focus();
    }

    /// The browser says that the page took the keyboard, when it was asked to.
    pub(super) fn answer_focus(&self) {
        if self.has_keys() {
            self.focus(true);
        }
    }

    /// The page's process ends.
    pub(super) fn page_ends(&self) {
        self.fake().chat_event(|tab| WebEvent::Gone {
            tab,
            why: flare_web::PAGE_ENDED.into(),
        });
        self.turn();
    }

    /// The time passes, and what it brings is done.
    pub(super) fn wait(&self, ms: u64) {
        self.f.h.advance(ms);
        self.turn();
    }

    /// How many times a page was opened.
    pub(super) fn opened(&self) -> usize {
        self.made
            .borrow()
            .iter()
            .flat_map(FakeWeb::calls)
            .filter(|c| matches!(c, Call::OpenChat { .. }))
            .count()
    }

    pub(super) fn focus(&self, has: bool) {
        self.fake().chat_event(|tab| WebEvent::Focus { tab, has });
        self.turn();
    }

    pub(super) fn has_keys(&self) -> bool {
        self.f.ctl.borrow().web.chat_has_keys()
    }

    pub(super) fn visible(&self) -> bool {
        self.fake().view(&Slot::chat()).is_some_and(|v| v.visible)
    }

    pub(super) fn line(&self) -> String {
        self.f.h.comp.get_chat_line().to_string()
    }

    pub(super) fn typed(&self, s: &str) {
        type_text(&self.f, &self.kp, s);
        self.turn();
    }

    pub(super) fn press(&self, ev: KeyEvent) {
        assert_eq!(self.f.key(ev), KeyOutcome::Consumed);
        self.turn();
    }

    pub(super) fn posts(&self) -> Vec<Value> {
        self.made
            .borrow()
            .iter()
            .flat_map(FakeWeb::calls)
            .filter_map(|c| match c {
                Call::PostView(s, json) if s == Slot::chat() => serde_json::from_str(&json).ok(),
                _ => None,
            })
            .collect()
    }

    /// What was put in the field of the chat of `tab`, in order, an editing key as its name in brackets.
    pub(super) fn put_in(&self, tab: &str) -> String {
        self.posts()
            .iter()
            .filter(|m| m["chat"] == tab)
            .filter_map(|m| match m["t"].as_str()? {
                "insert" => m["text"].as_str().map(str::to_string),
                "edit" => {
                    let on = |f: &str| m[f].as_bool() == Some(true);
                    let how = if on("shift") { "shift " } else { "" };
                    let by = if on("word") { "word " } else { "" };
                    m["key"].as_str().map(|k| format!("[{how}{by}{k}]"))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn asks(&self) -> usize {
        self.made
            .borrow()
            .iter()
            .flat_map(FakeWeb::calls)
            .filter(|c| *c == Call::FocusView(Slot::chat()))
            .count()
    }

    /// No shell of any tab was sent anything.
    pub(super) fn shells_heard_nothing(&self) {
        std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code gives a wrong key time to show
        self.f.pump();
        self.f.drain_writes();
        for s in self.f.sp.made() {
            assert_eq!(sent(&s), "", "a shell was typed in");
        }
    }

    pub(super) fn page_key(&self, vk: u32, ctrl: bool, shift: bool) -> bool {
        let key = KeyPress {
            vk,
            ctrl,
            shift,
            alt: false,
            down: true,
            repeat: false,
        };
        let filter = self.fake().state.borrow().chat_filter.clone().unwrap();
        let taken = filter(&key);
        if taken {
            self.fake().chat_event(|tab| WebEvent::Key { tab, key });
            self.turn();
        }
        taken
    }

    /// Another tab, in front, with its terminal.
    pub(super) fn second_tab(&self) -> String {
        self.f.ctl.borrow_mut().new_tab();
        self.turn();
        self.f.ctl.borrow().front_id().unwrap()
    }

    pub(super) fn bring(&self, id: &str) {
        let i = {
            let c = self.f.ctl.borrow();
            c.model().state.tabs.iter().position(|t| t.id == id)
        }
        .unwrap();
        self.f
            .key(ctrl(&(i + 1).to_string(), &format!("Digit{}", i + 1)));
        self.turn();
        assert_eq!(self.f.ctl.borrow().front_id().as_deref(), Some(id));
    }
}

/// What a shell was sent, without the emulator's own answers to a starting shell's questions.
fn sent(shell: &FakeState) -> String {
    let mut s = String::from_utf8_lossy(&shell.written()).into_owned();
    for reply in ["\x1b[1;1R", "\x1b[?1;2c"] {
        s = s.replace(reply, "");
    }
    s
}

fn key(k: &str) -> KeyEvent {
    KeyEvent::new(k, k)
}

// ---- its life ------------------------------------------------------------------------------------------------------

#[test]
fn the_engine_starts_only_when_a_chat_is_shown_and_goes_with_the_last_chat_tab() {
    let (f, h, _) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    f.h.advance(0);
    f.pump();
    assert!(made.borrow().is_empty(), "no chat, no browser");
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    // A chat tab behind starts nothing either.
    let two = w.second_tab();
    w.f.ctl.borrow_mut().set_chat_tab(&w.id, true);
    w.turn();
    assert!(w.made.borrow().is_empty(), "its tab is behind");
    w.bring(&w.id);
    assert!(w.fake().view(&Slot::chat()).is_some());
    w.page_ready();
    // Behind again it is only hidden.
    w.bring(&two);
    assert!(!w.visible());
    assert!(w.fake().view(&Slot::chat()).is_some());
    let id = w.id.clone();
    w.f.ctl.borrow_mut().close_now(&id);
    w.turn();
    assert!(
        w.fake().view(&Slot::chat()).is_none(),
        "no chat tab is left"
    );
    assert!(!w.f.ctl.borrow().web.has_backend());
}

#[test]
fn what_is_typed_while_the_engine_starts_goes_in_when_the_page_is_there() {
    let w = world_with(Opts::default(), |k| {
        k.state.borrow_mut().chat_starting = true;
    });
    assert_eq!(w.line(), STARTING_LINE);
    assert!(!w.visible(), "an empty page is not shown");
    w.typed("helo");
    w.press(key("Backspace"));
    w.typed("lo");
    w.press(key("Enter"));
    w.typed("you");
    assert_eq!(w.put_in(&w.id), "");
    w.fake().chat_event(|tab| WebEvent::Ready { tab });
    w.page_ready();
    assert_eq!(w.put_in(&w.id), "helo[Backspace]lo\nyou");
    assert!(w.visible() && w.has_keys());
    assert_eq!(w.line(), "");
    w.shells_heard_nothing();
}

#[test]
fn a_page_that_stops_comes_back_once_by_itself_and_no_letter_is_lost() {
    let w = world();
    w.page_ends();
    assert_eq!(w.line(), STARTING_LINE);
    assert!(!w.f.h.comp.get_chat_again());
    assert!(!w.has_keys(), "a dead page keeps no keyboard");
    assert!(w.fake().view(&Slot::chat()).is_none());
    w.typed("still ");
    w.wait(CHAT_BACK_MS);
    assert_eq!(w.opened(), 2);
    w.typed("here");
    w.page_ready();
    assert_eq!(w.put_in(&w.id), "still here");
    assert!(w.visible() && w.has_keys());
    assert_eq!(w.line(), "");
    w.shells_heard_nothing();
}

#[test]
fn a_page_that_stops_again_and_again_starts_only_when_the_person_says_so() {
    let w = world();
    for round in 1..=3 {
        // It ends right after it said that it is there: once it comes back, then never by itself.
        for _ in 0..4 {
            w.page_ends();
            w.wait(CHAT_BACK_MS);
            if w.line() == STARTING_LINE {
                w.page_ready();
            }
            w.wait(120_000);
        }
        assert_eq!(w.opened(), 2 * round);
        assert_eq!(w.line(), ENDED_LINE);
        w.f.ctl.borrow_mut().chat_again();
        w.turn();
        w.page_ready();
        assert_eq!(w.opened(), 2 * round + 1);
    }
}

#[test]
fn a_page_that_ends_while_its_tab_is_behind_or_goes_opens_nothing() {
    let w = world();
    w.second_tab();
    w.page_ends();
    w.wait(CHAT_BACK_MS);
    assert_eq!(w.opened(), 1, "nobody looks at it");
    w.bring(&w.id);
    assert_eq!(w.opened(), 2);
    w.page_ready();
    // The last chat tab closes while a page is on its way back.
    let w = world();
    w.page_ends();
    let id = w.id.clone();
    w.f.ctl.borrow_mut().set_chat_tab(&id, false);
    w.wait(CHAT_BACK_MS);
    assert_eq!((w.opened(), w.line()), (1, String::new()));
}

#[test]
fn a_page_that_cannot_start_does_not_try_by_itself() {
    for (missing_runtime, line) in [(true, RUNTIME_LINE), (false, FAILED_LINE)] {
        let w = world_with(Opts::default(), |_| {});
        w.fake().chat_event(move |tab| WebEvent::Failed {
            tab,
            why: String::new(),
            missing_runtime,
        });
        w.turn();
        w.wait(120_000);
        assert_eq!((w.opened(), w.line()), (1, line.to_string()));
        assert!(w.f.h.comp.get_chat_again());
    }
}

#[test]
fn a_page_that_stops_twice_says_so_and_what_is_typed_waits_for_try_again() {
    let w = world();
    w.page_ends();
    w.wait(CHAT_BACK_MS);
    w.page_ready();
    w.page_ends();
    assert_eq!(w.line(), ENDED_LINE);
    assert!(w.f.h.comp.get_chat_again());
    assert!(!w.has_keys(), "a dead page keeps no keyboard");
    assert!(w.fake().view(&Slot::chat()).is_none());
    w.typed("still here");
    w.shells_heard_nothing();
    // It does not start again by itself.
    w.wait(CHAT_BACK_MS);
    assert!(w.fake().view(&Slot::chat()).is_none());
    let (x, y) = (
        w.f.h.comp.get_chat_again_mx(),
        w.f.h.comp.get_chat_again_my(),
    );
    w.f.h.click(x, y);
    w.turn();
    assert_eq!(w.line(), STARTING_LINE);
    w.page_ready();
    assert_eq!(w.put_in(&w.id), "still here");
    assert!(w.visible() && w.has_keys());
    w.shells_heard_nothing();
}

#[test]
fn a_page_that_never_answers_or_cannot_be_made_says_so() {
    let w = world_with(Opts::default(), |_| {});
    w.f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(crate::web_ctl::WebMsgBox(
            crate::web_ctl::WebMsg::ChatStartOver,
        )));
    w.turn();
    assert_eq!(w.line(), FAILED_LINE);
    assert!(w.f.h.comp.get_chat_again());
    // No chat view at all (the Mac, for now): a line, no button, and the keys are still not the shell's.
    let w = world_with(Opts::default(), |k| k.state.borrow_mut().no_chat = true);
    assert_eq!(w.line(), NONE_LINE);
    assert!(!w.f.h.comp.get_chat_again());
    w.typed("x");
    w.shells_heard_nothing();
}

// ---- what comes and goes over the page --------------------------------------------------------------------------------

#[test]
fn a_toast_that_comes_and_goes_leaves_the_page_shown_and_the_keys_with_it() {
    let w = world();
    let asks = w.asks();
    let c = &w.f.h.comp;
    let top = w.fake().view(&Slot::chat()).unwrap().bounds.y;
    for on in [true, false] {
        c.set_staged_toast(if on { "Build ready" } else { "" }.into());
        c.set_account_toast(if on { "Another account" } else { "" }.into());
        w.turn();
        assert!(c.get_overlay_open() == on, "it is an overlay for a panel");
        assert!(w.visible() && w.has_keys());
        let y = w.fake().view(&Slot::chat()).unwrap().bounds.y;
        assert_eq!(y > top, on, "the page is under it, not behind it");
    }
    assert_eq!(w.asks(), asks, "the keyboard never moved");
    assert!(
        !w.fake()
            .calls()
            .iter()
            .any(|c| matches!(c, Call::CaptureView(..)))
    );
}

#[test]
fn a_menu_takes_the_keys_at_once_and_the_chat_has_them_again_after_it() {
    let w = world();
    w.fake().state.borrow_mut().still_silent = true;
    let c = w.f.ctl.clone();
    c.borrow_mut().open_space_menu(100.0, 300.0);
    w.turn();
    assert!(w.f.h.comp.get_menu_open());
    assert!(!w.has_keys(), "at once, not after the picture");
    w.press(key("Escape"));
    assert!(!w.f.h.comp.get_menu_open());
    assert!(w.visible() && w.has_keys());
    w.shells_heard_nothing();
}

#[test]
fn a_dialog_takes_the_keys_and_the_chat_has_them_again_after_it() {
    let w = world();
    let c = &w.f.h.comp;
    c.set_dialog_open(true);
    w.turn();
    assert!(!w.has_keys());
    assert!(!w.visible(), "a picture stands in its place");
    // The dialog's own keys are not the chat's.
    assert_eq!(w.f.key(key("a")), KeyOutcome::Slint);
    c.set_dialog_open(false);
    w.turn();
    assert!(w.visible() && w.has_keys());
    assert_eq!(w.put_in(&w.id), "");
    w.shells_heard_nothing();
}

#[test]
fn what_is_typed_while_the_page_is_hidden_for_its_picture_goes_in_the_field() {
    let w = world();
    // An overlay that takes no key itself.
    w.f.h.comp.set_overlay_visible(true);
    w.turn();
    assert!(!w.visible());
    w.typed("abc");
    assert_eq!(w.put_in(&w.id), "abc");
    w.f.h.comp.set_overlay_visible(false);
    w.turn();
    w.answer_focus();
    w.typed("d");
    assert_eq!(w.put_in(&w.id), "abcd");
    assert!(w.visible() && w.has_keys());
    w.shells_heard_nothing();
}

#[test]
fn an_editing_key_while_the_page_is_hidden_reaches_the_field_in_its_place() {
    let w = world();
    w.f.h.comp.set_overlay_visible(true);
    w.turn();
    w.typed("ab");
    w.press(key("Backspace"));
    w.typed("c");
    for k in ["ArrowLeft", "Delete", "Home", "End"] {
        w.press(key(k));
    }
    w.press(ctrl("a", "KeyA"));
    // A paste keeps its place, and so does the key after it.
    w.f.clip.set_text("xy");
    assert_eq!(w.f.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
    assert_eq!(w.f.key(key("Backspace")), KeyOutcome::Consumed);
    let want = "ab[Backspace]c[ArrowLeft][Delete][Home][End][SelectAll]xy[Backspace]";
    w.f.pump_until("the paste", |_| w.put_in(&w.id).ends_with("xy[Backspace]"));
    assert_eq!(w.put_in(&w.id), want);
    w.shells_heard_nothing();
}

#[test]
fn a_page_that_stops_behind_a_dialog_leaves_its_line_and_no_picture() {
    let w = world();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    w.fake().state.borrow_mut().still = Some(png.into_inner());
    w.f.h.comp.set_dialog_open(true);
    w.turn();
    w.f.pump_until("the picture", |f| f.h.comp.get_chat_has_still());
    w.fake().chat_event(|tab| WebEvent::Gone {
        tab,
        why: flare_web::PAGE_ENDED.into(),
    });
    w.turn();
    w.f.h.comp.set_dialog_open(false);
    w.turn();
    assert!(!w.f.h.comp.get_chat_has_still());
    assert_eq!(w.line(), STARTING_LINE);
}

fn a_picture() -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

#[test]
fn the_page_goes_only_when_its_picture_is_in_place() {
    let w = world();
    w.fake().state.borrow_mut().still = Some(a_picture());
    w.f.h.comp.set_dialog_open(true);
    w.turn();
    assert!(!w.has_keys(), "the dialog has them at once");
    w.f.pump_until("the picture", |f| {
        let there = f.h.comp.get_chat_has_still();
        assert!(w.visible(), "empty ground would show");
        there
    });
    // One frame more, so that it is drawn.
    w.wait(STILL_DRAWN_MS);
    assert!(!w.visible() && w.f.h.comp.get_chat_has_still());
    w.f.h.comp.set_dialog_open(false);
    w.turn();
    assert!(w.visible() && !w.f.h.comp.get_chat_has_still());
}

#[test]
fn a_picture_that_cannot_be_read_does_not_keep_the_page_over_a_menu() {
    let w = world();
    w.fake().state.borrow_mut().still = Some(b"no picture".to_vec());
    w.f.h.comp.set_dialog_open(true);
    w.turn();
    // No time passes: the word of the decoder is enough.
    w.f.pump_until("the page to go", |_| !w.visible());
    assert!(!w.f.h.comp.get_chat_has_still());
}

#[test]
fn a_page_that_hangs_is_hidden_when_its_picture_is_late() {
    let w = world();
    w.fake().state.borrow_mut().still_silent = true;
    w.f.h.comp.set_dialog_open(true);
    w.turn();
    assert!(w.visible(), "the picture is asked for");
    let token = w
        .fake()
        .calls()
        .iter()
        .rev()
        .find_map(|c| match c {
            Call::CaptureView(_, t) => Some(*t),
            _ => None,
        })
        .unwrap();
    // The timer's word.
    w.f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(crate::web_ctl::WebMsgBox(
            crate::web_ctl::WebMsg::ChatStill { token, image: None },
        )));
    w.turn();
    assert!(!w.visible());
    // The picture comes after all (a busy PC): it takes the empty place, and goes with the dialog.
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = Some(png.into_inner());
    w.fake()
        .chat_event(move |tab| WebEvent::Still { tab, token, png });
    w.turn();
    w.f.pump_until("the late picture", |f| f.h.comp.get_chat_has_still());
    w.f.h.comp.set_dialog_open(false);
    w.turn();
    assert!(w.visible() && !w.f.h.comp.get_chat_has_still());
}

// ---- tabs -----------------------------------------------------------------------------------------------------------

#[test]
fn a_tab_switch_gives_each_tab_its_own_letters() {
    let w = world_with(Opts::default(), |k| {
        k.state.borrow_mut().chat_starting = true;
    });
    // Typed in the first chat while the engine starts, then in the second.
    w.typed("one");
    let two = w.second_tab();
    w.f.ctl.borrow_mut().set_chat_tab(&two, true);
    w.turn();
    w.typed("two");
    w.page_ready();
    assert_eq!(w.put_in(&two), "two");
    assert_eq!(w.put_in(&w.id), "", "not on screen: nothing goes in yet");
    w.bring(&w.id);
    assert_eq!(w.put_in(&w.id), "one");
    assert_eq!(w.put_in(&two), "two");
    // The page was told of the tab before it got its letters.
    let t: Vec<(String, String)> = w
        .posts()
        .iter()
        .filter(|m| m["t"] != "focus")
        .map(|m| {
            (
                m["t"].as_str().unwrap().into(),
                m["chat"].as_str().unwrap().into(),
            )
        })
        .collect();
    let want = |t: &str, c: &str| (t.to_string(), c.to_string());
    assert_eq!(
        t,
        [
            want("chat", &two),
            want("insert", &two),
            want("chat", &w.id),
            want("insert", &w.id)
        ]
    );
    w.shells_heard_nothing();
}

#[test]
fn a_terminal_tab_beside_a_chat_tab_types_in_its_own_shell() {
    let w = world();
    let two = w.second_tab();
    assert!(!w.has_keys());
    assert!(!w.f.h.comp.get_chat_on());
    assert_eq!(w.f.key(key("a")), KeyOutcome::Pty);
    w.bring(&w.id);
    assert!(w.has_keys());
    // Back to the terminal of the same tab.
    let id = w.id.clone();
    w.f.ctl.borrow_mut().set_chat_tab(&id, false);
    w.turn();
    assert!(!w.has_keys());
    assert_eq!(w.f.key(key("a")), KeyOutcome::Pty);
    assert_eq!(w.put_in(&w.id), "");
    let _ = two;
}

#[test]
fn a_held_ctrl_tab_from_the_page_ends_with_its_release_and_then_the_chat_has_the_keys() {
    let w = world();
    set_tab_switch(&w.f.prefs, TabSwitch::Recent);
    let two = w.second_tab();
    w.f.ctl.borrow_mut().set_chat_tab(&two, true);
    w.turn();
    w.answer_focus();
    assert!(w.has_keys());
    // Ctrl+Tab in the page: the window has to hear Ctrl go up.
    assert!(w.page_key(0x09, true, false));
    assert_eq!(w.f.ctl.borrow().front_id().as_deref(), Some(w.id.as_str()));
    assert!(!w.has_keys(), "the walk is not over");
    let mut up = KeyEvent::new("Control", "ControlLeft");
    up.pressed = false;
    w.f.ctl.borrow_mut().on_key_up(&up);
    w.turn();
    assert!(!w.f.ctl.borrow().model().walking());
    assert!(w.has_keys());
    w.shells_heard_nothing();
}

// ---- the keyboard ---------------------------------------------------------------------------------------------------

#[test]
fn coming_back_to_the_window_gives_the_page_the_keys() {
    let w = world();
    // Alt+Tab away: the page loses them and so does the window.
    w.fake()
        .chat_event(|tab| WebEvent::Focus { tab, has: false });
    w.f.ctl.borrow_mut().focused = false;
    w.turn();
    assert!(!w.has_keys(), "another app has the keyboard");
    let asks = w.asks();
    // And back: the system gives it to the window, never to the page.
    w.f.ctl.borrow_mut().on_focus(true);
    w.turn();
    assert!(w.has_keys());
    assert_eq!(w.asks(), asks + 1);
}

#[test]
fn a_key_that_reaches_the_window_goes_in_the_field_and_brings_the_keyboard_back() {
    let w = world();
    let asks = w.asks();
    // Something took the keyboard and nobody said so.
    w.typed("q");
    assert_eq!(w.put_in(&w.id), "q");
    assert!(w.asks() > asks);
    w.shells_heard_nothing();
}

#[test]
fn a_press_on_the_window_lets_go_and_a_field_of_the_window_keeps_the_keys() {
    let w = world();
    w.f.ctl.borrow_mut().on_pointer_down();
    assert!(!w.has_keys());
    w.f.h.comp.set_rename_id(w.id.as_str().into());
    w.focus(false);
    // The window is still the one in use (with no window of the system's the test has to say so).
    w.f.ctl.borrow_mut().on_focus(true);
    w.turn();
    assert!(!w.has_keys(), "the name field has them");
    assert_eq!(w.f.key(key("a")), KeyOutcome::Slint);
    w.f.h.comp.set_rename_id("".into());
    w.f.ctl.borrow_mut().focus_terminal();
    w.turn();
    assert!(w.has_keys());
    assert_eq!(w.put_in(&w.id), "");
}

#[test]
fn a_late_focus_of_the_page_does_not_take_the_keys_from_a_dialog() {
    let w = world_with(Opts::default(), |_| {});
    w.fake().chat_says(r#"{"t":"ready"}"#);
    w.turn();
    assert!(w.has_keys(), "asked, not answered yet");
    w.f.h.comp.set_dialog_open(true);
    w.turn();
    assert!(
        !w.has_keys(),
        "let go although the page never said it had it"
    );
    w.focus(true);
    assert!(!w.has_keys());
}

#[test]
fn escape_is_the_pages_also_twice_and_flares_shortcuts_come_back() {
    let w = world();
    assert!(!w.page_key(0x1B, false, false));
    assert!(!w.page_key(0x1B, false, false), "the second one too");
    assert!(w.has_keys());
    // Copy, paste, select all, plain Ctrl+F, Tab and letters are the page's.
    for (vk, ctrl, shift) in [
        (0x43, true, false),
        (0x56, true, false),
        (0x41, true, false),
        (0x44, true, false),
        (0x46, true, false),
        (0x09, false, true),
        (0x41, false, false),
        (0x0D, false, false),
    ] {
        assert!(!w.page_key(vk, ctrl, shift), "{vk:#x}");
    }
    // Ctrl+Shift+F searches a terminal nobody sees: Flare's key, and nothing happens.
    assert!(w.page_key(0x46, true, true));
    assert!(!w.f.h.comp.get_find_open());
    assert!(w.has_keys());
    // Ctrl+T, from the one table.
    let tabs = w.f.rows();
    assert!(w.page_key(0x54, true, false));
    assert_eq!(w.f.rows(), tabs + 1);
    w.shells_heard_nothing();
}

#[test]
fn an_input_methods_text_a_paste_and_a_dropped_file_never_reach_the_shell() {
    let w = world();
    w.f.clip.set_text("one\r\ntwo");
    assert_eq!(typing_now(&w.f.h.comp), Typing::Nobody);
    assert!(matches!(
        ime_text(&w.kp, "\u{3042}"),
        EventResult::PreventDefault
    ));
    // What is typed after a paste waits for its text.
    assert_eq!(w.f.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
    assert_eq!(w.f.key(key("!")), KeyOutcome::Consumed);
    w.f.pump_until("the paste", |_| w.put_in(&w.id).ends_with('!'));
    assert_eq!(w.put_in(&w.id), "\u{3042}one\ntwo!");
    w.f.ctl
        .borrow_mut()
        .on_dropped_path("C:\\a\\x.txt".into(), (500.0, 300.0));
    w.f.key(KeyEvent::new("F11", "F11"));
    w.shells_heard_nothing();
}

#[test]
fn what_is_held_has_a_limit() {
    let w = world_with(Opts::default(), |k| {
        k.state.borrow_mut().chat_starting = true;
    });
    let id = w.id.clone();
    {
        let mut c = w.f.ctl.borrow_mut();
        c.web.chat_insert(&id, &"a".repeat(HOLD_MAX));
        c.web.chat_insert(&id, "b");
    }
    w.page_ready();
    assert_eq!(w.put_in(&w.id).len(), HOLD_MAX);
}

// ---- the channel -----------------------------------------------------------------------------------------------------

#[test]
fn the_page_is_heard_word_for_word_and_filled_by_whoever_hears_it() {
    let (f, h, _) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let hear = Arc::clone(&said);
    {
        let mut c = f.ctl.borrow_mut();
        c.web.set_chat_doc("<p>the chat</p>");
        c.web
            .set_chat_hear(Rc::new(move |s| hear.lock().unwrap().push(s.to_string())));
        assert!(!c.web.chat_post("{}"), "no page yet");
    }
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    let id = w.id.clone();
    w.f.ctl.borrow_mut().set_chat_tab(&id, true);
    w.turn();
    assert_eq!(
        w.fake().state.borrow().chat_doc.as_deref(),
        Some("<p>the chat</p>")
    );
    w.page_ready();
    w.fake().chat_says(r#"{"t":"stop","chat":"x"}"#);
    w.turn();
    assert_eq!(
        *said.lock().unwrap(),
        [r#"{"t":"ready"}"#, r#"{"t":"stop","chat":"x"}"#]
    );
    // The page draws no chat yet: nobody can type in it, as it could not say whose text that is. The keys are held.
    assert!(!w.has_keys() && !w.visible());
    assert_eq!(w.line(), STARTING_LINE);
    w.typed("a");
    assert_eq!(w.put_in(&id), "");
    {
        let mut c = w.f.ctl.borrow_mut();
        assert_eq!(c.web.chat_wants(), Some(id.as_str()));
        let part = |t: &str| format!(r#"{{"t":"{t}","chat":"{id}"}}"#);
        let (theme, chat, draft) = (part("theme"), part("chat"), part("draft"));
        assert!(
            c.web
                .chat_show(&id, Some(theme.as_str()), &chat, Some(draft.as_str()))
        );
    }
    w.turn();
    // The stored draft comes before the letters: it takes the whole field.
    let order: Vec<String> = w
        .posts()
        .iter()
        .map(|m| m["t"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(order, ["theme", "chat", "draft", "insert", "focus"]);
    assert_eq!(w.put_in(&id), "a");
    assert!(w.visible() && w.has_keys());
    // Loaded anew, it knows no chat again.
    w.fake().chat_says(r#"{"t":"ready"}"#);
    w.turn();
    assert!(!w.has_keys() && !w.visible());
}

#[test]
fn with_the_test_switch_a_new_tab_shows_the_test_page_and_keeps_its_shell() {
    let (f, h, _) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    f.ctl.borrow_mut().chat_tabs.test = true;
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    assert!(
        !w.f.h.comp.get_chat_on(),
        "the tab that was there is as before"
    );
    let new = w.second_tab();
    assert!(w.f.h.comp.get_chat_on());
    w.page_ready();
    assert!(w.has_keys());
    let doc = w.fake().state.borrow().chat_doc.clone().unwrap();
    assert!(doc.contains("Chat test page"));
    w.f.pump_until("the shell behind it", |f| f.shell_of_tab(&new).is_some());
}

// ---- the second look -------------------------------------------------------------------------------------------------

#[test]
fn a_refused_link_or_a_dropped_file_leaves_the_page_as_it_is() {
    let w = world();
    let loaded = |nav: u64| {
        move |tab: String| WebEvent::Loaded {
            tab,
            url: String::new(),
            ok: false,
            status: "14".into(),
            nav,
        }
    };
    let begins = |nav: u64| {
        move |tab: String| WebEvent::Loading {
            tab,
            url: String::new(),
            nav,
        }
    };
    w.fake().chat_event(begins(1));
    // The browser ends a navigation that was refused as a failed load, and never said that it began.
    w.fake().chat_event(loaded(2));
    w.turn();
    assert_eq!(w.line(), "");
    assert!(w.visible() && w.has_keys());
    // Its own page that does not load is another thing.
    w.fake().chat_event(begins(3));
    w.fake().chat_event(loaded(3));
    w.turn();
    assert_eq!(w.line(), FAILED_LINE);
}

/// A web page in the panel beside the chat, up and without the keyboard.
fn with_panel() -> World {
    let w = world();
    w.f.ctl
        .borrow_mut()
        .open_web_link(&w.id, "https://example.com/");
    w.turn();
    w.f.ctl.borrow_mut().focus_terminal();
    w.turn();
    w.answer_focus();
    assert!(w.f.h.comp.get_panel_shown() && w.has_keys());
    w
}

fn panel_focus(w: &World, has: bool) {
    w.fake().say(WebEvent::Focus {
        tab: w.id.clone(),
        has,
    });
    w.turn();
}

#[test]
fn the_panel_chord_gives_the_web_panel_the_keys_and_the_chat_does_not_take_them_back() {
    let w = with_panel();
    let asks = w.asks();
    assert!(w.page_key(0x4F, true, true));
    let asked = w.fake().calls().contains(&Call::Focus(w.id.clone()));
    assert!(asked, "the panel's page is asked");
    // Before it answers, the window looks many times.
    w.f.ctl.borrow_mut().refresh();
    w.turn();
    assert!(!w.has_keys());
    assert_eq!(w.asks(), asks);
    w.focus(false);
    panel_focus(&w, true);
    assert!(!w.has_keys() && w.asks() == asks);
    // And back.
    w.f.ctl.borrow_mut().focus_terminal();
    w.turn();
    assert!(w.has_keys());
    w.shells_heard_nothing();
}

#[test]
fn a_click_in_the_web_panel_or_another_app_keeps_the_keys_there() {
    let w = with_panel();
    let asks = w.asks();
    let at_window = Rc::new(Cell::new(false));
    let read = at_window.clone();
    w.f.ctl.borrow_mut().chat_tabs.window_has_keyboard = Rc::new(move |_| read.get());
    // The chat hears of its loss first, while the window still counts as the one in use.
    w.focus(false);
    assert_eq!(w.asks(), asks, "it does not fight for them");
    panel_focus(&w, true);
    assert_eq!(w.asks(), asks);
    assert!(!w.has_keys());
    // The panel lets go to the window: the chat's again.
    at_window.set(true);
    panel_focus(&w, false);
    assert!(w.has_keys());
}

#[test]
fn a_quick_ctrl_tab_whose_release_only_the_page_heard_is_over() {
    let w = world();
    set_tab_switch(&w.f.prefs, TabSwitch::Recent);
    let two = w.second_tab();
    w.f.ctl.borrow_mut().set_chat_tab(&two, true);
    w.turn();
    w.answer_focus();
    w.f.ctl.borrow_mut().chat_tabs.ctrl_down = Rc::new(|_| false);
    assert!(w.page_key(0x09, true, false));
    assert!(!w.f.ctl.borrow().model().walking());
    assert!(w.has_keys());
}

#[test]
fn a_find_bar_that_was_open_does_not_hide_the_chat() {
    let (f, h, _) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    w.f.key(ctrl("f", "KeyF"));
    w.turn();
    assert!(w.f.h.comp.get_find_open());
    w.f.ctl.borrow_mut().set_chat_tab(&w.id, true);
    w.turn();
    w.page_ready();
    assert!(!w.f.h.comp.get_find_open());
    assert!(w.visible() && w.has_keys());
}

#[test]
fn a_launcher_left_open_eats_no_key_of_the_chat() {
    let (f, h, _) = live(Opts::default());
    let made = with_fake(&f, |_| {});
    let id = f.ctl.borrow().front_id().unwrap();
    let kp = key_path_with(&f, Some(h), Rc::<DrawerView>::default());
    let w = World { f, made, id, kp };
    w.turn();
    w.f.ctl.borrow_mut().launcher_clicked();
    assert!(w.f.h.comp.get_launcher_open());
    w.f.ctl.borrow_mut().set_chat_tab(&w.id, true);
    w.turn();
    assert!(!w.f.h.comp.get_launcher_open());
    w.press(key("Enter"));
    w.press(key("ArrowUp"));
    w.page_ready();
    assert_eq!(w.put_in(&w.id), "\n[ArrowUp]");
}

#[test]
fn a_letter_in_two_steps_and_an_input_methods_text_are_whole() {
    let w = world();
    let asks = w.asks();
    // The keyboard stays with the window until the letter that a dead key begins is there.
    w.press(key("Dead"));
    w.press(key("Process"));
    assert_eq!(w.asks(), asks);
    w.typed("\u{e9}");
    assert_eq!(w.asks(), asks + 1);
    w.answer_focus();
    // An input method's text in the window: the page did not have the keyboard, and is asked again.
    let taken = ime_text(&w.kp, "\u{3042}");
    assert!(matches!(taken, EventResult::PreventDefault));
    w.turn();
    assert_eq!(w.asks(), asks + 2);
    assert_eq!(w.put_in(&w.id), "\u{e9}\u{3042}");
}

#[test]
fn selecting_and_word_keys_reach_the_field_too() {
    let w = world();
    w.f.h.comp.set_overlay_visible(true);
    w.turn();
    w.press(key("ArrowUp"));
    w.press(key("PageDown"));
    w.press(key("Home").shift());
    w.press(key("ArrowLeft").ctrl());
    w.press(key("ArrowRight").ctrl().shift());
    w.press(key("Backspace").ctrl());
    // Cut, and a step no field has.
    w.press(key("Delete").shift());
    w.press(key("ArrowUp").ctrl());
    assert_eq!(
        w.put_in(&w.id),
        "[ArrowUp][PageDown][shift Home][word ArrowLeft][shift word ArrowRight][word Backspace]"
    );
    w.shells_heard_nothing();
}

#[test]
fn a_page_that_was_asked_and_never_answers_does_not_hide_that_the_window_lost_the_keyboard() {
    let w = world_with(Opts::default(), |_| {});
    w.fake().chat_says(r#"{"t":"ready"}"#);
    w.turn();
    assert!(w.has_keys(), "asked");
    assert!(!w.f.ctl.borrow().web.any_focus());
    w.focus(true);
    assert!(w.f.ctl.borrow().web.any_focus());
}
