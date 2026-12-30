//! A web page at a size and with colours of its own (`flare_surfaces::page_look`) inside the window controller, with a
//! stand-in browser: where the page's rectangle goes in the panel's box, what the browser is told and when, and that
//! what is placed over the page (its still, its picture and the pointer there, the glow, the agent's pointer) follows
//! the rectangle and not the box.

use std::sync::mpsc::Receiver;

use flare_surfaces::agent_job::{Op as AgentOp, Target};
use flare_surfaces::agent_web::Button;
use flare_surfaces::app;
use flare_surfaces::page_look::{self, PageAsk, PageLook, PageSize, Scheme};
use flare_surfaces::web::{PhysRect, phys_rect};
use flare_web::fake::{Call, FakeWeb};
use flare_web::{DialogKind, WebEvent};
use serde_json::{Value, json};

use super::launcher_tests::{open_more, pick_more, pick_more_under};
use super::*;
use crate::ctl_app::{CtlOp, CtlRequest, CtlRequestBox, NavTo};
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
        .on_msg(UiMsg::Ctl(CtlRequestBox(CtlRequest {
            op,
            deadline: Instant::now() + Duration::from_secs(5),
            reply: tx,
        })));
    rx
}

fn open(f: &Fx, tab: &str, url: &str) -> Answer {
    ask(
        f,
        CtlOp::BrowserOpen {
            agent: true,
            tab: tab.into(),
            url: url.into(),
        },
    )
}

/// The browser starts a navigation and finishes it.
fn finish(fake: &FakeWeb, tab: &str, url: &str) {
    thread_local! {
        static NAV: Cell<u64> = const { Cell::new(500) };
    }
    let nav = NAV.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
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

fn settle(f: &Fx) {
    f.pump();
    f.h.advance(0);
    f.pump();
}

/// The front tab with its page up and loaded.
fn up(f: &Fx, slot: &Slot) -> String {
    let id = f.ctl.borrow().front_id().unwrap();
    let rx = open(f, &id, PAGE);
    finish(&fake(slot), &id, PAGE);
    f.pump();
    assert!(rx.try_recv().unwrap().is_ok());
    settle(f);
    id
}

fn at_scale(scale: f32) -> (Fx, Slot, String) {
    let (f, _h, _) = live(Opts {
        scale,
        ..Opts::default()
    });
    let slot = with_fake(&f);
    let id = up(&f, &slot);
    (f, slot, id)
}

fn look(size: PageSize) -> PageLook {
    PageLook {
        size,
        ..PageLook::default()
    }
}

/// The tab's page gets this size and these colours.
fn choose(f: &Fx, tab: &str, look: PageLook) {
    assert!(f.ctl.borrow_mut().panels.set_page_look(tab, look));
    f.ctl.borrow_mut().refresh();
    settle(f);
}

/// The panel's box as Slint lays it out, in device pixels.
fn drawn(f: &Fx) -> PhysRect {
    let a = &f.h.comp;
    phys_rect(
        a.get_panel_web_x(),
        a.get_panel_web_y(),
        a.get_panel_web_w(),
        a.get_panel_web_h(),
        a.get_scale(),
    )
}

/// The part of the box the window draws the page in, in device pixels.
fn page_box(f: &Fx) -> PhysRect {
    let a = &f.h.comp;
    assert!(a.get_panel_web_sized());
    phys_rect(
        a.get_panel_web_x() + a.get_panel_web_page_x(),
        a.get_panel_web_y() + a.get_panel_web_page_y(),
        a.get_panel_web_page_w(),
        a.get_panel_web_page_h(),
        a.get_scale(),
    )
}

/// Where the page goes in `slot` and what the browser is told then.
fn fitted(look: PageLook, slot: PhysRect, scale: f32) -> (PhysRect, PageAsk) {
    let (rect, laid) = page_look::place(look, slot, scale);
    (rect, page_look::ask(look, laid))
}

fn last_bounds(slot: &Slot, tab: &str) -> Option<PhysRect> {
    fake(slot).calls().into_iter().rev().find_map(|c| match c {
        Call::Bounds(t, r) if t == tab => Some(r),
        _ => None,
    })
}

fn bounds_sent(slot: &Slot) -> usize {
    fake(slot)
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Bounds(..)))
        .count()
}

/// Everything the browser was told of the page's size and colours, oldest first.
fn asks(slot: &Slot) -> Vec<PageAsk> {
    fake(slot)
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Page(_, a) => Some(a),
            _ => None,
        })
        .collect()
}

/// The last view made for a page: its rectangle, and what was told of its size after it.
fn last_open(slot: &Slot) -> (PhysRect, Vec<PageAsk>) {
    let calls = fake(slot).calls();
    let (i, at) = calls
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, c)| match c {
            Call::Open { bounds, .. } => Some((i, *bounds)),
            _ => None,
        })
        .expect("a page was opened");
    let after = calls[i..]
        .iter()
        .filter_map(|c| match c {
            Call::Page(_, a) => Some(*a),
            _ => None,
        })
        .collect();
    (at, after)
}

#[test]
fn a_page_with_no_size_of_its_own_fills_the_panel_and_the_browser_is_told_nothing() {
    let (f, slot, id) = at_scale(1.5);
    f.ctl.borrow_mut().panel_splitter_released(0.55);
    settle(&f);
    assert_eq!(last_bounds(&slot, &id), Some(drawn(&f)));
    assert!(!f.h.comp.get_panel_web_sized());
    assert!(asks(&slot).is_empty());
    assert_eq!(f.ctl.borrow().web_probe()["page"]["size"], "fit");
}

#[test]
fn a_page_at_a_size_of_its_own_is_centred_whole_in_the_panel() {
    for scale in [1.0f32, 2.25] {
        for (size, rotated) in [
            (PageSize::Phone, false),
            (PageSize::Desktop, false),
            (PageSize::TabletLarge, true),
        ] {
            let (f, slot, id) = at_scale(scale);
            let look = PageLook {
                rotated,
                ..look(size)
            };
            choose(&f, &id, look);
            let (d, b) = (drawn(&f), last_bounds(&slot, &id).unwrap());
            let why = format!("{size:?} at {scale}: {b:?} in {d:?}");
            // Whole, in the box, in the middle and with the page's own shape.
            assert!(b.x >= d.x && b.right() <= d.right(), "{why}");
            assert!(b.y >= d.y && b.bottom() <= d.bottom(), "{why}");
            assert!(b.w < d.w || b.h < d.h, "{why}");
            assert!(((b.x - d.x) - (d.right() - b.right())).abs() <= 1, "{why}");
            assert!(
                ((b.y - d.y) - (d.bottom() - b.bottom())).abs() <= 1,
                "{why}"
            );
            let (w, h) = size.css(rotated).unwrap();
            let k = f64::from(b.w) / (f64::from(w) * f64::from(scale));
            assert!(
                (f64::from(b.h) - f64::from(h) * f64::from(scale) * k).abs() <= 3.0,
                "{why}"
            );
            // The browser is told that layout, before the rectangle that goes with it.
            assert_eq!((b, *asks(&slot).last().unwrap()), fitted(look, d, scale));
            assert!((asks(&slot)[0].size.unwrap().k - k).abs() < 0.01, "{why}");
            let calls = fake(&slot).calls();
            let page = calls
                .iter()
                .rposition(|c| matches!(c, Call::Page(..)))
                .unwrap();
            let moved = calls
                .iter()
                .rposition(|c| matches!(c, Call::Bounds(..)))
                .unwrap();
            assert!(page < moved, "{why}");
            assert_eq!(page_box(&f), b, "drawn where it is: {why}");
            // Back to the panel's own size.
            choose(&f, &id, PageLook::default());
            assert_eq!(asks(&slot).last(), Some(&PageAsk::default()));
            assert_eq!(last_bounds(&slot, &id), Some(drawn(&f)));
            assert!(!f.h.comp.get_panel_web_sized());
        }
    }
}

#[test]
fn new_colours_alone_are_told_once_and_move_nothing() {
    let (f, slot, id) = at_scale(1.0);
    let sent = bounds_sent(&slot);
    let dark = PageLook {
        scheme: Scheme::Dark,
        ..PageLook::default()
    };
    choose(&f, &id, dark);
    settle(&f);
    let want = PageAsk {
        size: None,
        scheme: Scheme::Dark,
    };
    assert_eq!(asks(&slot), [want]);
    assert_eq!(bounds_sent(&slot), sent);
    assert!(!f.h.comp.get_panel_web_sized());
    assert!(
        !f.ctl.borrow_mut().panels.set_page_look(&id, dark),
        "the same choice again changes nothing"
    );
}

const BLUE: [u8; 4] = [0x33, 0x66, 0xcc, 0xff];

/// The part of the panel's box that is drawn in the page's blue, in device pixels.
fn blue_drawn(f: &Fx) -> Option<PhysRect> {
    let d = drawn(f);
    let frame = f.h.render();
    frame
        .bbox_where(
            d.x as u32,
            d.y as u32,
            d.right() as u32,
            d.bottom() as u32,
            |p| Frame::near(p, BLUE, 2),
        )
        .map(|(x0, y0, x1, y1)| PhysRect {
            x: x0 as i32,
            y: y0 as i32,
            w: (x1 - x0) as i32 + 1,
            h: (y1 - y0) as i32 + 1,
        })
}

/// The browser draws the page off screen (macOS): a blue picture of the page's own size.
fn paint(slot: &Slot, w: u32, h: u32, serial: u64) {
    fake(slot).state.borrow_mut().frame = Some(flare_web::ViewFrame {
        width: w,
        height: h,
        bgra: Arc::new([0xcc, 0x66, 0x33, 0xff].repeat((w * h) as usize)),
        serial,
    });
    fake(slot).say(WebEvent::Pump);
}

/// The picture is the page's own size (a phone's is 1170 wide), not its rectangle's: it is drawn to fill the rectangle,
/// with the panel's ground around it, and a press lands where it is drawn.
#[test]
fn the_live_picture_and_the_pointer_are_on_the_pages_rectangle() {
    let (f, slot, id) = at_scale(1.0);
    choose(&f, &id, look(PageSize::Phone));
    let (d, b) = (drawn(&f), last_bounds(&slot, &id).unwrap());
    assert!(b.x > d.x + 20 && b.right() < d.right() - 20, "{b:?} {d:?}");
    paint(&slot, 1170, 2532, 1);
    settle(&f);
    assert!(f.h.comp.get_panel_web_live());
    assert_eq!(blue_drawn(&f), Some(b));
    let downs = || -> Vec<(f32, f32)> {
        fake(&slot)
            .calls()
            .iter()
            .filter_map(|c| match c {
                Call::Pointer(s, p)
                    if *s == flare_web::Slot::panel(&id)
                        && matches!(p.act, flare_web::PointerAct::Down(..)) =>
                {
                    Some((p.x, p.y))
                }
                _ => None,
            })
            .collect()
    };
    // The middle of what is drawn is the middle of the rectangle.
    f.h.click(b.x as f32 + b.w as f32 / 2.0, b.y as f32 + b.h as f32 / 2.0);
    let got = downs();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        (got[0].0 - b.w as f32 / 2.0).abs() < 1.0 && (got[0].1 - b.h as f32 / 2.0).abs() < 1.0,
        "{got:?} in {b:?}"
    );
    // The ground beside the page is not the page.
    f.h.click(b.right() as f32 + 10.0, b.y as f32 + 40.0);
    assert_eq!(downs().len(), 1);
}

#[test]
fn the_still_under_a_menu_is_drawn_on_the_pages_rectangle() {
    let (f, slot, id) = at_scale(1.0);
    choose(&f, &id, look(PageSize::Phone));
    let b = last_bounds(&slot, &id).unwrap();
    let mut bytes = Vec::new();
    {
        let mut e = png::Encoder::new(&mut bytes, 4, 3);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&BLUE.repeat(12)).unwrap();
    }
    fake(&slot).state.borrow_mut().still = Some(bytes);
    f.h.comp.set_menu_open(true);
    f.h.advance(0);
    f.pump_until("the still", |f| f.h.comp.get_panel_web_has_still());
    assert_eq!(blue_drawn(&f), Some(b));
}

/// An agent may change the size while a Flare menu or dialog is over the page: the picture of the old layout would be
/// stretched into the new rectangle.
#[test]
fn a_new_size_under_an_open_overlay_drops_the_picture_of_the_old_one() {
    for in_flight in [false, true] {
        let (f, slot, id) = at_scale(1.0);
        choose(&f, &id, look(PageSize::Phone));
        let mut bytes = Vec::new();
        {
            let mut e = png::Encoder::new(&mut bytes, 4, 3);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&BLUE.repeat(12)).unwrap();
        }
        {
            let web = fake(&slot);
            let mut s = web.state.borrow_mut();
            s.still = Some(bytes.clone());
            s.still_silent = in_flight;
        }
        let phase = || f.ctl.borrow().web.phase_name();
        f.h.comp.set_dialog_open(true);
        settle(&f);
        if in_flight {
            assert_eq!(phase(), "capturing");
        } else {
            f.pump_until("the still", |f| f.h.comp.get_panel_web_has_still());
        }
        let token = fake(&slot)
            .calls()
            .into_iter()
            .rev()
            .find_map(|c| match c {
                Call::Capture(_, t) => Some(t),
                _ => None,
            })
            .expect("a still was asked for");
        let visible = || {
            fake(&slot).calls().into_iter().rev().find_map(|c| match c {
                Call::Visible(t, on) if t == id => Some(on),
                _ => None,
            })
        };
        let desktop = look(PageSize::Desktop);
        choose(&f, &id, desktop);
        assert!(!f.h.comp.get_panel_web_has_still(), "{in_flight}");
        assert_eq!(phase(), "still", "the overlay is still open");
        assert_eq!(visible(), Some(false));
        assert_eq!(page_box(&f), fitted(desktop, drawn(&f), 1.0).0);
        // The old capture's answer and its decoded picture come too late.
        fake(&slot).say(WebEvent::Still {
            tab: id.clone(),
            token,
            png: Some(bytes),
        });
        settle(&f);
        f.ctl
            .borrow_mut()
            .on_msg(UiMsg::Web(WebMsgBox(WebMsg::Decoded {
                tab: id.clone(),
                token,
                image: Some(slint::SharedPixelBuffer::new(4, 3)),
            })));
        settle(&f);
        assert!(!f.h.comp.get_panel_web_has_still(), "{in_flight}");
        // The overlay closes: the page is live at its new size.
        f.h.comp.set_dialog_open(false);
        settle(&f);
        assert_eq!(phase(), "live");
        assert_eq!(visible(), Some(true));
    }
}

/// A page with one button in a 600 x 400 viewport.
fn shop(method: &str, _params: &str) -> Result<String, String> {
    match method {
        "Page.getLayoutMetrics" => Ok(json!({"cssVisualViewport": {"pageX": 0, "pageY": 0, "clientWidth": 600, "clientHeight": 400}}).to_string()),
        "Accessibility.getFullAXTree" => Ok(json!({"nodes": [
            {"nodeId": "1", "role": {"value": "RootWebArea"}, "childIds": ["2"], "backendDOMNodeId": 1},
            {"nodeId": "2", "role": {"value": "button"}, "name": {"value": "Buy"}, "backendDOMNodeId": 11}
        ]}).to_string()),
        "Page.captureScreenshot" => Ok(json!({"data": "iVBORw0KGgoAAAANSUhEUgAAAyAAAAH0CAYAAADL1t+KAAAAAXNSR0IArs4c6QAAAA"}).to_string()),
        "DOM.getContentQuads" => Ok(json!({"quads": [[100, 100, 180, 100, 180, 120, 100, 120]]}).to_string()),
        _ => Ok("{}".into()),
    }
}

fn agent(f: &Fx, tab: &str, op: AgentOp) -> Answer {
    let rx = ask(
        f,
        CtlOp::BrowserAgent {
            tab: tab.into(),
            op,
            cancel: flare_ctl::CancelFlag::default(),
        },
    );
    f.pump();
    rx
}

fn click_buy(f: &Fx, tab: &str) -> Answer {
    agent(
        f,
        tab,
        AgentOp::Click {
            target: Target::Ref("e1".into()),
            button: Button::Left,
            double: false,
        },
    )
}

#[test]
fn the_glow_and_the_agents_pointer_are_on_the_pages_rectangle() {
    let (f, slot, id) = at_scale(1.0);
    f.ctl.borrow_mut().web.set_motion(Rc::new(|| true));
    fake(&slot).state.borrow_mut().cdp = Some(Box::new(shop));
    choose(&f, &id, look(PageSize::Phone));
    let b = last_bounds(&slot, &id).unwrap();
    let looked = agent(&f, &id, AgentOp::Look { picture: true });
    assert!(looked.try_recv().unwrap().is_ok());
    // The page got a new size, and the glow waits until that size settles before it is drawn there.
    f.ctl.borrow_mut().web.skip_clock(300);
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Web(WebMsgBox(WebMsg::AgentTick)));
    f.pump();
    // The pointer sets off at once: with the clock standing it is still where it came in.
    f.ctl.borrow_mut().web.hold_clock();
    let _click = click_buy(&f, &id);
    let p = f.ctl.borrow().web.cursor_probe();
    assert_eq!(p["border"]["client"], json!([b.x, b.y, b.w, b.h]));
    // The pointer comes in from the page's right edge, half way down.
    let edge = (599.0 * f64::from(b.w) / 600.0).round() as i32;
    let half = (200.0 * f64::from(b.h) / 400.0).round() as i32;
    assert_eq!(p["client"], json!([b.x + edge, b.y + half]));
}

#[test]
fn a_held_splitter_holds_the_boxs_width_and_the_page_settles_when_it_is_let_go() {
    let (f, slot, id) = at_scale(1.0);
    // A wide page: the width of the box decides its fit.
    let look = look(PageSize::DesktopLarge);
    choose(&f, &id, look);
    let c = &f.h.comp;
    let (w0, held) = (c.get_panel_slot_w(), drawn(&f).w);
    c.set_panel_drag_w(w0);
    c.set_panel_splitting(true);
    settle(&f);
    let told = asks(&slot).len();
    for css in [60.0f32, 90.0, -40.0] {
        c.set_panel_drag_w(w0 + css);
        settle(&f);
        let d = drawn(&f);
        assert_ne!(d.w, held, "the box moved");
        let want = fitted(look, PhysRect { w: held, ..d }, 1.0).0;
        assert_eq!(last_bounds(&slot, &id), Some(want), "{css}");
    }
    assert_eq!(asks(&slot).len(), told, "no new layout while it is held");
    c.invoke_end_splitter();
    settle(&f);
    let (rect, ask) = fitted(look, drawn(&f), 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
    assert_eq!(asks(&slot).last(), Some(&ask));
    // A phone is narrower than its box: the hold is still the box's, so the page is not squeezed or moved off.
    let phone = PageLook {
        size: PageSize::Phone,
        ..PageLook::default()
    };
    choose(&f, &id, phone);
    let (w0, held) = (c.get_panel_slot_w(), drawn(&f).w);
    assert!(last_bounds(&slot, &id).unwrap().w < held);
    c.set_panel_drag_w(w0);
    c.set_panel_splitting(true);
    settle(&f);
    c.set_panel_drag_w(w0 + 50.0);
    settle(&f);
    let d = drawn(&f);
    assert_eq!(
        last_bounds(&slot, &id),
        Some(fitted(phone, PhysRect { w: held, ..d }, 1.0).0)
    );
    c.invoke_end_splitter();
    settle(&f);
    assert_eq!(
        last_bounds(&slot, &id),
        Some(fitted(phone, drawn(&f), 1.0).0)
    );
}

#[test]
fn a_popup_takes_the_whole_box_and_the_page_behind_it_is_left_as_it_is() {
    let (f, slot, id) = at_scale(1.0);
    choose(&f, &id, look(PageSize::Phone));
    let page = last_bounds(&slot, &id).unwrap();
    let told = asks(&slot);
    fake(&slot).open_popup(&id, "bank.example");
    settle(&f);
    assert_eq!(last_bounds(&slot, &id), Some(drawn(&f)));
    assert!(!f.h.comp.get_panel_web_sized());
    assert_eq!(asks(&slot), told);
    f.h.comp.invoke_panel_web_popup_close();
    settle(&f);
    assert_eq!(last_bounds(&slot, &id), Some(page));
    assert!(f.h.comp.get_panel_web_sized());
    assert_eq!(asks(&slot), told);
}

#[test]
fn full_screen_takes_the_size_off_and_gives_it_back() {
    let (f, slot, id) = at_scale(1.0);
    let look = PageLook {
        scheme: Scheme::Dark,
        ..look(PageSize::Phone)
    };
    choose(&f, &id, look);
    let page = last_bounds(&slot, &id).unwrap();
    let told = *asks(&slot).last().unwrap();
    let full = |on: bool| {
        fake(&slot).say(WebEvent::FullScreen {
            tab: id.clone(),
            on,
        });
        settle(&f);
    };
    full(true);
    let size = slint::ComponentHandle::window(&f.h.comp).size();
    assert_eq!(
        last_bounds(&slot, &id),
        Some(PhysRect {
            x: 0,
            y: 0,
            w: size.width as i32,
            h: size.height as i32,
        })
    );
    let whole = PageAsk {
        size: None,
        scheme: Scheme::Dark,
    };
    assert_eq!(asks(&slot).last(), Some(&whole));
    full(false);
    assert_eq!(last_bounds(&slot, &id), Some(page));
    assert_eq!(asks(&slot).last(), Some(&told));
}

#[test]
fn a_page_that_leaves_full_screen_behind_another_tab_has_its_size_back() {
    use crate::web_ctl::PARK_AT;
    for parked in [false, true] {
        let (f, slot, id) = at_scale(1.0);
        fake(&slot).state.borrow_mut().cdp = Some(Box::new(shop));
        let phone = look(PageSize::Phone);
        choose(&f, &id, phone);
        let full = |on: bool| {
            fake(&slot).say(WebEvent::FullScreen {
                tab: id.clone(),
                on,
            });
            settle(&f);
        };
        full(true);
        assert_eq!(asks(&slot).last(), Some(&PageAsk::default()));
        // Another tab with a page of its own (the panel's box is on screen again).
        f.ctl.borrow_mut().open_folder("C:\\b");
        f.ctl.borrow_mut().refresh();
        settle(&f);
        assert_ne!(up(&f, &slot), id);
        if parked {
            let looked = agent(&f, &id, AgentOp::Look { picture: false });
            assert!(looked.try_recv().unwrap().is_ok());
            assert_eq!(last_bounds(&slot, &id).unwrap().x, PARK_AT);
        }
        assert_eq!(asks(&slot).last(), Some(&PageAsk::default()));
        full(false);
        let (rect, ask) = fitted(phone, drawn(&f), 1.0);
        let want = if parked {
            PhysRect {
                x: PARK_AT,
                y: PARK_AT,
                ..rect
            }
        } else {
            rect
        };
        assert_eq!(asks(&slot).last(), Some(&ask), "{parked}");
        assert_eq!(last_bounds(&slot, &id), Some(want), "{parked}");
        // Once: nothing is sent again at the next sync.
        let (told, sent) = (asks(&slot).len(), bounds_sent(&slot));
        f.ctl.borrow_mut().refresh();
        settle(&f);
        assert_eq!((asks(&slot).len(), bounds_sent(&slot)), (told, sent));
    }
}

#[test]
fn a_page_behind_is_laid_out_by_its_own_size_at_rest_and_while_the_agent_uses_it() {
    use crate::web_ctl::PARK_AT;
    let (f, slot, id) = at_scale(1.0);
    fake(&slot).state.borrow_mut().cdp = Some(Box::new(shop));
    let d = drawn(&f);
    f.ctl.borrow_mut().open_folder("C:\\b");
    f.ctl.borrow_mut().refresh();
    settle(&f);
    // Chosen while its tab is behind: it is laid out anew where it is.
    let phone = look(PageSize::Phone);
    choose(&f, &id, phone);
    let (rect, ask) = fitted(phone, d, 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
    assert_eq!(asks(&slot), [ask]);
    // Off the window for the agent, at that size.
    let parked = |r: PhysRect| PhysRect {
        x: PARK_AT,
        y: PARK_AT,
        ..r
    };
    let looked = agent(&f, &id, AgentOp::Look { picture: false });
    assert!(looked.try_recv().unwrap().is_ok());
    assert_eq!(last_bounds(&slot, &id), Some(parked(rect)));
    // And a change while it is there stays there.
    let desktop = look(PageSize::Desktop);
    choose(&f, &id, desktop);
    let (rect, ask) = fitted(desktop, d, 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(parked(rect)));
    assert_eq!(asks(&slot).last(), Some(&ask));
    // In front again it is in its panel.
    f.key(KeyEvent::new("1", "Digit1").ctrl());
    settle(&f);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
}

#[test]
fn a_page_opened_again_after_its_browser_died_has_its_size_from_the_start() {
    let (f, slot, id) = at_scale(1.0);
    let phone = look(PageSize::Phone);
    choose(&f, &id, phone);
    fake(&slot).say(WebEvent::Gone {
        tab: id.clone(),
        why: flare_web::BROWSER_ENDED.into(),
    });
    settle(&f);
    let (rect, ask) = fitted(phone, drawn(&f), 1.0);
    assert_eq!(last_open(&slot), (rect, vec![ask]));
}

/// The tab shows a mini-app, loaded.
fn show_app(f: &Fx, slot: &Slot, tab: &str) {
    let root = f.dir.path().join("apps");
    f.ctl.borrow_mut().set_apps_root(root.clone());
    let page = app::wrap_html("<p>hello</p>", false);
    let spec = app::write_app(&root, 1, &[(app::PAGE, page.as_bytes())], false).unwrap();
    let rx = ask(
        f,
        CtlOp::ShowApp {
            tab: tab.into(),
            spec: spec.clone(),
            title: "Chart".into(),
            diagram: false,
        },
    );
    finish(&fake(slot), tab, &spec.url);
    settle(f);
    assert!(rx.try_recv().unwrap().is_ok());
}

#[test]
fn a_mini_app_is_never_sized_and_the_page_after_it_has_its_size_back() {
    let (f, slot, id) = at_scale(1.0);
    let phone = look(PageSize::Phone);
    choose(&f, &id, phone);
    let told = asks(&slot).len();
    show_app(&f, &slot, &id);
    assert_eq!(asks(&slot).len(), told, "the app is told nothing");
    assert_eq!(last_bounds(&slot, &id), Some(drawn(&f)));
    assert!(!f.h.comp.get_panel_web_sized());
    assert!(
        !f.ctl
            .borrow_mut()
            .panels
            .set_page_look(&id, look(PageSize::Tablet)),
        "an app takes no size"
    );
    let _rx = open(&f, &id, TWO);
    settle(&f);
    let (rect, ask) = fitted(phone, drawn(&f), 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
    assert_eq!(last_open(&slot).1, [ask]);
}

#[test]
fn a_restart_brings_the_size_and_the_colours_back() {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        ..Opts::default()
    });
    let file = f.dir.path().join("panels.json");
    let raw = r#"{"version":1,"tabs":[{"cwd":"C:\\a","panel":{"kind":"web",
        "target":"https://flare-test.local/two.html",
        "page":{"size":"phone","rotated":true,"scheme":"dark"}}}]}"#;
    std::fs::write(&file, raw).unwrap(); // sync-ok: test code only
    f.ctl
        .borrow_mut()
        .set_panel_store(Arc::new(flare_surfaces::store::PanelStore::new(
            &file,
            Duration::from_millis(30),
        )));
    let slot = with_fake(&f);
    f.start_restore_and_wait();
    settle(&f);
    let look = PageLook {
        size: PageSize::Phone,
        rotated: true,
        scheme: Scheme::Dark,
        person: false,
    };
    let id = f.ctl.borrow().front_id().unwrap();
    let view = fake(&slot).view(&flare_web::Slot::panel(&id)).unwrap();
    assert_eq!((view.bounds, view.page), fitted(look, drawn(&f), 1.0));
    assert!(
        last_open(&slot).1[0].size.is_some(),
        "before its first load"
    );
    // A new choice is written.
    choose(
        &f,
        &id,
        PageLook {
            size: PageSize::DesktopLarge,
            ..PageLook::default()
        },
    );
    f.pump_until("the choice on disk", |_| {
        std::fs::read_to_string(&file) // sync-ok: test code only
            .is_ok_and(|s| s.contains("desktop-large"))
    });
}

// ---- the choice in the web bar's More menu ----

/// The ticked row under `head` in the open menu.
fn ticked(f: &Fx, head: &str) -> String {
    let rows = f.h.comp.get_menu_rows();
    let rows: Vec<_> = (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .collect();
    let at = rows.iter().position(|r| r.label.as_str() == head).unwrap() as i32;
    let on: Vec<_> = rows
        .iter()
        .filter(|r| r.parent == at && r.check == 2)
        .map(|r| r.label.to_string())
        .collect();
    assert_eq!(on.len(), 1, "{head}: {on:?}");
    on[0].clone()
}

fn chosen(f: &Fx, tab: &str) -> PageLook {
    f.ctl.borrow().panels.page_look(tab)
}

fn key(f: &Fx, k: slint::platform::Key) {
    f.h.key_text(slint::SharedString::from(k).as_str());
    f.h.advance(0);
    f.pump();
}

#[test]
fn a_pick_in_the_more_menu_lays_the_page_out_and_the_page_is_live_again() {
    let (f, slot, id) = at_scale(1.0);
    assert_eq!(open_more(&f), ["Open in browser", "Page size", "Colours"]);
    assert_eq!(ticked(&f, "Page size"), "Fits the panel");
    assert_eq!(ticked(&f, "Colours"), "As the app");
    let laid_out = |want: PageLook| {
        settle(&f);
        assert!(!f.h.comp.get_menu_open(), "a pick closes the menu");
        assert_eq!(f.ctl.borrow().web.phase_name(), "live");
        assert_eq!(chosen(&f, &id), want);
        let (rect, ask) = fitted(want, drawn(&f), 1.0);
        assert_eq!(last_bounds(&slot, &id), Some(rect));
        assert_eq!(asks(&slot).last(), Some(&ask));
    };
    pick_more_under(&f, "Page size", PageSize::Phone.label());
    let mut want = PageLook {
        person: true,
        ..look(PageSize::Phone)
    };
    laid_out(want);
    assert_eq!(
        open_more(&f),
        ["Open in browser", "Page size", "Rotate", "Colours"]
    );
    assert_eq!(ticked(&f, "Page size"), PageSize::Phone.label());
    pick_more(&f, "Rotate");
    want.rotated = true;
    laid_out(want);
    open_more(&f);
    pick_more_under(&f, "Colours", "Dark");
    want.scheme = Scheme::Dark;
    laid_out(want);
    // What the page has already is no change.
    let told = asks(&slot).len();
    open_more(&f);
    assert_eq!(ticked(&f, "Colours"), "Dark");
    pick_more_under(&f, "Colours", "Dark");
    laid_out(want);
    assert_eq!(asks(&slot).len(), told);
    // The panel's own size again: it fills the box, and Rotate is gone.
    open_more(&f);
    pick_more_under(&f, "Page size", "Fits the panel");
    want.size = PageSize::Fit;
    want.rotated = false;
    laid_out(want);
    assert_eq!(last_bounds(&slot, &id), Some(drawn(&f)));
    assert_eq!(open_more(&f), ["Open in browser", "Page size", "Colours"]);
}

/// Rule 1724: the keys go into both flyouts and pick there.
#[test]
fn the_keys_pick_a_size_and_colours_in_the_more_menu() {
    use slint::platform::Key;
    let (f, _slot, id) = at_scale(1.0);
    open_more(&f);
    // "Open in browser", then "Page size"; in its flyout the first size, then the phone.
    for k in [Key::DownArrow, Key::DownArrow, Key::RightArrow] {
        key(&f, k);
    }
    assert!(f.h.comp.get_menu_open_sub() >= 0, "the sizes are up");
    key(&f, Key::DownArrow);
    key(&f, Key::Return);
    settle(&f);
    assert!(!f.h.comp.get_menu_open());
    assert_eq!(chosen(&f, &id).size, PageSize::Phone);
    open_more(&f);
    // Up first lands on the last row, "Colours".
    for k in [Key::UpArrow, Key::RightArrow, Key::DownArrow, Key::Return] {
        key(&f, k);
    }
    settle(&f);
    assert!(!f.h.comp.get_menu_open());
    assert_eq!(chosen(&f, &id).scheme, Scheme::Light);
    assert_eq!(chosen(&f, &id).size, PageSize::Phone, "the size stays");
}

#[test]
fn a_new_tabs_page_starts_with_nothing_chosen() {
    let (f, slot, id) = at_scale(1.0);
    open_more(&f);
    pick_more_under(&f, "Page size", PageSize::Tablet.label());
    settle(&f);
    f.ctl.borrow_mut().open_folder("C:\\b");
    f.ctl.borrow_mut().refresh();
    settle(&f);
    let other = up(&f, &slot);
    assert_ne!(other, id);
    assert_eq!(open_more(&f), ["Open in browser", "Page size", "Colours"]);
    assert_eq!(ticked(&f, "Page size"), "Fits the panel");
    assert_eq!(ticked(&f, "Colours"), "As the app");
    assert!(chosen(&f, &other).is_default());
    assert_eq!(
        chosen(&f, &id).size,
        PageSize::Tablet,
        "the first tab's own"
    );
}

/// Rule 251: the page behind a pop-up does not move.
#[test]
fn a_popup_greys_the_sizes_and_one_that_opens_under_the_menu_stops_the_pick() {
    let (f, slot, id) = at_scale(1.0);
    choose(&f, &id, look(PageSize::Phone));
    let told = asks(&slot);
    fake(&slot).open_popup(&id, "bank.example");
    settle(&f);
    let own = open_more(&f);
    assert_eq!(own, ["Open in browser", "Page size", "Rotate", "Colours"]);
    let rows = f.h.comp.get_menu_rows();
    let greyed: Vec<bool> = (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .map(|r| r.disabled)
        .collect();
    assert_eq!(greyed, [false, true, true, true], "and no flyout rows");
    key(&f, slint::platform::Key::Escape);
    // The menu was up before the pop-up was: its pick comes too late.
    f.ctl.borrow_mut().web_more_picked(&id, "page-size:tablet");
    settle(&f);
    assert_eq!(chosen(&f, &id), look(PageSize::Phone));
    assert_eq!(asks(&slot), told);
    // Nor does a pick for a tab that is not in front any more.
    f.h.comp.invoke_panel_web_popup_close();
    settle(&f);
    f.ctl.borrow_mut().open_folder("C:\\b");
    f.ctl.borrow_mut().refresh();
    settle(&f);
    f.ctl.borrow_mut().web_more_picked(&id, "page-size:tablet");
    assert_eq!(chosen(&f, &id), look(PageSize::Phone));
}

#[test]
fn a_new_size_ends_the_agents_call_and_new_colours_do_not() {
    let (f, slot, id) = at_scale(1.0);
    // The browser never answers, so the call goes on until something ends it.
    let call = agent(&f, &id, AgentOp::Look { picture: false });
    assert!(call.try_recv().is_err());
    open_more(&f);
    pick_more_under(&f, "Colours", "Dark");
    settle(&f);
    assert!(call.try_recv().is_err(), "the call goes on");
    open_more(&f);
    pick_more_under(&f, "Page size", "Fits the panel");
    settle(&f);
    assert!(call.try_recv().is_err(), "nothing changed");
    open_more(&f);
    pick_more_under(&f, "Page size", PageSize::Phone.label());
    settle(&f);
    let ended = call.try_recv().expect("the call ended");
    assert_eq!(ended.unwrap_err().code, "interrupted");
    assert!(asks(&slot).last().unwrap().size.is_some());
}

// ---- the agent's `browser.navigate` with a size ----

/// The answer of the agent's call for a size. No load is played, so one that waited for a load has none.
fn agent_size(
    f: &Fx,
    tab: &str,
    size: PageSize,
    rotated: bool,
) -> Result<Value, flare_ctl::CtlError> {
    let rx = ask(
        f,
        CtlOp::BrowserNavigate {
            agent: true,
            tab: tab.into(),
            to: NavTo::Size { size, rotated },
        },
    );
    let answer = rx.try_recv().expect("answered at once");
    settle(f);
    answer
}

fn refused(answer: Result<Value, flare_ctl::CtlError>) -> String {
    let e = answer.expect_err("refused");
    assert_eq!(e.code, flare_ctl::code::UNAVAILABLE);
    e.message
}

/// `browser_state`'s `page_size`.
fn state_size(f: &Fx, tab: &str) -> Value {
    let rx = ask(
        f,
        CtlOp::PanelState {
            tab: tab.into(),
            cwd: None,
            tool: true,
        },
    );
    rx.try_recv().unwrap().unwrap()["page_size"].clone()
}

#[test]
fn the_agent_sets_the_pages_size_and_reads_it_in_front_and_behind() {
    let (f, slot, id) = at_scale(1.0);
    assert_eq!(
        state_size(&f, &id),
        json!({"name": "fit", "rotated": false, "chosen_by": "default"})
    );
    // The person's colours alone leave the size to the agent, and stay.
    open_more(&f);
    pick_more_under(&f, "Colours", "Dark");
    settle(&f);
    let v = agent_size(&f, &id, PageSize::Phone, true).unwrap();
    let phone = json!({"name": "phone", "width": 844, "height": 390, "rotated": true, "chosen_by": "agent"});
    assert_eq!(v["page_size"], phone);
    assert_eq!(v["url"], PAGE, "the page stays where it is");
    assert_eq!(state_size(&f, &id), phone);
    let want = PageLook {
        size: PageSize::Phone,
        rotated: true,
        scheme: Scheme::Dark,
        person: false,
    };
    assert_eq!(chosen(&f, &id), want);
    let box_ = drawn(&f);
    let (rect, told) = fitted(want, box_, 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
    assert_eq!(asks(&slot).last(), Some(&told));
    assert!(
        !fake(&slot)
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Navigate(..) | Call::Go(..))),
        "nothing is loaded again"
    );
    // Its tab behind another one: the same, and no tab is switched.
    f.ctl.borrow_mut().open_folder("C:\\b");
    f.ctl.borrow_mut().refresh();
    settle(&f);
    let front = f.ctl.borrow().front_id();
    let v = agent_size(&f, &id, PageSize::Desktop, false).unwrap();
    assert_eq!(v["page_size"]["width"], 1280);
    assert_eq!(state_size(&f, &id)["name"], "desktop");
    assert_eq!(f.ctl.borrow().front_id(), front);
    let (rect, told) = fitted(chosen(&f, &id), box_, 1.0);
    assert_eq!(last_bounds(&slot, &id), Some(rect));
    assert_eq!(asks(&slot).last(), Some(&told));
    // The panel's own size again is as it was at first.
    agent_size(&f, &id, PageSize::Fit, false).unwrap();
    assert_eq!(state_size(&f, &id)["chosen_by"], "default");
}

#[test]
fn the_persons_size_wins_over_the_agents() {
    let (f, slot, id) = at_scale(1.0);
    agent_size(&f, &id, PageSize::Phone, false).unwrap();
    // The agent chose first; the person's pick takes its place.
    open_more(&f);
    pick_more_under(&f, "Page size", PageSize::Tablet.label());
    settle(&f);
    let refused_with = |words: &str| {
        let (look, told) = (chosen(&f, &id), asks(&slot).len());
        for size in PageSize::ALL {
            assert_eq!(
                refused(agent_size(&f, &id, size, false)),
                format!("the person chose the page size ({words}); leave it")
            );
        }
        assert_eq!(chosen(&f, &id), look, "nothing changed");
        assert_eq!(asks(&slot).len(), told);
        assert_eq!(state_size(&f, &id)["chosen_by"], "person");
    };
    refused_with("Tablet 820 x 1180");
    open_more(&f);
    pick_more(&f, "Rotate");
    settle(&f);
    refused_with("Tablet 1180 x 820");
    // The panel's own size is a choice too.
    open_more(&f);
    pick_more_under(&f, "Page size", "Fits the panel");
    settle(&f);
    refused_with("Fits the panel");
}

#[test]
fn the_agents_size_is_refused_where_the_page_is_not_its_to_lay_out() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let id = f.ctl.borrow().front_id().unwrap();
    let phone = |f: &Fx| refused(agent_size(f, &id, PageSize::Phone, false));
    // The words flare-mcp knows this case by.
    assert!(phone(&f).starts_with("no web page is open"));
    up(&f, &slot);
    // A pop-up is the person's (rule 250).
    fake(&slot).open_popup(&id, "bank.example");
    settle(&f);
    assert_eq!(phone(&f), crate::web_ctl::POPUP_OPEN);
    f.h.comp.invoke_panel_web_popup_close();
    settle(&f);
    // Another call runs, and goes on.
    let call = agent(&f, &id, AgentOp::Look { picture: false });
    assert_eq!(phone(&f), crate::web_ctl::AGENT_RUNS);
    assert!(call.try_recv().is_err(), "the call goes on");
    // A dialog on the page is told, never answered.
    fake(&slot).say(WebEvent::Dialog {
        tab: id.clone(),
        id: 9,
        kind: DialogKind::Confirm,
        message: "Discard?".into(),
        default: String::new(),
        site: "flare-test.local".into(),
    });
    settle(&f);
    assert!(call.try_recv().unwrap().is_err(), "the dialog ended it");
    assert!(phone(&f).starts_with("the page is showing a confirm dialog"));
    assert_eq!(f.ctl.borrow().web.dialogs_of(&id).len(), 1);
    assert!(
        !fake(&slot)
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Dialog(..)))
    );
    assert!(chosen(&f, &id).is_default());
    assert!(asks(&slot).is_empty());
}

#[test]
fn a_mini_app_has_no_size_for_the_agent() {
    let (f, slot, id) = at_scale(1.0);
    show_app(&f, &slot, &id);
    assert_eq!(state_size(&f, &id), Value::Null);
    assert!(refused(agent_size(&f, &id, PageSize::Phone, false)).contains("mini-app"));
    assert!(asks(&slot).is_empty());
}
