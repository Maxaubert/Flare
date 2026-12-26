//! A page's dialogs (rule 1781): never the browser's own window. The agent's navigation answers the leave-page
//! question Leave, the agent using the page is told and answers with Enter or Escape (or is dismissed in time), and
//! the person gets Flare's own dialog. The fake backend plays the browser.

use std::sync::mpsc::{Receiver, TryRecvError};

use flare_ctl::code;
use flare_surfaces::agent_job::Op as AgentOp;
use flare_surfaces::agent_web::{WaitFor, parse_key};
use flare_web::fake::{Call, FakeWeb};
use flare_web::{DialogKind, WebEvent};
use serde_json::Value;

use super::*;
use crate::ctl_app::{CtlOp, NavTo};
use crate::web_ctl::dialogs::AGENT_DIALOG_MS;
use crate::web_ctl::{WebMsg, WebMsgBox};

const PAGE: &str = "https://flare-test.local/index.html";
const TWO: &str = "https://flare-test.local/two.html";

type Slot = Rc<RefCell<Option<FakeWeb>>>;
type Answer = Receiver<Result<Value, flare_ctl::CtlError>>;

fn with_fake(f: &Fx) -> Slot {
    let slot: Slot = Rc::default();
    let keep = slot.clone();
    f.ctl.borrow_mut().set_web_factory(Box::new(move |sink| {
        let fake = FakeWeb::new(sink);
        *keep.borrow_mut() = Some(fake.clone());
        Box::new(fake)
    }));
    slot
}

fn fake(slot: &Slot) -> FakeWeb {
    slot.borrow().clone().expect("the browser was made")
}

fn ask(f: &Fx, op: CtlOp) -> Answer {
    let (tx, rx) = std::sync::mpsc::channel();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Ctl(crate::ctl_app::CtlRequestBox(
            crate::ctl_app::CtlRequest {
                op,
                deadline: Instant::now() + Duration::from_secs(5),
                reply: tx,
            },
        )));
    rx
}

fn agent(f: &Fx, tab: &str, op: AgentOp) -> Answer {
    ask(
        f,
        CtlOp::BrowserAgent {
            tab: tab.into(),
            op,
            cancel: flare_ctl::CancelFlag::default(),
        },
    )
}

fn press(f: &Fx, tab: &str, key: &str) -> Answer {
    agent(
        f,
        tab,
        AgentOp::Press {
            key: parse_key(key).unwrap(),
        },
    )
}

fn finish(fake: &FakeWeb, tab: &str, url: &str, nav: u64) {
    fake.say(WebEvent::Loading {
        tab: tab.into(),
        url: url.into(),
        nav,
    });
    fake.say(WebEvent::Loaded {
        tab: tab.into(),
        url: url.into(),
        ok: true,
        status: "0".into(),
        nav,
    });
}

/// A tab in front with the browser up and the page loaded.
fn up(f: &Fx, slot: &Slot) -> String {
    let id = f.ctl.borrow().front_id().unwrap();
    let rx = ask(
        f,
        CtlOp::BrowserOpen {
            tab: id.clone(),
            url: PAGE.into(),
            agent: true,
        },
    );
    finish(&fake(slot), &id, PAGE, 1);
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
    id
}

fn dialog(slot: &Slot, tab: &str, id: u64, kind: DialogKind, message: &str) {
    fake(slot).say(WebEvent::Dialog {
        tab: tab.into(),
        id,
        kind,
        message: message.into(),
        default: "Max".into(),
        site: "flare-test.local".into(),
    });
}

/// The answers the fake was given: id, OK, text.
fn answers(slot: &Slot) -> Vec<(u64, bool, String)> {
    fake(slot)
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Dialog(id, ok, text) => Some((id, ok, text)),
            _ => None,
        })
        .collect()
}

fn agent_turn(f: &Fx, ms: u64) {
    f.ctl.borrow_mut().web.skip_clock(ms);
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(WebMsgBox(WebMsg::AgentTick)));
    f.pump();
}

/// A wait on the page that never answers: the agent's call is running.
fn running_wait(f: &Fx, tab: &str) -> Answer {
    let rx = agent(
        f,
        tab,
        AgentOp::Wait {
            what: WaitFor::Text("Saved".into()),
            timeout_ms: 30_000,
        },
    );
    f.pump();
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    rx
}

#[test]
fn the_agents_navigate_answers_the_leave_page_question_leave_and_finishes() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let rx = ask(
        &f,
        CtlOp::BrowserNavigate {
            tab: id.clone(),
            to: NavTo::Url(TWO.into()),
            agent: true,
        },
    );
    // The edited page asks "Leave site?" as the agent sends it on.
    dialog(&slot, &id, 7, DialogKind::Leave, "");
    f.pump();
    assert_eq!(
        answers(&slot),
        vec![(7, true, String::new())],
        "Leave, at once"
    );
    assert!(!f.h.comp.get_dialog_open(), "nothing asks the person");
    finish(&fake(&slot), &id, TWO, 2);
    f.pump();
    assert_eq!(rx.try_recv().unwrap().unwrap()["url"], TWO);
}

#[test]
fn the_agents_reload_and_back_answer_it_leave_too() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let rx = ask(
        &f,
        CtlOp::BrowserNavigate {
            tab: id.clone(),
            to: NavTo::Reload,
            agent: true,
        },
    );
    dialog(&slot, &id, 3, DialogKind::Leave, "");
    f.pump();
    assert_eq!(answers(&slot), vec![(3, true, String::new())]);
    finish(&fake(&slot), &id, PAGE, 2);
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
}

#[test]
fn a_dialog_up_when_the_agent_navigates_is_let_go_first() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 4, DialogKind::Confirm, "Discard?");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    let rx = ask(
        &f,
        CtlOp::BrowserNavigate {
            tab: id.clone(),
            to: NavTo::Url(TWO.into()),
            agent: true,
        },
    );
    assert_eq!(answers(&slot), vec![(4, false, String::new())], "dismissed");
    assert!(
        fake(&slot)
            .calls()
            .contains(&Call::Navigate(id.clone(), TWO.into()))
    );
    finish(&fake(&slot), &id, TWO, 2);
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
}

#[test]
fn a_dialog_during_the_agents_call_ends_the_call_with_its_kind_and_text() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 5, DialogKind::Confirm, "Delete\nthe \"table\"?");
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert_eq!(e.code, code::UNAVAILABLE);
    assert!(
        e.message.contains("confirm dialog from flare-test.local")
            && e.message.contains("\"Delete the 'table'?\"")
            && e.message.contains("browser_press Enter"),
        "{}",
        e.message
    );
    assert!(!f.h.comp.get_dialog_open(), "the agent's, not the person's");
    assert!(answers(&slot).is_empty(), "held for the agent");
    // Any other call is told the same at once and never reaches the page.
    let cdp_before = fake(&slot)
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Cdp(..)))
        .count();
    let look = agent(&f, &id, AgentOp::Look { picture: false });
    let e = look.try_recv().unwrap().unwrap_err();
    assert!(e.message.contains("confirm dialog"), "{}", e.message);
    let cdp_after = fake(&slot)
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Cdp(..)))
        .count();
    assert_eq!(cdp_before, cdp_after);
    // Escape is Cancel.
    let v = press(&f, &id, "Escape").try_recv().unwrap().unwrap();
    assert_eq!(v["dialog"], "confirm");
    assert_eq!(v["answer"], "cancel");
    assert_eq!(answers(&slot), vec![(5, false, String::new())]);
    // The page is free again: the next call goes to it.
    let look = agent(&f, &id, AgentOp::Look { picture: false });
    f.pump();
    assert!(matches!(look.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn the_agent_answers_an_alert_with_enter_and_a_prompt_with_its_typed_text() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 8, DialogKind::Alert, "Saved");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    let v = press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    assert_eq!(
        (v["dialog"].as_str(), v["answer"].as_str()),
        (Some("alert"), Some("ok"))
    );
    // Within the hold after the call, a prompt is the agent's too.
    dialog(&slot, &id, 9, DialogKind::Prompt, "Your name?");
    f.pump();
    let v = agent(
        &f,
        &id,
        AgentOp::Type {
            text: "Ada".into(),
            target: None,
        },
    )
    .try_recv()
    .unwrap()
    .unwrap();
    assert_eq!(
        (v["typed"].as_u64(), v["dialog"].as_str()),
        (Some(3), Some("prompt"))
    );
    // A key with a modifier is no answer.
    let e = press(&f, &id, "Control+a").try_recv().unwrap().unwrap_err();
    assert!(e.message.contains("prompt dialog"), "{}", e.message);
    press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    assert_eq!(
        answers(&slot),
        vec![(8, true, String::new()), (9, true, "Ada".to_string())]
    );
}

#[test]
fn a_dialog_the_agent_never_answers_is_dismissed_in_time() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let _wait = running_wait(&f, &id);
    dialog(&slot, &id, 11, DialogKind::Leave, "");
    f.pump();
    agent_turn(&f, AGENT_DIALOG_MS - 1_000);
    assert!(answers(&slot).is_empty());
    agent_turn(&f, 2_000);
    assert_eq!(answers(&slot), vec![(11, false, String::new())], "Stay");
    assert!(
        f.ctl.borrow().web.dialogs_of(&id).is_empty(),
        "nothing is held after it"
    );
}

#[test]
fn the_persons_dialog_is_flares_own_with_the_pages_words() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    // No agent on the page: the person is asked.
    agent_turn(&f, 10_000);
    dialog(&slot, &id, 21, DialogKind::Confirm, "Delete **all**?");
    f.pump();
    f.h.advance(0);
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_title().as_str(),
        "flare-test.local says"
    );
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "OK");
    assert!(f.h.comp.get_dialog_cancel_shown());
    assert!(!f.h.comp.get_dialog_field_shown());
    // The agent cannot answer the person's dialog.
    let e = press(&f, &id, "Enter").try_recv().unwrap().unwrap_err();
    assert_eq!(e.message, crate::web_ctl::dialogs::PERSON_DIALOG);
    assert!(answers(&slot).is_empty());
    f.h.comp.invoke_dialog_cancel();
    assert!(!f.h.comp.get_dialog_open());
    assert_eq!(answers(&slot), vec![(21, false, String::new())]);
}

#[test]
fn the_persons_prompt_has_a_field_and_an_alert_has_ok_only() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, 10_000);
    dialog(&slot, &id, 31, DialogKind::Prompt, "Your name?");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    assert!(f.h.comp.get_dialog_field_shown());
    assert_eq!(f.h.comp.get_dialog_field_text().as_str(), "Max");
    f.h.comp.set_dialog_field_text("Grace".into());
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(answers(&slot), vec![(31, true, "Grace".to_string())]);
    assert!(!f.h.comp.get_dialog_field_shown(), "the field goes with it");
    dialog(&slot, &id, 32, DialogKind::Alert, "Done");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    assert!(!f.h.comp.get_dialog_cancel_shown(), "OK only");
    f.h.comp.invoke_dialog_confirm();
    assert!(!f.h.comp.get_dialog_open());
    assert!(
        f.h.comp.get_dialog_cancel_shown(),
        "back for the next question"
    );
    // The leave-page question of the person's own navigation: Leave or Stay.
    dialog(&slot, &id, 33, DialogKind::Leave, "");
    f.pump();
    assert_eq!(f.h.comp.get_dialog_title().as_str(), "Leave site?");
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "Leave");
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(answers(&slot).last(), Some(&(33, true, String::new())));
}

#[test]
fn a_persons_dialog_whose_page_went_comes_down_and_a_closed_tab_lets_its_dialog_go() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, 10_000);
    dialog(&slot, &id, 41, DialogKind::Alert, "Hi");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    fake(&slot).say(WebEvent::DialogGone {
        tab: id.clone(),
        id: 41,
    });
    f.pump();
    assert!(!f.h.comp.get_dialog_open());
    assert!(answers(&slot).is_empty(), "nothing to answer");
    // A dialog held when the tab closes is let go (the page goes on, unanswered).
    dialog(&slot, &id, 42, DialogKind::Confirm, "Sure?");
    f.pump();
    f.ctl.borrow_mut().web.close_tab(&id);
    assert_eq!(answers(&slot), vec![(42, false, String::new())]);
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_dialog_open());
}

#[test]
fn a_dialog_of_a_page_that_is_not_here_is_let_go() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let _id = up(&f, &slot);
    dialog(&slot, "no-such-tab", 51, DialogKind::Alert, "x");
    f.pump();
    assert_eq!(answers(&slot), vec![(51, false, String::new())]);
    assert!(!f.h.comp.get_dialog_open());
}

#[test]
fn a_late_answer_keeps_the_page_the_agents_so_the_next_dialog_is_too() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 61, DialogKind::Confirm, "Delete?");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    // The agent thinks for a while (its hold is long over), then answers OK.
    agent_turn(&f, 5_000);
    press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    // The page says "Deleted" at once: still the agent's, never a dialog on the person's screen.
    dialog(&slot, &id, 62, DialogKind::Alert, "Deleted");
    f.pump();
    assert!(!f.h.comp.get_dialog_open());
    let v = press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    assert_eq!(v["dialog"], "alert");
    assert_eq!(
        answers(&slot),
        vec![(61, true, String::new()), (62, true, String::new())]
    );
}

#[test]
fn a_dialog_soon_after_the_agents_call_is_its_and_long_after_the_persons() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    // The call ends with a dialog, the agent answers it (its last act on the page).
    dialog(&slot, &id, 70, DialogKind::Alert, "Saved");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    // 20 s later, past the hold: a page timer's alert is still the agent's.
    agent_turn(&f, 20_000);
    dialog(&slot, &id, 71, DialogKind::Alert, "Session ends soon");
    f.pump();
    assert!(!f.h.comp.get_dialog_open(), "the agent's");
    press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    // Long after the agent's last act, the page is the person's.
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    dialog(&slot, &id, 72, DialogKind::Alert, "Session ended");
    f.pump();
    assert!(f.h.comp.get_dialog_open(), "the person's");
}

#[test]
fn the_persons_input_on_the_page_takes_a_dialog_held_for_the_agent() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 81, DialogKind::Confirm, "Pay now?");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    assert!(!f.h.comp.get_dialog_open());
    // The person clicks the frozen page: the question is theirs, on Flare's dialog, Cancel first.
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(WebMsgBox(WebMsg::UserInput)));
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    assert!(
        f.h.comp.get_dialog_default_cancel(),
        "a confirm starts on Cancel"
    );
    let e = press(&f, &id, "Enter").try_recv().unwrap().unwrap_err();
    assert_eq!(e.message, crate::web_ctl::dialogs::PERSON_DIALOG);
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(answers(&slot), vec![(81, true, String::new())]);
    assert!(
        !f.h.comp.get_dialog_default_cancel(),
        "the next question has its own default"
    );
    // Nor is it dismissed by the agent's timer later.
    agent_turn(&f, AGENT_DIALOG_MS + 1_000);
    assert_eq!(answers(&slot).len(), 1);
}

/// The page as a picture (macOS, CEF): the person's press or key over the page box is the window's own input, not a
/// mouse poll. A press or a typed key on the page frozen by the agent's dialog hands the dialog over, as on Windows.
#[test]
fn the_persons_press_or_key_on_the_live_picture_takes_a_dialog_held_for_the_agent() {
    for key in [false, true] {
        let (f, _h, _) = live(Opts::default());
        let slot = with_fake(&f);
        let id = up(&f, &slot);
        // The backend draws the page (macOS): the window shows its picture and hands the box's input over.
        f.h.advance(0);
        fake(&slot).state.borrow_mut().frame = Some(flare_web::ViewFrame {
            width: 4,
            height: 2,
            bgra: std::sync::Arc::new([0xcc, 0x66, 0x33, 0xff].repeat(8)),
            serial: 1,
        });
        fake(&slot).say(WebEvent::Pump);
        f.pump();
        assert!(f.h.comp.get_panel_web_live(), "the picture is shown");
        let wait = running_wait(&f, &id);
        dialog(&slot, &id, 91, DialogKind::Confirm, "Pay now?");
        f.pump();
        assert!(wait.try_recv().unwrap().is_err(), "the call ended");
        assert!(!f.h.comp.get_dialog_open(), "the agent's");
        if key {
            f.h.comp.invoke_panel_web_key(true, "a".into(), 0, false);
        } else {
            f.h.comp.invoke_panel_web_pointer(0, 10.0, 20.0, 0, 0);
        }
        f.pump();
        assert!(f.h.comp.get_dialog_open(), "the person's now (key: {key})");
        let e = press(&f, &id, "Enter").try_recv().unwrap().unwrap_err();
        assert_eq!(e.message, crate::web_ctl::dialogs::PERSON_DIALOG);
    }
}

#[test]
fn the_persons_step_in_the_browser_bar_makes_the_page_theirs_even_right_after_the_agent() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    // The agent used the page a moment ago (its hold), then the person reloads from the bar.
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 91, DialogKind::Alert, "Saved");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    f.h.comp.invoke_panel_web_reload();
    f.pump();
    // The leave question the person's reload raises is the person's, on Flare's dialog.
    dialog(&slot, &id, 92, DialogKind::Leave, "");
    f.pump();
    assert!(
        f.h.comp.get_dialog_open(),
        "the person's step, the person's question"
    );
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(
        answers(&slot),
        vec![(91, true, String::new()), (92, true, String::new())]
    );
}

#[test]
fn a_dialog_held_for_the_agent_is_answered_before_the_persons_step() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 95, DialogKind::Confirm, "Discard?");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    assert!(!f.h.comp.get_dialog_open());
    let navs = |slot: &Slot| {
        fake(slot)
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Go(..)))
            .count()
    };
    let before = navs(&slot);
    f.h.comp.invoke_panel_web_reload();
    f.pump();
    assert!(f.h.comp.get_dialog_open(), "the person's now");
    assert_eq!(navs(&slot), before, "the step waits for the answer");
}

/// A clicked web link is the person's step too: it never answers a dialog that is up. The page stays, the dialog is the
/// person's now, and the link opens in the system browser.
#[test]
fn a_clicked_link_leaves_a_page_with_a_dialog_up_alone() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 97, DialogKind::Confirm, "Discard?");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    assert!(!f.h.comp.get_dialog_open());
    f.ctl.borrow_mut().open_web_link(&id, TWO);
    f.pump();
    assert!(f.h.comp.get_dialog_open(), "the person's now");
    assert!(answers(&slot).is_empty(), "nobody answered it for them");
    assert_eq!(f.log.borrow().urls, [TWO]);
    assert_eq!(f.ctl.borrow().panels.web_target(&id).as_deref(), Some(PAGE));
}

/// The same for a mini-app: its dialog is not answered with Cancel, and the app stays in the panel.
#[test]
fn a_clicked_link_leaves_a_mini_app_with_a_dialog_up_alone() {
    use flare_surfaces::app;
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = f.ctl.borrow().front_id().unwrap();
    let root = f.dir.path().join("apps");
    f.ctl.borrow_mut().set_apps_root(root.clone());
    let html = app::wrap_html("<p>hello</p>", false);
    let spec = app::write_app(&root, 1, &[(app::PAGE, html.as_bytes())], false).unwrap();
    let rx = ask(
        &f,
        CtlOp::ShowApp {
            tab: id.clone(),
            spec: spec.clone(),
            title: "Chart".into(),
            diagram: false,
        },
    );
    finish(&fake(&slot), &id, &spec.url, 1);
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
    f.ctl.borrow_mut().refresh();
    f.pump();
    dialog(&slot, &id, 98, DialogKind::Confirm, "Discard?");
    f.pump();
    f.ctl.borrow_mut().open_web_link(&id, TWO);
    f.pump();
    assert!(f.h.comp.get_dialog_open(), "the person's now");
    assert!(answers(&slot).is_empty(), "nobody answered it for them");
    assert_eq!(f.log.borrow().urls, [TWO]);
    let c = f.ctl.borrow();
    assert!(c.panels.is_app(&id));
    assert_eq!(c.panels.web_target(&id), Some(spec.url));
}

// ---- the browser's other windows: sign-in, client certificate, file picker, print, Save As (rule 1781) ----

fn withheld(slot: &Slot, tab: &str, kind: DialogKind) {
    fake(slot).say(WebEvent::Withheld {
        tab: tab.into(),
        kind,
        site: "flare-test.local".into(),
        popup: None,
    });
}

/// The fake's answers to sign-ins: id, user name, password.
fn sign_ins(slot: &Slot) -> Vec<(u64, String, String)> {
    fake(slot)
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::SignIn(id, u, p) => Some((id, u, p)),
            _ => None,
        })
        .collect()
}

/// What the backend was told of the browser's own file picker, in order.
fn native(slot: &Slot) -> Vec<bool> {
    fake(slot)
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::NativeUi(_, on) => Some(on),
            _ => None,
        })
        .collect()
}

fn panel_line(f: &Fx) -> String {
    f.h.comp.get_panel_sub().to_string()
}

#[test]
fn a_sign_in_on_the_agents_page_is_cancelled_and_the_agent_is_told_the_site_only() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 101, DialogKind::SignIn, "");
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert!(
        e.message.contains("flare-test.local asked for a sign-in")
            && e.message.contains("Ask the person to sign in"),
        "{}",
        e.message
    );
    assert_eq!(answers(&slot), vec![(101, false, String::new())]);
    assert!(sign_ins(&slot).is_empty());
    assert!(!f.h.comp.get_dialog_open(), "never on the person's screen");
    assert!(
        f.ctl.borrow().web.dialogs_of(&id).is_empty(),
        "nothing is held"
    );
}

/// An agent's navigation to a site that asks for a sign-in, up to the cancelled sign-in.
fn navigation_to_a_sign_in(f: &Fx, slot: &Slot, id: &str) -> (Answer, String) {
    let url = "https://flare-test.local/secret".to_string();
    let rx = ask(
        f,
        CtlOp::BrowserNavigate {
            tab: id.into(),
            to: NavTo::Url(url.clone()),
            agent: true,
        },
    );
    fake(slot).say(WebEvent::Loading {
        tab: id.into(),
        url: url.clone(),
        nav: 80,
    });
    dialog(slot, id, 104, DialogKind::SignIn, "");
    f.pump();
    assert_eq!(answers(slot).last(), Some(&(104, false, String::new())));
    (rx, url)
}

#[test]
fn a_navigation_to_a_sign_in_is_told_once_the_cancelled_navigation_has_ended() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let (rx, url) = navigation_to_a_sign_in(&f, &slot, &id);
    let ended = |nav: u64, status: &str| {
        fake(&slot).say(WebEvent::Loaded {
            tab: id.clone(),
            url: url.clone(),
            ok: false,
            status: status.into(),
            nav,
        });
        f.pump();
    };
    // The site's "sign in" ends the first one, and the browser starts it again: the agent is not told yet, or its
    // next navigation would be dropped with this one.
    ended(80, "17");
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    fake(&slot).say(WebEvent::Loading {
        tab: id.clone(),
        url: url.clone(),
        nav: 81,
    });
    ended(81, "9");
    let e = rx.try_recv().unwrap().unwrap_err();
    assert!(e.message.contains("asked for a sign-in"), "{}", e.message);
}

#[test]
fn a_navigation_to_a_sign_in_that_never_ends_is_told_in_time() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let (rx, _) = navigation_to_a_sign_in(&f, &slot, &id);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    agent_turn(&f, crate::web_ctl::dialogs::SIGN_IN_END_MS + 100);
    let e = rx.try_recv().unwrap().unwrap_err();
    assert!(e.message.contains("asked for a sign-in"), "{}", e.message);
}

#[test]
fn a_sign_in_on_the_persons_page_is_flares_dialog_with_a_hidden_password() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, 10_000);
    dialog(&slot, &id, 102, DialogKind::SignIn, "");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_title().as_str(),
        "Sign in to flare-test.local"
    );
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "Sign in");
    assert!(f.h.comp.get_dialog_field_shown() && f.h.comp.get_dialog_password_shown());
    assert_eq!(
        f.h.comp.get_dialog_field_placeholder().as_str(),
        "User name"
    );
    assert!(
        f.h.comp.get_dialog_default_cancel(),
        "Cancel is the default"
    );
    // The agent cannot answer it.
    let e = press(&f, &id, "Enter").try_recv().unwrap().unwrap_err();
    assert_eq!(e.message, crate::web_ctl::dialogs::PERSON_DIALOG);
    f.h.comp.set_dialog_field_text("ada".into());
    f.h.comp.set_dialog_password_text("secret".into());
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(
        sign_ins(&slot),
        vec![(102, "ada".to_string(), "secret".to_string())]
    );
    assert!(!f.h.comp.get_dialog_open());
    assert!(
        f.h.comp.get_dialog_password_text().is_empty() && !f.h.comp.get_dialog_password_shown(),
        "the password is not kept on the dialog"
    );
    assert!(
        !f.ctl.borrow().web_probe().to_string().contains("secret"),
        "nor in the state"
    );
    // Cancel (and Escape) sends nothing typed: the browser cancels it.
    dialog(&slot, &id, 103, DialogKind::SignIn, "");
    f.pump();
    f.h.comp.set_dialog_field_text("ada".into());
    f.h.comp.set_dialog_password_text("secret".into());
    f.h.comp.invoke_dialog_cancel();
    assert_eq!(
        sign_ins(&slot).last(),
        Some(&(103, String::new(), String::new()))
    );
    assert!(f.h.comp.get_dialog_password_text().is_empty());
}

#[test]
fn a_client_certificate_is_never_picked_and_the_agent_or_the_panel_says_so() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    withheld(&slot, &id, DialogKind::Certificate);
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert!(
        e.message
            .contains("flare-test.local asked for a client certificate"),
        "{}",
        e.message
    );
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    withheld(&slot, &id, DialogKind::Certificate);
    f.pump();
    f.ctl.borrow_mut().refresh();
    assert_eq!(
        panel_line(&f),
        "flare-test.local asked for a client certificate. Flare went on without one."
    );
    assert!(!f.h.comp.get_dialog_open());
}

#[test]
fn the_browsers_file_picker_is_allowed_only_for_the_persons_page_on_screen() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, 10_000);
    f.ctl.borrow_mut().refresh();
    assert_eq!(
        native(&slot).last(),
        Some(&true),
        "the person's page on screen"
    );
    // The agent's call takes it away before anything of the call reaches the page.
    let before = fake(&slot).calls().len();
    let wait = running_wait(&f, &id);
    let calls = fake(&slot).calls();
    let off = calls[before..]
        .iter()
        .position(|c| matches!(c, Call::NativeUi(_, false)))
        .expect("taken away");
    let first_cdp = calls[before..]
        .iter()
        .position(|c| matches!(c, Call::Cdp(..)))
        .unwrap_or(usize::MAX);
    assert!(off < first_cdp, "before the call's first step: {calls:?}");
    // A picker the page raises meanwhile is refused and the call is told.
    withheld(&slot, &id, DialogKind::File);
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert!(
        e.message
            .contains("the page asked for a file; Flare does not pick files for agents"),
        "{}",
        e.message
    );
    // Long after the agent, the person's page gets the browser's own picker again.
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    f.ctl.borrow_mut().refresh();
    assert_eq!(native(&slot).last(), Some(&true));
}

#[test]
fn a_page_opened_again_in_the_tab_starts_without_the_browsers_file_picker() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, 10_000);
    f.ctl.borrow_mut().refresh();
    assert_eq!(native(&slot).last(), Some(&true));
    // The panel closes: the backend keeps what it was told per tab, and a page the agent opens there while the tab is
    // behind is never told again.
    let rx = ask(&f, CtlOp::PanelClose { tab: id.clone() });
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
    assert_eq!(native(&slot).last(), Some(&false));
}

#[test]
fn a_file_picker_taken_just_as_the_person_came_back_is_asked_again() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    // The person clicks the page: the agent's call ends, the page is theirs.
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(WebMsgBox(WebMsg::UserInput)));
    f.pump();
    assert!(wait.try_recv().unwrap().is_err());
    // The click had raised a picker while the switch was still off: the person is asked to choose again.
    withheld(&slot, &id, DialogKind::File);
    f.pump();
    f.ctl.borrow_mut().refresh();
    assert_eq!(panel_line(&f), crate::web_ctl::dialogs::FILE_AGAIN);
    assert_eq!(native(&slot).last(), Some(&true));
}

#[test]
fn print_is_shown_for_the_person_on_screen_and_refused_for_the_agent() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let prints = |slot: &Slot| {
        fake(slot)
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Print(..)))
            .count()
    };
    let wait = running_wait(&f, &id);
    withheld(&slot, &id, DialogKind::Print);
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert!(
        e.message.contains("Flare does not print for agents"),
        "{}",
        e.message
    );
    assert_eq!(prints(&slot), 0);
    // The agent's Control+P and Control+Shift+P (the system's print dialog) never reach the page.
    for chord in ["Control+p", "Control+P", "Control+Shift+p"] {
        let e = press(&f, &id, chord).try_recv().unwrap().unwrap_err();
        assert_eq!(e.message, crate::web_ctl::dialogs::PRINT_AGENT, "{chord}");
    }
    // The person's page on screen: Flare shows the preview.
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    withheld(&slot, &id, DialogKind::Print);
    f.pump();
    assert_eq!(prints(&slot), 1);
}

#[test]
fn save_as_goes_through_only_for_the_person_on_screen() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 111, DialogKind::SaveAs, "");
    f.pump();
    let e = wait.try_recv().unwrap().unwrap_err();
    assert!(
        e.message.contains("Flare does not open Save As for agents"),
        "{}",
        e.message
    );
    assert_eq!(answers(&slot), vec![(111, false, String::new())]);
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    dialog(&slot, &id, 112, DialogKind::SaveAs, "");
    f.pump();
    assert_eq!(answers(&slot).last(), Some(&(112, true, String::new())));
    assert!(
        !f.h.comp.get_dialog_open(),
        "the browser's own Save As, on screen"
    );
}

// ---- the page's engine dies (rules 1781 and 1786 together) ----

fn gone(f: &Fx, slot: &Slot, tab: &str, why: &str) {
    fake(slot).say(WebEvent::Gone {
        tab: tab.into(),
        why: why.into(),
    });
    f.pump();
}

/// Flare's dialog for the person (a question, a sign-in) comes down with its page's browser, its hold is let go, and the
/// page that is opened again raises and answers dialogs of its own.
#[test]
fn a_dialog_for_the_person_goes_with_its_pages_engine_and_the_reopened_page_asks_again() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    f.ctl.borrow_mut().refresh();
    assert_eq!(native(&slot).last(), Some(&true));
    dialog(&slot, &id, 121, DialogKind::SignIn, "");
    dialog(&slot, &id, 122, DialogKind::Confirm, "Sure?");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    gone(&f, &slot, &id, flare_web::BROWSER_ENDED);
    f.h.advance(0);
    assert!(!f.h.comp.get_dialog_open(), "no dialog of a dead page");
    assert_eq!(
        answers(&slot),
        vec![(121, false, String::new()), (122, false, String::new())],
        "every hold is let go"
    );
    // The permission goes with the dead page; the new one is given its own once it is the person's on screen.
    assert!(
        native(&slot).windows(2).any(|w| w == [true, false]),
        "{:?}",
        native(&slot)
    );
    f.ctl.borrow_mut().refresh();
    f.h.advance(0);
    f.pump();
    finish(&fake(&slot), &id, PAGE, 3);
    f.pump();
    dialog(&slot, &id, 123, DialogKind::Alert, "Back");
    f.pump();
    assert!(f.h.comp.get_dialog_open(), "the reopened page asks");
    f.h.comp.invoke_dialog_confirm();
    assert_eq!(answers(&slot).last(), Some(&(123, true, String::new())));
}

/// A page whose own process ended is not opened again by itself: its dialog goes all the same, and no file picker of the
/// browser's own is allowed over the dead page.
#[test]
fn a_dialog_goes_when_only_the_pages_process_ended() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    agent_turn(&f, crate::web_ctl::dialogs::AGENT_OWNS_MS + 1_000);
    f.ctl.borrow_mut().refresh();
    dialog(&slot, &id, 131, DialogKind::Prompt, "Your name?");
    f.pump();
    assert!(f.h.comp.get_dialog_open());
    gone(&f, &slot, &id, flare_web::PAGE_ENDED);
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_dialog_open());
    assert_eq!(answers(&slot), vec![(131, false, String::new())]);
    assert_eq!(native(&slot).last(), Some(&false));
    // The agent is told about the page, not about a dialog that is gone.
    let e = press(&f, &id, "Enter").try_recv().unwrap().unwrap_err();
    assert!(
        e.message.contains("open_page opens the page again"),
        "{}",
        e.message
    );
}

/// The agent was using the page when its browser died: a dialog the reopened page raises as it loads is the agent's,
/// never put in front of the person.
#[test]
fn a_page_the_agent_used_is_still_the_agents_after_its_browser_died() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    dialog(&slot, &id, 141, DialogKind::Alert, "Saved");
    f.pump();
    assert!(wait.try_recv().unwrap().is_err(), "told of the dialog");
    gone(&f, &slot, &id, flare_web::BROWSER_ENDED);
    assert_eq!(answers(&slot), vec![(141, false, String::new())]);
    f.h.advance(0);
    f.pump();
    finish(&fake(&slot), &id, PAGE, 3);
    f.pump();
    f.ctl.borrow_mut().refresh();
    assert_ne!(
        native(&slot).last(),
        Some(&true),
        "the browser's own file picker stays kept from the agent's reopened page"
    );
    dialog(&slot, &id, 142, DialogKind::Alert, "Welcome back");
    f.pump();
    assert!(!f.h.comp.get_dialog_open(), "not the person's");
    let v = press(&f, &id, "Enter").try_recv().unwrap().unwrap();
    assert_eq!(v["dialog"], "alert");
    assert_eq!(answers(&slot).last(), Some(&(142, true, String::new())));
}

/// What the page that is opened again raises as it loads, after its browser died with no dialog before it.
fn welcome_after_the_crash(f: &Fx, slot: &Slot, tab: &str, id: u64) {
    gone(f, slot, tab, flare_web::BROWSER_ENDED);
    assert!(answers(slot).is_empty(), "no dialog was up");
    f.h.advance(0);
    f.pump();
    finish(&fake(slot), tab, PAGE, 3);
    f.pump();
    dialog(slot, tab, id, DialogKind::Alert, "Welcome back");
    f.pump();
}

fn the_dialog_is_the_agents(f: &Fx, slot: &Slot, tab: &str, id: u64) {
    assert!(!f.h.comp.get_dialog_open(), "not the person's");
    let v = press(f, tab, "Enter").try_recv().unwrap().unwrap();
    assert_eq!(v["dialog"], "alert");
    assert_eq!(answers(slot).last(), Some(&(id, true, String::new())));
}

/// Rule 1797: the browser died under a call of the agent's, with no dialog before: the page opened again is the agent's.
#[test]
fn a_browser_that_died_during_an_agent_call_leaves_the_reopened_page_the_agents() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    let wait = running_wait(&f, &id);
    welcome_after_the_crash(&f, &slot, &id, 151);
    assert!(wait.try_recv().unwrap().is_err(), "told of the crash");
    the_dialog_is_the_agents(&f, &slot, &id, 151);
}

/// Rule 1797: the same for the agent's own open and its navigate, which wait for a load and are no agent call.
#[test]
fn a_browser_that_died_during_the_agents_open_or_navigate_leaves_the_reopened_page_the_agents() {
    for navigate in [false, true] {
        let (f, _h, _) = live(Opts::default());
        let slot = with_fake(&f);
        let (id, rx) = waiting_on_a_load(&f, &slot, navigate, true);
        welcome_after_the_crash(&f, &slot, &id, 161);
        assert!(rx.try_recv().unwrap().is_err(), "told of the crash");
        the_dialog_is_the_agents(&f, &slot, &id, 161);
    }
}

/// Rule 1797: a mod's or a plugin's open or navigate is not the agent's: the reopened page asks the person.
#[test]
fn a_browser_that_died_during_a_mods_open_or_navigate_leaves_the_page_the_persons() {
    for navigate in [false, true] {
        let (f, _h, _) = live(Opts::default());
        let slot = with_fake(&f);
        let (id, rx) = waiting_on_a_load(&f, &slot, navigate, false);
        welcome_after_the_crash(&f, &slot, &id, 171);
        assert!(rx.try_recv().unwrap().is_err(), "told of the crash");
        assert!(f.h.comp.get_dialog_open(), "the person's, not the agent's");
        f.h.comp.invoke_dialog_confirm();
        assert_eq!(answers(&slot).last(), Some(&(171, true, String::new())));
    }
}

/// An open (or, on a page that is up, a navigate) that waits for its load, by the agent or by a mod.
fn waiting_on_a_load(f: &Fx, slot: &Slot, navigate: bool, agent: bool) -> (String, Answer) {
    let (id, op) = if navigate {
        let id = up(f, slot);
        let op = CtlOp::BrowserNavigate {
            tab: id.clone(),
            to: NavTo::Url(TWO.into()),
            agent,
        };
        (id, op)
    } else {
        let id = f.ctl.borrow().front_id().unwrap();
        let op = CtlOp::BrowserOpen {
            tab: id.clone(),
            url: PAGE.into(),
            agent,
        };
        (id, op)
    };
    let rx = ask(f, op);
    f.pump();
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    (id, rx)
}
