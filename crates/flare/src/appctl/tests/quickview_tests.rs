//! The sidebar quick view in the real window controller (issue #354, rules 1402 to 1417): a status line reading drawn on
//! the card, a passed reset shown as the dash, the switch and the collapsed sidebar hiding it, the popover's choices written to
//! the sections (the last item locked, each section's style), the drag through the real pointer and glue (no flicker,
//! items held in their section, whole sections, a reading mid-drag, the commit of what was shown), the keys, the PC
//! sampler reading only what shows, and the account source and the foot.

use flare_settings::quick_view::{
    PERF, SectionStyle, USAGE, default_sections, quickview_sections, set_quickview_on,
    set_quickview_sections,
};
use slint::Model;
use slint::platform::{Key, PointerEventButton};

use super::*;
use crate::pc_stats::{Caps, PcReading, bit};
use crate::quick_drag::GLIDE_MS;
use crate::usage_feed::{Limit, Report, unix_now};

/// A live tab with the sidebar open (the fixture's is collapsed).
fn live_side() -> Fx {
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\a", None)],
            ..Opts::default()
        },
        |p| set_sidebar_mode_stored(p, SidebarMode::Open),
    );
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    f.ctl.borrow_mut().refresh();
    f
}

/// Every PC item readable, as the probe would say on a PC with an NVIDIA GPU and a battery.
fn all_caps() -> Caps {
    Caps {
        basic: true,
        gpu: true,
        vram: true,
        gpu_temp: true,
        cpu_temp: true,
        disk_io: true,
        net: true,
        battery: true,
    }
}

fn report(f: &Fx, tab: &str, r: Report) {
    ctl_call(
        f,
        crate::ctl_app::CtlOp::UsageReport {
            tab: tab.to_string(),
            report: r,
            context: crate::usage_feed::ContextNews::Keep,
            about: Default::default(),
        },
    )
    .expect("the report is taken");
}

fn card(f: &Fx) -> Vec<(String, String)> {
    let rows = f.h.comp.get_quick_rows();
    (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .map(|r| (r.id.to_string(), r.value.to_string()))
        .collect()
}

fn values(f: &Fx) -> Vec<String> {
    card(f).into_iter().map(|(_, v)| v).collect()
}

fn picks(f: &Fx) -> Vec<crate::QuickPick> {
    let p = f.h.comp.get_quick_picks();
    (0..p.row_count()).filter_map(|i| p.row_data(i)).collect()
}

fn pick(f: &Fx, id: &str) -> crate::QuickPick {
    picks(f).into_iter().find(|p| p.id == id).unwrap()
}

fn items_of(f: &Fx, sec: &str) -> Vec<String> {
    let k = pick(f, sec).sec;
    picks(f)
        .into_iter()
        .filter(|p| p.kind == 1 && p.sec == k)
        .map(|p| p.id.to_string())
        .collect()
}

fn ids_of(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The grip of a popover row in the window.
fn grip(f: &Fx, id: &str) -> (f32, f32) {
    let c = &f.h.comp;
    let p = pick(f, id);
    (
        c.get_quick_pop_x() + 12.0 + 3.0,
        c.get_quick_pop_y() + 12.0 + 24.0 + 8.0 + c.get_quick_accounts_h() + p.y + p.h / 2.0,
    )
}

/// The open popover on a PC that reads everything.
fn open_all(f: &Fx) {
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    f.ctl.borrow_mut().quick_clicked();
    f.h.advance(0);
    assert!(f.h.comp.get_quick_popover_open());
}

fn drag_to(f: &Fx) -> Option<usize> {
    f.ctl.borrow().quick.drag.as_ref().map(|r| r.drag.to)
}

#[test]
fn the_defaults_show_usage_then_performance_and_a_reading_fills_them() {
    let f = live_side();
    assert!(f.h.comp.get_quick_shown(), "on by default");
    // Before the probe: GPU is ticked but not known to be readable, so it is left out.
    assert_eq!(
        card(&f).iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(),
        vec!["ai.weekly", "ai.models", "pc.cpu", "pc.ram"]
    );
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    assert_eq!(
        card(&f).iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(),
        vec!["ai.weekly", "ai.models", "pc.cpu", "pc.ram", "pc.gpu"],
        "the probe found the GPU; CPU temp is readable but not ticked by default (rule 1460)"
    );
    assert_eq!(values(&f)[..1], ["\u{2013}"], "no reading yet");
    let id = f.ctl.borrow().front_id().unwrap();
    let now = unix_now();
    report(
        &f,
        &id,
        Report {
            models: None,
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now + 7800,
            }),
            weekly: Some(Limit {
                used: 84.0,
                resets_at: now + 3 * 86_400,
            }),
        },
    );
    assert_eq!(values(&f)[..1], ["84%"]);
    let rows = f.h.comp.get_quick_rows();
    assert_eq!(rows.row_data(0).unwrap().tone, 1, "84 % is warn");
    assert_eq!(
        (
            rows.row_data(0).unwrap().style,
            rows.row_data(2).unwrap().style
        ),
        (0, 1)
    );
    assert!(
        f.h.comp
            .get_quick_label()
            .starts_with("Quick view: weekly 84 %, Fable no reading, CPU no reading")
    );
}

/// Rule 1461: the worker drops CPU temp's cap when its source goes away (the cap lands before the empty reading), and
/// sets it again once a monitor is found: the item leaves the card with no dash, and comes back.
#[test]
fn cpu_temp_leaves_when_its_source_goes_and_comes_back_when_found() {
    let f = live_side();
    let shown = |f: &Fx| card(f).into_iter().find(|(i, _)| i == "pc.cpu_temp");
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    assert_eq!(shown(&f), None, "readable but not ticked by default");
    // The user ticks it in the popover.
    f.ctl.borrow_mut().quick_toggle("pc.cpu_temp");
    assert!(quickview_sections(&f.prefs)[1].is_on("pc.cpu_temp"));
    let reading = |t: Option<f32>| PcReading {
        cpu_temp: t,
        ..PcReading::default()
    };
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(reading(Some(58.0))));
    assert_eq!(shown(&f).map(|(_, v)| v).as_deref(), Some("58\u{b0}"));
    let lost = Caps {
        cpu_temp: false,
        ..all_caps()
    };
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(lost));
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(reading(None)));
    assert_eq!(shown(&f), None, "gone, not a dash");
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(reading(Some(61.0))));
    assert_eq!(shown(&f).map(|(_, v)| v).as_deref(), Some("61\u{b0}"));
}

#[test]
fn a_limit_whose_reset_passed_shows_the_dash() {
    let f = live_side();
    let mut l = default_sections();
    l[0].on = ids_of(&["ai.five_hour", "ai.weekly"]);
    set_quickview_sections(&f.prefs, &l);
    let id = f.ctl.borrow().front_id().unwrap();
    let now = unix_now();
    report(
        &f,
        &id,
        Report {
            models: None,
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now - 10,
            }),
            weekly: Some(Limit {
                used: 50.0,
                resets_at: now + 600,
            }),
        },
    );
    assert_eq!(
        values(&f)[..2],
        ["\u{2013}", "50%"],
        "5-hour, then Weekly (one order everywhere, rule 1462)"
    );
    let rows = f.h.comp.get_quick_rows();
    let five = (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .find(|r| r.id == "ai.five_hour")
        .unwrap();
    assert_eq!((five.value.as_str(), five.ticks), ("\u{2013}", 0));
    // Rule 1815: the popover counts down to the reset that is still ahead, and only to that one.
    f.ctl.borrow_mut().quick_clicked();
    let weekly = pick(&f, "ai.weekly").value;
    // Half used with the week nearly over: its pace is said last.
    assert!(
        weekly.ends_with(" \u{b7} in 10 m \u{b7} will last"),
        "{weekly}"
    );
    assert_eq!(pick(&f, "ai.five_hour").value, "\u{2013}");
}

/// Rule 1815: the quick view's 30 s tick alone redraws an open popover's countdown.
#[test]
fn the_tick_moves_an_open_popovers_countdown() {
    let f = live_side();
    let weekly = |left: i64| Report {
        models: None,
        five_hour: None,
        weekly: Some(Limit {
            used: 50.0,
            resets_at: unix_now() + left,
        }),
    };
    let id = f.ctl.borrow().front_id().unwrap();
    report(&f, &id, weekly(1200));
    f.ctl.borrow_mut().quick_clicked();
    // What the start still had to redraw is through.
    f.h.advance(1000);
    let ends = |w: &str| pick(&f, "ai.weekly").value.ends_with(w);
    assert!(ends(" \u{b7} in 20 m \u{b7} will last"));
    // Ten minutes less, with nothing told to redraw (the test's clock does not move the wall's).
    f.ctl.borrow_mut().usage.report(weekly(600), unix_now());
    f.h.advance(20_000);
    assert!(
        ends(" \u{b7} in 20 m \u{b7} will last"),
        "nothing else redraws it"
    );
    f.h.advance(10_000);
    assert!(ends(" \u{b7} in 10 m \u{b7} will last"));
}

#[test]
fn the_card_hides_with_the_switch_off_and_the_popover_closes() {
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    assert!(f.h.comp.get_quick_open());
    f.ctl.borrow_mut().toggle_sidebar();
    assert!(f.h.comp.get_sidebar_collapsed());
    assert!(!f.h.comp.get_quick_shown());
    assert!(
        !f.h.comp.get_quick_open(),
        "collapsing the sidebar closes the popover"
    );
    assert!(!f.ctl.borrow().quick.open);
    f.ctl.borrow_mut().toggle_sidebar();
    assert!(f.h.comp.get_quick_shown());
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_quick_shown());
    // Nothing the card can draw is ticked (only ids from a newer Flare): the usage defaults show, so the card can
    // still be clicked.
    set_quickview_on(&f.prefs, true);
    let mut l = default_sections();
    l[0].on = ids_of(&["plugin.ci"]);
    l[1].on.clear();
    set_quickview_sections(&f.prefs, &l);
    f.ctl.borrow_mut().refresh();
    assert!(f.h.comp.get_quick_shown());
    assert_eq!(card(&f).len(), 2, "the weekly and Fable limits");
}

/// Rules 1404 and 1414: the popover writes ticks to their sections, keeps the last drawn item, and each section has
/// its own style; the old single look is gone.
#[test]
fn the_popover_writes_ticks_and_each_sections_style() {
    let f = live_side();
    open_all(&f);
    let p = picks(&f);
    assert_eq!(p[0].id.as_str(), USAGE);
    assert_eq!(p[0].name.as_str(), "USAGE");
    assert_eq!(p.iter().filter(|p| p.kind == 0).count(), 2);
    let rows: Vec<String> = p.iter().map(|p| p.id.to_string()).collect();
    for id in ["ai.weekly", "ai.models", "ai.account", "pc.cpu", "pc.ram"] {
        f.ctl.borrow_mut().quick_toggle(id);
    }
    assert_eq!(qi_shown(&f), vec!["pc.gpu"]);
    f.ctl.borrow_mut().quick_toggle("pc.gpu");
    assert_eq!(qi_shown(&f), vec!["pc.gpu"], "the last one is locked");
    assert!(pick(&f, "pc.gpu").locked);
    assert_eq!(
        picks(&f)
            .iter()
            .map(|p| p.id.to_string())
            .collect::<Vec<_>>(),
        rows,
        "no row moved"
    );
    f.ctl.borrow_mut().quick_toggle("ai.agents");
    f.ctl.borrow_mut().quick_style_picked(USAGE, 1);
    f.ctl.borrow_mut().quick_style_picked(PERF, 0);
    let l = quickview_sections(&f.prefs);
    assert_eq!(
        (l[0].style, l[1].style),
        (SectionStyle::Dials, SectionStyle::Bars)
    );
    assert_eq!(pick(&f, USAGE).style, 1);
    let rows = f.h.comp.get_quick_rows();
    let styles: Vec<(String, i32)> = (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .map(|r| (r.id.to_string(), r.style))
        .collect();
    assert_eq!(styles, vec![("ai.agents".into(), 1), ("pc.gpu".into(), 0)]);
    f.ctl.borrow_mut().quick_dismissed();
    assert!(!f.h.comp.get_quick_open());
}

fn qi_shown(f: &Fx) -> Vec<String> {
    let caps = f.ctl.borrow().quick.caps;
    crate::quick_items::shown_ids(&quickview_sections(&f.prefs), &caps)
        .into_iter()
        .map(String::from)
        .collect()
}

/// Rule 1412 (a): the pointer held at every pixel across the boundaries, and jittered ±3 px on each, through the real
/// window: the slot changes at most once per crossing and never goes back and forth.
#[test]
fn a_drag_never_flickers_between_two_slots() {
    let f = live_side();
    open_all(&f);
    let h = &f.h;
    let (x, y) = grip(&f, "ai.weekly");
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Left);
    h.move_to(x, y + 1.0);
    assert_eq!(drag_to(&f), Some(0), "the drag began");
    // Down a pixel at a time to the section's foot and back up.
    let mut seen = vec![0];
    for d in (1..=240).chain((0..=240).rev()) {
        h.move_to(x, y + d as f32);
        let to = drag_to(&f).unwrap();
        if *seen.last().unwrap() != to {
            seen.push(to);
        }
    }
    assert_eq!(
        seen,
        vec![0, 1, 2, 3, 4, 5, 4, 3, 2, 1, 0],
        "each slot once each way"
    );
    // Jitter ±3 px on each boundary (each row's midpoint, and the dead zone's edges).
    for b in 1..4 {
        for edge in [-6.0, 0.0, 6.0] {
            let at = y + b as f32 * 30.0 + edge;
            h.move_to(x, at - 25.0);
            h.move_to(x, at);
            let mut last = drag_to(&f).unwrap();
            let mut changes = 0;
            for k in 0..120 {
                let j = [-3.0, 2.0, -1.0, 3.0, 0.0, -2.0, 1.0][k % 7];
                h.move_to(x, at + j);
                let to = drag_to(&f).unwrap();
                if to != last {
                    changes += 1;
                    last = to;
                }
            }
            assert!(changes <= 1, "boundary {b}, edge {edge}: {changes} changes");
        }
    }
    h.release(x, y, PointerEventButton::Left);
    h.advance(GLIDE_MS + 10);
    assert!(f.ctl.borrow().quick.drag.is_none());
}

/// Rule 1413 (b): an item dragged far past its section's foot stays in its section: its slot is the section's last,
/// the lifted row is held at the foot, and Performance is untouched.
#[test]
fn an_item_never_leaves_its_section() {
    let f = live_side();
    open_all(&f);
    let perf_before = quickview_sections(&f.prefs)[1].clone();
    let h = &f.h;
    let (x, y) = grip(&f, "ai.weekly");
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Left);
    for d in [10.0, 100.0, 300.0, 500.0] {
        h.move_to(x, y + d);
    }
    assert_eq!(drag_to(&f), Some(5), "the usage section's last slot");
    assert!(
        (f.h.comp.get_quick_drag_dy() - 150.0).abs() < 0.5,
        "held at the section's foot: {}",
        f.h.comp.get_quick_drag_dy()
    );
    // No Performance row moved aside.
    assert!(
        picks(&f)
            .iter()
            .filter(|p| p.sec == 1)
            .all(|p| p.shift == 0.0 && !p.lifted)
    );
    h.release(x, y + 500.0, PointerEventButton::Left);
    h.advance(GLIDE_MS + 10);
    let l = quickview_sections(&f.prefs);
    assert_eq!(
        l[0].items,
        ids_of(&[
            "ai.models",
            "ai.five_hour",
            "ai.account",
            "ai.credits",
            "ai.agents",
            "ai.weekly"
        ])
    );
    assert_eq!(l[1], perf_before);
    assert_eq!(
        items_of(&f, USAGE).last().map(String::as_str),
        Some("ai.weekly")
    );
}

/// Rule 1412 (c): a heading's grip drags its whole section; dropped under Performance, the sections swap and the card
/// follows.
#[test]
fn a_section_drag_swaps_the_sections_and_the_card_follows() {
    let f = live_side();
    open_all(&f);
    let h = &f.h;
    let (x, y) = grip(&f, USAGE);
    let perf_y = pick(&f, PERF).y;
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Left);
    for k in 1..=20 {
        h.move_to(x, y + k as f32 * 20.0);
    }
    assert_eq!(drag_to(&f), Some(1));
    // Every Performance row moved up by the usage section's height and the gap; every usage row is lifted.
    let ps = picks(&f);
    let shift = -(perf_y);
    assert!(
        ps.iter()
            .filter(|p| p.sec == 1)
            .all(|p| (p.shift - shift).abs() < 0.5),
        "{shift}"
    );
    assert!(ps.iter().filter(|p| p.sec == 0).all(|p| p.lifted));
    h.release(x, y + 400.0, PointerEventButton::Left);
    h.advance(GLIDE_MS + 10);
    let l = quickview_sections(&f.prefs);
    assert_eq!((l[0].id.as_str(), l[1].id.as_str()), (PERF, USAGE));
    assert_eq!(picks(&f)[0].id.as_str(), PERF);
    assert_eq!(
        card(&f)[0].0,
        "pc.cpu",
        "the card follows: Performance first"
    );
    let rows = f.h.comp.get_quick_rows();
    let first_usage = (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .find(|r| r.id.starts_with("ai."))
        .unwrap();
    assert!(first_usage.rule, "a rule between the two");
}

/// Rule 1412 (d): readings arriving mid-drag (the PC every 2 s, a status line report, the probe) change values in
/// place: the drag keeps its slot and offsets, no row comes or goes, and the release still commits.
#[test]
fn readings_mid_drag_keep_the_drag() {
    let f = live_side();
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(Caps::basic()));
    f.ctl.borrow_mut().quick_clicked();
    let h = &f.h;
    let (x, y) = grip(&f, "pc.ram");
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Left);
    h.move_to(x, y - 20.0);
    h.move_to(x, y - 40.0);
    let to = drag_to(&f);
    let before = picks(&f);
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(PcReading {
        ram: Some((21 << 30, 64 << 30)),
        cpu: Some(0.12),
        ..PcReading::default()
    }));
    let id = f.ctl.borrow().front_id().unwrap();
    report(
        &f,
        &id,
        Report {
            models: None,
            five_hour: None,
            weekly: Some(Limit {
                used: 30.0,
                resets_at: unix_now() + 3600,
            }),
        },
    );
    // The probe finds a GPU mid-drag: its rows wait for the commit.
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    let after = picks(&f);
    assert_eq!(drag_to(&f), to, "the slot held");
    assert_eq!(after.len(), before.len(), "no row came or went");
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(
            (a.id.as_str(), a.y, a.shift, a.lifted),
            (b.id.as_str(), b.y, b.shift, b.lifted)
        );
    }
    assert_eq!(
        pick(&f, "pc.ram").value.as_str(),
        "21 / 64 GB",
        "the value changed in place"
    );
    assert!(f.ctl.borrow().quick.drag.is_some(), "still dragging");
    h.move_to(x, y - 60.0);
    h.release(x, y - 60.0, PointerEventButton::Left);
    h.advance(GLIDE_MS + 10);
    let perf = &quickview_sections(&f.prefs)[1];
    assert_eq!(perf.items[0], "pc.ram", "the drop landed: {:?}", perf.items);
    assert!(
        picks(&f).iter().any(|p| p.id == "pc.gpu"),
        "the GPU joined after the commit"
    );
}

/// Rule 1412 (e): the release glides the row to the slot the drag showed and commits that order; at the commit every
/// row's new place is where it was drawn (no jump), and the offsets are gone.
#[test]
fn the_release_commits_the_order_shown_with_no_jump() {
    let f = live_side();
    open_all(&f);
    let h = &f.h;
    let (x, y) = grip(&f, "ai.weekly");
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Left);
    for d in [10.0, 20.0, 30.0, 40.0, 47.0] {
        h.move_to(x, y + d);
    }
    let to = drag_to(&f).unwrap();
    assert_eq!(to, 1, "Weekly over Fable's midpoint and its dead zone");
    let shown: Vec<(String, f32)> = picks(&f)
        .iter()
        .filter(|p| !p.lifted)
        .map(|p| (p.id.to_string(), p.y + p.shift))
        .collect();
    let weekly_from = pick(&f, "ai.weekly").y;
    h.release(x, y + 47.0, PointerEventButton::Left);
    assert_eq!(f.h.comp.get_quick_phase(), 2, "gliding");
    let settle = f.h.comp.get_quick_drag_dy();
    assert_eq!(settle, 30.0, "to the slot shown");
    h.advance(GLIDE_MS / 2);
    assert!(f.ctl.borrow().quick.drag.is_some(), "still gliding");
    h.advance(GLIDE_MS);
    assert!(f.ctl.borrow().quick.drag.is_none(), "committed");
    assert_eq!(
        (f.h.comp.get_quick_phase(), f.h.comp.get_quick_drag_dy()),
        (0, 0.0)
    );
    assert_eq!(
        quickview_sections(&f.prefs)[0].items,
        ids_of(&[
            "ai.models",
            "ai.weekly",
            "ai.five_hour",
            "ai.account",
            "ai.credits",
            "ai.agents"
        ])
    );
    for (id, at) in shown {
        let p = pick(&f, &id);
        assert_eq!((p.y, p.shift), (at, 0.0), "{id} stays where it was drawn");
    }
    assert_eq!(pick(&f, "ai.weekly").y, weekly_from + settle);
}

/// Rule 1412: Alt+Down moves the highlighted item one place with the glide, the highlight following it; Alt+Shift+Up
/// moves its whole section; a key while a glide runs commits the first glide before the next.
#[test]
fn the_keys_move_an_item_and_a_section_with_the_glide() {
    let f = live_side();
    open_all(&f);
    let h = &f.h;
    let down = char::from(Key::DownArrow).to_string();
    let up = char::from(Key::UpArrow).to_string();
    h.key_text(&down);
    h.key_alt(&down);
    assert_eq!(f.h.comp.get_quick_phase(), 2);
    assert_eq!(pick(&f, "ai.models").shift, -30.0, "Fable makes room");
    // A second Alt+Down before the glide ends: the first is committed, then the second runs.
    h.key_alt(&down);
    h.advance(GLIDE_MS + 10);
    assert_eq!(
        quickview_sections(&f.prefs)[0].items,
        ids_of(&[
            "ai.models",
            "ai.five_hour",
            "ai.weekly",
            "ai.account",
            "ai.credits",
            "ai.agents"
        ])
    );
    let hi = f.h.comp.get_quick_hi();
    assert_eq!(
        picks(&f)[hi as usize].id.as_str(),
        "ai.weekly",
        "the highlight followed"
    );
    // Down past Account, Credits and Agents to CPU (past the Performance heading), then Alt+Shift+Up:
    // Performance moves above usage.
    for _ in 0..4 {
        h.key_text(&down);
    }
    assert_eq!(
        picks(&f)[f.h.comp.get_quick_hi() as usize].id.as_str(),
        "pc.cpu"
    );
    let w = f.h.comp.window();
    let alt = slint::SharedString::from(char::from(Key::Alt));
    let shift = slint::SharedString::from(char::from(Key::Shift));
    w.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: alt.clone() });
    w.dispatch_event(slint::platform::WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    h.key_text(&up);
    w.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: shift });
    w.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: alt });
    h.advance(GLIDE_MS + 10);
    assert_eq!(quickview_sections(&f.prefs)[0].id, PERF);
    assert_eq!(
        picks(&f)[f.h.comp.get_quick_hi() as usize].id.as_str(),
        "pc.cpu"
    );
    // Escape closes it.
    h.key_text(&char::from(Key::Escape).to_string());
    assert!(!f.h.comp.get_quick_popover_open());
}

/// Rule 1407: the PC is read only for what shows: the card's PC items, or all the popover lists while it is open.
#[test]
fn the_pc_sampler_reads_only_what_shows() {
    let f = live_side();
    let wants = |f: &Fx| f.ctl.borrow().quick.sampler.running();
    assert!(wants(&f), "CPU and RAM are on the card by default");
    let mut l = default_sections();
    l[1].on.clear();
    set_quickview_sections(&f.prefs, &l);
    f.ctl.borrow_mut().refresh();
    assert!(!wants(&f), "no PC item on the card");
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    f.ctl.borrow_mut().quick_clicked();
    assert!(wants(&f), "the popover lists them");
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(PcReading {
        ram: Some((21 << 30, 64 << 30)),
        cpu: Some(0.12),
        net: Some((4_200_000.0, 300_000.0)),
        ..PcReading::default()
    }));
    assert_eq!(pick(&f, "pc.ram").value.as_str(), "21 / 64 GB");
    assert_eq!(
        pick(&f, "pc.net").value.as_str(),
        "\u{2193} 4.2 \u{b7} \u{2191} 0.3 MB/s"
    );
    f.ctl.borrow_mut().quick_dismissed();
    assert!(!wants(&f));
    // A late reading after the stop is dropped.
    f.ctl.borrow_mut().on_msg(UiMsg::Pc(PcReading {
        ram: Some((1, 2)),
        ..PcReading::default()
    }));
    assert_eq!(f.ctl.borrow().quick.pc, PcReading::default());
    let mut l = default_sections();
    l[1].on = ids_of(&["pc.net"]);
    set_quickview_sections(&f.prefs, &l);
    f.ctl.borrow_mut().refresh();
    assert_eq!(
        f.ctl.borrow().quick.sampler.wants(),
        bit("pc.net"),
        "only the network"
    );
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!wants(&f), "the card is gone");
}

#[test]
fn how_to_set_it_up_closes_the_popover_and_opens_the_page() {
    let f = live_side();
    let id = f.ctl.borrow().front_id().unwrap();
    f.ctl.borrow_mut().quick_clicked();
    f.ctl.borrow_mut().quick_link_clicked();
    assert!(!f.h.comp.get_quick_open());
    let url = crate::appctl::quickview_glue::SETUP_URL;
    let in_panel = f.ctl.borrow().panels.web_target(&id).as_deref() == Some(url);
    let in_browser = f.log.borrow().urls.iter().any(|u| u == url);
    assert!(in_panel || in_browser, "the setup page opens");
}

/// Rule 1485: on a supported PC with no helper and no CPU temp source, the popover offers the helper; its button
/// closes the popover and opens the sheet; Cancel closes the sheet. With a CPU temp source reading, no offer. The test
/// runs with `NoHelperOs`: nothing is installed and no UAC prompt can open.
#[test]
fn the_popover_offers_the_helper_and_its_button_opens_the_sheet() {
    use crate::temp_helper::{Facts, OFFER_LINE, Reach, TempMsg};
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    assert_eq!(
        f.h.comp.get_quick_offer().as_str(),
        "",
        "an unsupported PC: no offer"
    );
    let supported = Facts {
        supported: true,
        record: None,
        reach: Some(Reach::Absent),
        pawnio_current: true,
    };
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::TempHelper(TempMsg::Facts(supported.clone())));
    assert_eq!(f.h.comp.get_quick_offer().as_str(), OFFER_LINE);
    assert!(f.h.comp.get_quick_offer_button());
    f.ctl.borrow_mut().quick_offer_clicked();
    assert!(!f.h.comp.get_quick_open(), "the popover closes");
    assert!(f.h.comp.get_temp_sheet_open(), "the sheet opens");
    assert_eq!(
        f.h.comp.get_temp_sheet().title.as_str(),
        "Install the CPU temperature helper?"
    );
    assert!(f.h.comp.get_temp_sheet().faceit.contains("FACEIT"));
    f.ctl.borrow_mut().temp_sheet_cancel();
    assert!(!f.h.comp.get_temp_sheet_open());
    // Settings' Remove: the sheet in its Remove look.
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::TempHelper(TempMsg::Button("remove".into())));
    assert_eq!(f.h.comp.get_temp_sheet().primary.as_str(), "Remove");
    f.ctl.borrow_mut().temp_sheet_cancel();
    // A CPU temp source reads: no offer.
    let mut caps = all_caps();
    caps.cpu_temp = true;
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(caps));
    f.ctl.borrow_mut().quick_clicked();
    if !f.h.comp.get_quick_open() {
        f.ctl.borrow_mut().quick_clicked();
    }
    assert_eq!(f.h.comp.get_quick_offer().as_str(), "");
}

// ---- the account source (rules 1408 to 1411) and the foot (rule 1416) ----

fn api_running(f: &Fx) -> bool {
    f.ctl.borrow().quick.api.running()
}

fn answer(f: &Fx, result: Result<Report, crate::usage_api::Failure>, retry_unix: i64) {
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::UsageApi(crate::usage_api::ApiAnswer {
            account: 0,
            at_unix: unix_now(),
            result: result.map(|report| crate::usage_api::ClaudeReading {
                report,
                ..Default::default()
            }),
            retry_unix,
        }));
}

/// Rule 1536: an answer asked before the account in use changed is the old account's: it is dropped, for Claude and
/// for Codex, and the new account's is heard.
#[test]
fn an_answer_asked_before_an_account_switch_is_dropped() {
    use crate::usage_api::{ApiAnswer, ClaudeReading, Failure};
    let f = live_side();
    assert!(api_running(&f));
    f.ctl.borrow_mut().quick.api.fresh_account();
    let report = Report {
        weekly: Some(Limit {
            used: 90.0,
            resets_at: unix_now() + 3_600,
        }),
        ..Report::default()
    };
    answer(&f, Ok(report.clone()), unix_now() + 600);
    assert!(f.ctl.borrow().quick.api_last.is_none());
    assert_eq!(f.ctl.borrow().usage.limits_at(), None);
    let account = f.ctl.borrow().quick.api.account();
    f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(ApiAnswer {
        account,
        at_unix: unix_now(),
        result: Ok(ClaudeReading {
            report,
            ..ClaudeReading::default()
        }),
        retry_unix: unix_now() + 600,
    }));
    assert!(f.ctl.borrow().usage.limits_at().is_some());

    let codex = |account: u64| {
        let mut c = f.ctl.borrow_mut();
        c.quick.codex.set_running(true);
        c.quick_codex(ApiAnswer {
            account,
            at_unix: unix_now(),
            result: Err(Failure::Busy),
            retry_unix: unix_now() + 600,
        });
        c.quick.codex_note
    };
    f.ctl.borrow_mut().quick.codex.fresh_account();
    assert_eq!(codex(0), None);
    assert_eq!(codex(1), Some(Failure::Busy));
}

/// `3fa9c2d1` answers 34 % and 56 %.
fn work_reads(io: &crate::accounts::FakeIo) {
    io.usages.lock().unwrap().push((
        "3fa9c2d1".into(),
        crate::auto_switch::Reading {
            five_hour: Some(34),
            weekly: Some(56),
            ..Default::default()
        },
    ));
}

/// The popover read the other accounts `ago` seconds ago (34 % and 56 % of `3fa9c2d1`), and that one is in use now.
fn switched_after_a_reading(ago: i64) -> Fx {
    let f = live_side();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(unix_now() - ago));
    let io = super::live_switch_tests::with_accounts_live_set(&f, false, Some(clock), work_reads);
    let asked = |id: &str| {
        let want = format!("usage claude {id}");
        io.calls().contains(&want)
    };
    f.ctl.borrow_mut().quick_clicked();
    // One at a time: the second is asked once the first has answered.
    f.pump_until("both other accounts", |_| asked("5be0a7c4"));
    assert!(asked("3fa9c2d1") && !asked(crate::accounts::DEFAULT_ID));
    let old = Report {
        weekly: Some(Limit {
            used: 90.0,
            resets_at: unix_now() + 3_600,
        }),
        ..Report::default()
    };
    f.ctl.borrow_mut().usage.account(old, unix_now());
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| {
        f.ctl
            .borrow()
            .accounts_hub()
            .is_some_and(|h| h.borrow().store().active_id("claude") == "3fa9c2d1")
    });
    crate::accounts::set_active_dir("claude", None);
    f
}

/// Rules 1410 and 1536: a switch shows what the popover last read of the account in use now at once, never the old
/// account's numbers.
#[test]
fn a_switch_shows_the_new_accounts_last_reading_at_once() {
    let f = switched_after_a_reading(0);
    let ctl = f.ctl.borrow();
    let now = unix_now();
    assert_eq!(ctl.usage.five_hour(now).map(|l| l.used), Some(34.0));
    assert_eq!(ctl.usage.weekly(now).map(|l| l.used), Some(56.0));
    assert!(ctl.usage.limits_at().is_some());
}

/// Rule 1536: the card has no age to say, so a switch puts no reading over 5 minutes old on it. The popover's list of
/// accounts still has it, with its time.
#[test]
fn a_switch_puts_no_old_reading_on_the_card() {
    let f = switched_after_a_reading(3_600);
    let ctl = f.ctl.borrow();
    let now = unix_now();
    assert!(ctl.usage.five_hour(now).is_none() && ctl.usage.weekly(now).is_none());
    assert_eq!(ctl.usage.limits_at(), None);
    let hub = ctl.accounts_hub().unwrap();
    let all = hub
        .borrow()
        .limits_of_all("claude", &Default::default(), None);
    assert!(all[1].in_use && all[1].at.is_some_and(|at| at <= now - 3_600));
}

/// Rule 1410: an account picked while the popover's read of it is under way shows that answer when it comes, with no
/// second call.
#[test]
fn an_answer_under_way_at_a_switch_shows_on_the_card() {
    let f = live_side();
    // Nobody is asked before the card is back, and from there on no answer is heard before the pick.
    set_quickview_on(&f.prefs, false);
    let io = with_limits(&f);
    set_quickview_on(&f.prefs, true);
    f.ctl.borrow_mut().refresh();
    let hub = f.ctl.borrow().accounts_hub().unwrap();
    // Without the live switch a pick is in use at once, before the answer is heard.
    hub.borrow_mut().set_live(false);
    f.ctl.borrow_mut().quick_clicked();
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    assert_eq!(hub.borrow().store().active_id("claude"), "3fa9c2d1");
    assert_eq!(f.ctl.borrow().usage.limits_at(), None);
    f.pump_until("the answer on the card", |f| {
        let week = f.ctl.borrow().usage.weekly(unix_now());
        week.map(|l| l.used) == Some(56.0)
    });
    let asked = |c: &&String| c.as_str() == "usage claude 3fa9c2d1";
    assert_eq!(io.calls().iter().filter(asked).count(), 1);
    crate::accounts::set_active_dir("claude", None);
}

// ---- every account's limits over the popover's list ----

/// The block's lines: whether a head, its name, its value and whether it is dim.
fn account_lines(f: &Fx) -> Vec<(bool, String, String, bool)> {
    let l = f.h.comp.get_quick_accounts();
    (0..l.row_count())
        .filter_map(|i| l.row_data(i))
        .map(|l| (l.head, l.name.to_string(), l.value.to_string(), l.dim))
        .collect()
}

/// The accounts' names and states alone.
fn heads(f: &Fx) -> Vec<(String, String)> {
    account_lines(f)
        .into_iter()
        .filter(|l| l.0)
        .map(|l| (l.1, l.2))
        .collect()
}

fn five_and_week(five: f32, week: f32) -> Report {
    let limit = |used, left| {
        Some(Limit {
            used,
            resets_at: unix_now() + left,
        })
    };
    Report {
        five_hour: limit(five, 7_800),
        weekly: limit(week, 86_400),
        models: None,
    }
}

/// The sample's accounts: `3fa9c2d1` can be read (34 % and 56 %), `5be0a7c4` is signed out.
fn with_limits(f: &Fx) -> Arc<crate::accounts::FakeIo> {
    let io = super::live_switch_tests::with_accounts_live_set(f, false, None, |io| {
        work_reads(io);
        io.use_fails.lock().unwrap().push((
            ("claude".into(), "5be0a7c4".into()),
            crate::account_limits::Unread {
                failure: crate::usage_api::Failure::NoLogin,
                gone: true,
            },
        ));
    });
    // The start makes the account in use live, and its source starts over with that.
    f.pump_until("the live login", |f| {
        let hub = f.ctl.borrow().accounts_hub().unwrap();
        let busy = hub.borrow().live_busy();
        !busy && io.calls().iter().any(|c| c == "make-live claude default")
    });
    io
}

/// The source's answer for the Claude account in use, which came `ago` seconds ago.
fn told(f: &Fx, result: Result<Report, crate::usage_api::Failure>, ago: i64) {
    let account = f.ctl.borrow().quick.api.account();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::UsageApi(crate::usage_api::ApiAnswer {
            account,
            at_unix: unix_now() - ago,
            result: result.map(|report| crate::usage_api::ClaudeReading {
                report,
                ..Default::default()
            }),
            retry_unix: unix_now() + 600,
        }));
}

/// Every other account has answered.
fn wait_for_the_others(f: &Fx) {
    f.pump_until("the other accounts", |f| {
        let h = heads(f);
        h.len() == 3
            && h[1].1 != "Asking"
            && h[2].0 == "side.project@example.com"
            && h[2].1 == "Signed out"
    });
}

/// Every account's limits stand over the open popover's list: the one in use first with the source's own numbers, the
/// other with what its own login gave, a signed-out one with its state alone.
#[test]
fn the_popover_shows_every_accounts_limits() {
    let f = live_side();
    let _io = with_limits(&f);
    told(&f, Ok(five_and_week(62.0, 10.0)), 0);
    assert!(account_lines(&f).is_empty(), "the popover is closed");
    f.ctl.borrow_mut().quick_clicked();
    wait_for_the_others(&f);
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    assert_eq!(
        heads(&f),
        [
            line("name@example.com", "In use"),
            line("work@company.com", ""),
            line("side.project@example.com", "Signed out"),
        ]
    );
    let all = account_lines(&f);
    assert_eq!(all.len(), 7, "{all:?}");
    for (i, name, starts) in [
        (1, "5-hour", "62% \u{b7} "),
        (2, "Weekly", "10% \u{b7} "),
        (4, "5-hour", "34% \u{b7} "),
        (5, "Weekly", "56% \u{b7} "),
    ] {
        let (head, n, value, dim) = &all[i];
        assert!(!head && n == name && !dim, "{all:?}");
        assert!(value.starts_with(starts), "{value}");
        assert!(value.contains(" \u{b7} in "), "its reset: {value}");
    }
    assert!(f.h.comp.get_quick_accounts_h() > 0.0);
    // The list under it is the one there was.
    assert!(pick(&f, "ai.five_hour").value.starts_with("62%"));
}

/// Closing the popover takes the block away. The accounts not asked yet are asked all the same, once (rule 2217).
#[test]
fn the_accounts_block_goes_when_the_popover_closes() {
    let f = live_side();
    let io = with_limits(&f);
    let asked = |id: &str| {
        let want = format!("usage claude {id}");
        io.calls().iter().filter(|c| **c == want).count()
    };
    f.ctl.borrow_mut().quick_clicked();
    assert!(!account_lines(&f).is_empty());
    // The first one is on its way: its answer comes after the close.
    f.ctl.borrow_mut().quick_dismissed();
    assert!(account_lines(&f).is_empty());
    assert_eq!(f.h.comp.get_quick_accounts_h(), 0.0);
    f.pump_until("both answers", |f| {
        let hub = f.ctl.borrow().accounts_hub().unwrap();
        let all = hub
            .borrow()
            .limits_of_all("claude", &Default::default(), None);
        all[1].at.is_some() && all[2].failed.is_some()
    });
    for _ in 0..5 {
        f.ctl.borrow_mut().quick_redraw();
        f.pump();
    }
    assert_eq!((asked("3fa9c2d1"), asked("5be0a7c4")), (1, 1));
    assert!(account_lines(&f).is_empty());
}

/// An answer that makes the block shorter waits for the end of a drag, so the list does not move under the pointer.
#[test]
fn an_answer_during_a_drag_changes_the_block_only_after_it() {
    let f = live_side();
    let _io = with_limits(&f);
    open_all(&f);
    wait_for_the_others(&f);
    f.h.advance(0);
    assert_eq!(heads(&f)[0].1, "In use \u{b7} Asking");
    let (before, height) = (account_lines(&f), f.h.comp.get_quick_accounts_h());
    let (x, y) = grip(&f, "ai.weekly");
    f.h.move_to(x, y);
    f.h.press(x, y, PointerEventButton::Left);
    f.h.move_to(x, y + 20.0);
    assert!(f.ctl.borrow().quick.drag.is_some(), "dragging");
    told(&f, Err(crate::usage_api::Failure::Network), 0);
    assert_eq!(account_lines(&f), before);
    assert_eq!(f.h.comp.get_quick_accounts_h(), height);
    f.h.release(x, y + 20.0, PointerEventButton::Left);
    f.h.advance(GLIDE_MS + 10);
    assert!(f.ctl.borrow().quick.drag.is_none(), "committed");
    assert_eq!(heads(&f)[0].1, "In use \u{b7} No connection");
    assert!(f.h.comp.get_quick_accounts_h() < height);
}

/// A click on the card's Account row, as the pointer makes it.
fn click_account(f: &Fx) {
    f.h.advance(0);
    let c = &f.h.comp;
    let y = c.get_quick_card_y() + c.get_quick_account_y() + 14.0;
    f.h.click(c.get_quick_card_x() + 40.0, y);
    f.pump();
    f.h.advance(0);
}

/// The account menu's lines: the words at the right, the percent used and whether the ring is drawn.
fn week_lines(f: &Fx) -> Vec<(String, i32, bool)> {
    (f.h.comp.get_quick_account_lines().iter())
        .map(|l| (l.week.to_string(), l.used, l.meter))
        .collect()
}

/// The user turned Claude's usage off, and the automatic switch still asks its account at its own pace (rule 1733):
/// opening Settings' Accounts page brings no call forward. With the usage on, it does.
#[test]
fn the_accounts_page_never_hurries_a_source_whose_usage_is_off() {
    let f = live_side();
    let _io = with_limits(&f);
    let shows = |on| f.ctl.borrow_mut().on_msg(UiMsg::AccountsPage(on));
    let next = || f.ctl.borrow().quick.api.held().next_in();
    set_quickview_on(&f.prefs, false);
    f.pump();
    {
        let mut c = f.ctl.borrow_mut();
        c.quick.api.set_running(false);
        c.auto_poll = true;
        c.quick_redraw();
        assert!(c.quick.api.running());
        c.quick.api.fresh_account_held(None);
        assert!(c.quick.api.take_held(crate::usage_api::Held::asked(10)));
    }
    assert!(next() > 100, "{}", next());
    shows(true);
    assert!(next() > 100, "{}", next());
    shows(false);
    set_quickview_on(&f.prefs, true);
    f.pump();
    shows(true);
    assert_eq!(next(), 0);
}

/// `agy -p "/credits"` starts agy in full: only the card's own agy tab asks it, never Settings' Accounts page.
#[test]
fn the_accounts_page_never_asks_agys_credits() {
    let f = live_side();
    let _io = with_limits(&f);
    let mut list = default_sections();
    let ai = (list.iter_mut())
        .find(|s| s.items.iter().any(|i| i == "ai.credits"))
        .unwrap();
    ai.on.push("ai.credits".into());
    set_quickview_sections(&f.prefs, &list);
    f.pump();
    let credits = || {
        let c = f.ctl.borrow();
        c.quick
            .agy_credits
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let mut c = f.ctl.borrow_mut();
    c.quick.found = vec![
        crate::usage_feed::AgentKind::Claude,
        crate::usage_feed::AgentKind::Agy,
    ];
    c.quick_redraw();
    drop(c);
    f.ctl.borrow_mut().on_msg(UiMsg::AccountsPage(true));
    assert!(f.ctl.borrow().quick.agy.running(), "the page asks agy");
    assert!(!credits(), "the card shows Claude");
    f.ctl.borrow_mut().quick_ai_picked("agy");
    assert!(credits(), "the card shows agy");
}

/// Another login took an account's place: the menu says so instead of a number, and a screen reader hears the same.
#[test]
fn a_changed_login_is_drawn_and_spoken_in_the_account_menu() {
    let f = live_side();
    let _io = with_limits(&f);
    click_account(&f);
    f.pump_until("the other accounts", |f| week_lines(f)[1].1 == 56);
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Accounts(crate::accounts_page::AccountsMsg::Read {
            ai: "claude",
            id: "3fa9c2d1".into(),
            read: crate::accounts::AccountRead {
                email: flare_settings::accounts::Email::new("other@example.com"),
                plan: None,
                login: true,
            },
        }));
    f.pump();
    let l = f.h.comp.get_quick_account_lines().row_data(1).unwrap();
    assert_eq!((l.week.as_str(), l.meter), ("Login changed", false));
    assert_eq!(l.spoken, "Login changed");
}

/// The account menu shows how much of each account's weekly limit is used and nothing of the 5-hour one. It asks the
/// accounts not in use only while it is open, with the popover's own pace, and its lines are changed in place.
#[test]
fn the_account_menu_shows_what_is_used_without_a_wait() {
    let f = live_side();
    let io = with_limits(&f);
    let calls = || {
        io.calls()
            .iter()
            .filter(|c| c.starts_with("usage "))
            .count()
    };
    told(&f, Ok(five_and_week(100.0, 99.6)), 0);
    let model = f.h.comp.get_quick_account_lines();
    // The menu is closed: its numbers come all the same (rule 2217).
    f.pump_until("the other accounts", |f| {
        let l = week_lines(f);
        l[1].1 == 56 && l[2].0 == "Sign in again"
    });
    assert_eq!(week_lines(&f)[0], ("100%".into(), 100, true));
    assert_eq!(calls(), 2);
    click_account(&f);
    assert!(f.h.comp.get_quick_account_open());
    let l = week_lines(&f);
    assert_eq!(l[1], ("56%".into(), 56, true));
    assert_eq!(l[2], ("Sign in again".into(), -1, false));
    assert!(
        f.h.comp.get_quick_account_lines() == model,
        "the same lines, changed in place"
    );
    let line = model.row_data(1).unwrap();
    assert!(
        line.spoken.starts_with("56% of the weekly limit used"),
        "{}",
        line.spoken
    );
    assert_eq!(calls(), 2);
    // Closed, opened again and the popover too: every account keeps its minute.
    f.h.comp.set_quick_account_open(false);
    f.h.advance(0);
    click_account(&f);
    assert!(f.h.comp.get_quick_account_open());
    f.h.comp.set_quick_account_open(false);
    f.ctl.borrow_mut().quick_clicked();
    f.pump();
    assert_eq!(calls(), 2);
}

/// Rule 2215: right after a start the card shows what the last run read, before any answer. A limit whose reset has
/// passed gives no number, and a newer reading is never replaced.
#[test]
fn the_card_shows_the_last_use_right_after_a_start() {
    use crate::account_limits::AccountUse;
    use crate::usage_feed::{AgentKind, AiUsage, NamedLimit, Window};
    let f = live_side();
    let at = unix_now() - 40_000;
    let saved = |ai: &str, used| crate::usage_keep::Saved {
        ai: ai.into(),
        id: "default".into(),
        email: None,
        at,
        used,
    };
    let mut claude = five_and_week(62.0, 97.0);
    claude.five_hour = claude.five_hour.map(|l| Limit {
        resets_at: at + 60,
        ..l
    });
    let agy = AiUsage {
        limits: vec![NamedLimit::pct(
            None,
            Window::Weekly,
            "Weekly",
            41.0,
            Some(unix_now() + 86_400),
        )],
        ..Default::default()
    };
    let text = crate::usage_keep::to_text(vec![
        saved("claude", AccountUse::Claude(claude)),
        saved("agy", AccountUse::Codex(agy)),
    ]);
    let io = super::live_switch_tests::with_accounts_live_set(&f, false, None, |io| {
        *io.usage_file.lock().unwrap() = text;
    });
    // The start makes the account in use live again, which starts its numbers over.
    f.pump_until("the live login", |f| {
        let hub = f.ctl.borrow().accounts_hub().unwrap();
        let busy = hub.borrow().live_busy();
        !busy && io.calls().iter().any(|c| c == "make-live claude default")
    });
    assert_eq!(f.ctl.borrow().usage.limits_at(), Some(at));
    assert!(values(&f)[0].starts_with("97%"), "{:?}", values(&f));
    let c = f.ctl.borrow();
    let seen = |ai, w| c.usage.ai(ai, unix_now()).main(w).and_then(|l| l.used);
    assert_eq!(seen(AgentKind::Claude, Window::Weekly), Some(97.0));
    assert_eq!(seen(AgentKind::Claude, Window::FiveHour), None);
    assert_eq!(seen(AgentKind::Agy, Window::Weekly), Some(41.0));
    drop(c);
    told(&f, Ok(five_and_week(1.0, 98.0)), 0);
    let again = |f: &Fx| f.ctl.borrow().usage.limits_at();
    let newer = again(&f);
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Accounts(crate::accounts_page::AccountsMsg::Kept(
            Vec::new(),
        )));
    assert_eq!(again(&f), newer);
}

/// The other accounts' limits are the popover's alone: the card and its accessible name stay as they were.
#[test]
fn the_card_is_the_same_with_two_accounts() {
    let f = live_side();
    let _io = with_limits(&f);
    told(&f, Ok(five_and_week(62.0, 10.0)), 0);
    f.pump();
    let look = |f: &Fx| {
        let c = &f.h.comp;
        (
            card(f),
            c.get_quick_label().to_string(),
            c.get_quick_content_h(),
        )
    };
    let before = look(&f);
    f.ctl.borrow_mut().quick_clicked();
    wait_for_the_others(&f);
    assert_eq!(look(&f), before);
}

/// A failed try says so until something newer is known: a status line reading that came after it, never one from
/// before it.
#[test]
fn a_status_line_reading_after_a_failed_try_is_fresh() {
    let f = live_side();
    let _io = with_limits(&f);
    let id = f.ctl.borrow().front_id().unwrap();
    report(&f, &id, five_and_week(62.0, 10.0));
    f.ctl.borrow_mut().quick_clicked();
    assert_eq!(heads(&f)[0].1, "In use");
    let busy = |ago: i64| {
        told(&f, Err(crate::usage_api::Failure::Busy), ago);
        heads(&f)[0].1.clone()
    };
    assert!(busy(0).starts_with("In use \u{b7} Busy, asked again later"));
    assert!(account_lines(&f)[1].3, "the number from before it is dim");
    assert_eq!(busy(60), "In use");
    assert!(!account_lines(&f)[1].3);
}

/// Codex keeps its session files for all its accounts together: numbers read from them after a login problem are never
/// shown as an account's, also not once a later try fails for another reason. The account's own last ones are.
#[test]
fn codex_numbers_from_the_session_files_are_never_given_to_an_account() {
    use crate::codex_usage::CodexReading;
    use crate::usage_api::{ApiAnswer, Failure};
    use crate::usage_feed::{AiUsage, NamedLimit, Window};
    let f = live_side();
    let io = Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.store.lock().unwrap().add("codex", "7c1d9e20");
    io.set_read("codex", "7c1d9e20", "work@company.com", "Plus");
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io, post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the Codex accounts", |_| {
        let h = hub.borrow();
        h.store()
            .of("codex")
            .is_some_and(|a| a.list.len() == 2 && a.list.iter().all(|x| x.email.is_some()))
    });
    {
        let mut c = f.ctl.borrow_mut();
        c.quick_saw(AgentKind::Codex);
        c.quick_ai_picked("codex");
        c.quick_clicked();
    }
    let tried = |result: Result<(f32, Option<Failure>), Failure>| {
        let mut c = f.ctl.borrow_mut();
        let account = c.quick.codex.account();
        c.quick_codex(ApiAnswer {
            account,
            at_unix: unix_now(),
            result: result.map(|(week, login)| CodexReading {
                usage: AiUsage {
                    limits: vec![NamedLimit::pct(
                        None,
                        Window::Weekly,
                        "Weekly",
                        week,
                        Some(unix_now() + 86_400),
                    )],
                    ..AiUsage::default()
                },
                login,
            }),
            retry_unix: unix_now() + 600,
        });
    };
    // The account in use's lines: up to the second head.
    let first = || {
        let mut l = account_lines(&f);
        let end = l.iter().skip(1).position(|l| l.0).unwrap() + 1;
        l.truncate(end);
        l
    };
    tried(Ok((91.0, Some(Failure::Expired))));
    assert!(pick(&f, "ai.weekly").value.starts_with("91%"));
    let l = first();
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(l[0].2, "In use \u{b7} Login expired");
    tried(Err(Failure::Busy));
    let l = first();
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(l[0].2, "In use \u{b7} Busy, asked again later");
    // Its own numbers, then the files' again: the last ones of its own stay, dim.
    tried(Ok((18.0, None)));
    let l = first();
    assert_eq!((l.len(), l[0].2.as_str()), (2, "In use"));
    assert!(l[1].2.starts_with("18%") && !l[1].3, "{l:?}");
    tried(Ok((91.0, Some(Failure::Expired))));
    let l = first();
    assert!(l[0].2.starts_with("In use \u{b7} Login expired"));
    assert!(l[1].2.starts_with("18%") && l[1].3, "{l:?}");
}

/// Rule 1408: the account is always read (no switch since 2026-12-04), but only while the card shows.
#[test]
fn the_account_is_asked_only_while_the_card_shows() {
    let f = live_side();
    assert!(api_running(&f), "on with the card");
    assert_eq!(
        f.h.comp.get_quick_missing().as_str(),
        "Asking your Claude account."
    );
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!api_running(&f), "the card is gone");
    set_quickview_on(&f.prefs, true);
    f.ctl.borrow_mut().toggle_sidebar();
    assert!(!api_running(&f), "the sidebar is collapsed");
    f.ctl.borrow_mut().toggle_sidebar();
    assert!(api_running(&f));
}

/// Rules 1411 and 1416: an account reading fills the limits like a status line's; with a reading and nothing wrong
/// the popover has no foot at all (no "N m ago" line).
#[test]
fn an_account_reading_shows_on_the_card_and_the_foot_goes() {
    let f = live_side();
    let now = unix_now();
    answer(
        &f,
        Ok(Report {
            models: None,
            five_hour: None,
            weekly: Some(Limit {
                used: 5.0,
                resets_at: now + 86_400,
            }),
        }),
        now + 120,
    );
    assert_eq!(values(&f)[..1], ["5%"]);
    assert_eq!(f.h.comp.get_quick_missing().as_str(), "");
    assert_eq!(f.h.comp.get_quick_problem().as_str(), "");
    assert!(!f.h.comp.get_quick_link());
    let id = f.ctl.borrow().front_id().unwrap();
    report(
        &f,
        &id,
        Report {
            models: None,
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now + 7800,
            }),
            weekly: Some(Limit {
                used: 6.0,
                resets_at: now + 86_400,
            }),
        },
    );
    assert_eq!(values(&f)[..1], ["6%"]);
}

/// Rules 1410 and 1416: a failed try says why in the foot; an answer after the card went away is dropped.
#[test]
fn a_failed_try_says_why_and_a_late_answer_is_dropped() {
    use crate::usage_api::Failure;
    let f = live_side();
    let retry = unix_now() + 600;
    answer(&f, Err(Failure::Busy), retry);
    let at = crate::quick_items::local_fields(retry * 1000);
    assert_eq!(
        f.h.comp.get_quick_problem().as_str(),
        format!(
            "Anthropic is busy, trying again at {:02}:{:02}.",
            at[3], at[4]
        )
    );
    assert_eq!(f.h.comp.get_quick_missing().as_str(), "No limits yet.");
    assert!(f.h.comp.get_quick_link(), "no reading yet: the setup link");
    answer(&f, Err(Failure::NoLogin), retry);
    assert_eq!(
        f.h.comp.get_quick_problem().as_str(),
        "Not signed in to Claude Code."
    );
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    let now = unix_now();
    answer(
        &f,
        Ok(Report {
            models: None,
            five_hour: None,
            weekly: Some(Limit {
                used: 5.0,
                resets_at: now + 86_400,
            }),
        }),
        now,
    );
    assert_eq!(
        f.ctl.borrow().usage.limits_at(),
        None,
        "a late answer is dropped"
    );
}

// ---- the AI tabs (provider tabs, rules 1462 to 1469) ----

/// The settings crate's AI ids are the agent list's, in its order.
#[test]
fn the_settings_ais_are_the_agent_list() {
    let ids: Vec<&str> = flare_agent::kinds::RESUMABLE_AGENTS
        .iter()
        .map(|a| a.as_str())
        .collect();
    assert_eq!(ids, flare_settings::quick_view::AIS);
}

fn ais(f: &Fx) -> Vec<(String, bool)> {
    f.h.comp
        .get_quick_ais()
        .iter()
        .map(|a| (a.id.to_string(), a.on))
        .collect()
}

/// Rule 1469: one AI found, no strip; a second found AI brings the strip, at the top of the usage section; a press
/// on a logo selects that AI (remembered), starts only its source, and Settings can hide it again.
#[test]
fn the_strip_shows_found_ais_and_a_pick_switches_the_source() {
    use crate::usage_feed::AgentKind;
    let f = live_side();
    let claude = AgentKind::Claude.as_str().to_string();
    assert_eq!(
        ais(&f),
        vec![(claude.clone(), true)],
        "one AI: no strip to draw"
    );
    assert!(api_running(&f));
    // Claude and Codex: the first two of the one agent list.
    f.ctl
        .borrow_mut()
        .quick_found(flare_agent::kinds::RESUMABLE_AGENTS[..2].to_vec());
    assert_eq!(
        ais(&f),
        vec![(claude.clone(), true), ("codex".to_string(), false)]
    );
    let rows = f.h.comp.get_quick_rows();
    let strip = rows
        .iter()
        .position(|r| r.kind == 4)
        .expect("the strip's place");
    assert_eq!(strip, 0, "at the top of the usage section");
    assert_eq!(f.h.comp.get_quick_strip_y(), rows.row_data(0).unwrap().y);
    f.ctl.borrow_mut().quick_ai_picked("codex");
    assert_eq!(
        flare_settings::quick_view::quickview_provider(&f.prefs).as_deref(),
        Some("codex")
    );
    // Both run: the one the card shows at its normal pace, the other slowly (rule 2217).
    let paces = |f: &Fx| {
        let c = f.ctl.borrow();
        assert!(c.quick.api.running() && c.quick.codex.running());
        (c.quick.api.pace(), c.quick.codex.pace())
    };
    use crate::usage_api::{BACKGROUND_S, EVERY_S};
    assert_eq!(paces(&f), (BACKGROUND_S, EVERY_S));
    assert!(f.h.comp.get_quick_label().contains("Quick view, Codex:"));
    // An AI not shown is never picked.
    f.ctl.borrow_mut().quick_ai_picked("agy");
    assert_eq!(f.ctl.borrow().quick_ai(), AgentKind::Codex);
    // Hidden in Settings: the strip goes, the card shows Claude again.
    flare_settings::quick_view::set_hidden_ais(&f.prefs, &["codex".to_string()]);
    f.ctl.borrow_mut().refresh();
    assert_eq!(ais(&f), vec![(claude.clone(), true)]);
    assert!(api_running(&f));
    assert!(!f.ctl.borrow().quick.codex.running());
}

/// Rule 1463: agy's status line fills agy's tab only; Claude's numbers stay as they were, and its tab joins the strip.
#[test]
fn an_agy_line_fills_agys_tab_only() {
    use crate::usage_feed::{AgentKind, AiUsage, NamedLimit, Window};
    let f = live_side();
    let claude = AgentKind::Claude.as_str().to_string();
    let now = unix_now();
    let id = f.ctl.borrow().front_id().unwrap();
    report(
        &f,
        &id,
        Report {
            models: None,
            five_hour: Some(Limit {
                used: 10.0,
                resets_at: now + 3600,
            }),
            weekly: Some(Limit {
                used: 20.0,
                resets_at: now + 86_400,
            }),
        },
    );
    f.ctl.borrow_mut().quick_agy_line(AiUsage {
        limits: vec![NamedLimit {
            as_left: true,
            ..NamedLimit::pct(None, Window::Weekly, "Weekly", 70.0, Some(now + 86_400))
        }],
        plan: Some("Pro".into()),
        credits: None,
        at: None,
    });
    assert_eq!(
        ais(&f),
        vec![(claude.clone(), true), ("agy".to_string(), false)]
    );
    let c = f.ctl.borrow().usage.ai(AgentKind::Claude, now);
    assert_eq!(c.main(Window::Weekly).and_then(|l| l.used), Some(20.0));
    f.ctl.borrow_mut().quick_ai_picked("agy");
    let card = card(&f);
    assert!(
        card.iter().any(|(id, v)| id == "ai.weekly" && v == "70%"),
        "{card:?}"
    );
    assert!(!card.iter().any(|(_, v)| v == "20%"), "never Claude's");
    // A fresh status line keeps `agy usage` quiet (rule 1465).
    assert!(!f.ctl.borrow().quick.agy.running());
}

/// Rule 1469: a computer with Codex only: no strip, no Claude tab, and the card shows Codex from the start; Settings
/// reads what was found.
#[test]
fn codex_alone_shows_codex_with_no_strip() {
    use crate::usage_feed::AgentKind;
    let f = live_side();
    f.ctl.borrow_mut().quick_found(vec![AgentKind::Codex]);
    assert_eq!(ais(&f), vec![("codex".to_string(), true)]);
    assert_eq!(f.ctl.borrow().quick_ai(), AgentKind::Codex);
    assert!(!api_running(&f), "Claude's account is not asked");
    assert!(f.ctl.borrow().quick.codex.running());
    let rows = f.h.comp.get_quick_rows();
    assert!(rows.iter().all(|r| r.kind != 4), "no strip");
    assert!(
        f.h.comp.get_quick_label().starts_with("Quick view:"),
        "one AI: the name is not read"
    );
    assert_eq!(
        flare_settings::quick_view::found_ais(&f.prefs),
        Some(vec!["codex".to_string()])
    );
}

/// Rules 1466 to 1468: the agy hook goes in only while the quick view is on, agy is found and not hidden, and never
/// from a dev build; it comes out when any of that stops (unticking agy among them), but never before the start's
/// look for an agy not applied yet; each state is applied once.
#[test]
fn the_agy_hook_follows_its_switches() {
    use crate::appctl::quickview_glue::hook_wanted;
    // (on, found, hidden, looked, applied, dev)
    assert_eq!(
        hook_wanted(true, true, false, true, None, false),
        Some(true)
    );
    assert_eq!(
        hook_wanted(true, true, false, true, Some(true), false),
        None,
        "once"
    );
    assert_eq!(
        hook_wanted(true, true, true, true, Some(true), false),
        Some(false),
        "agy unticked (hidden): restored"
    );
    assert_eq!(
        hook_wanted(false, true, false, true, Some(true), false),
        Some(false),
        "switch off"
    );
    assert_eq!(
        hook_wanted(true, false, false, true, Some(true), false),
        Some(false),
        "agy gone"
    );
    assert_eq!(
        hook_wanted(true, false, false, false, None, false),
        None,
        "nothing restored before the look"
    );
    assert_eq!(
        hook_wanted(true, false, false, true, None, false),
        Some(false),
        "after the look"
    );
    assert_eq!(
        hook_wanted(true, true, false, true, None, true),
        None,
        "a dev build never installs"
    );
    assert_eq!(
        hook_wanted(false, true, false, true, None, true),
        None,
        "and never takes out an installed Flare's hook"
    );
}

/// Rules 1534 and 1555: the Plan item is gone, so the account row carries the plan. When the accounts have no plan for
/// the account in use (agy's comes only from its status line), the row shows the plan the usage source read.
#[test]
fn the_account_row_shows_the_usage_plan_when_the_accounts_have_none() {
    use crate::usage_api::{ApiAnswer, ClaudeReading};
    let f = live_side();
    let io = std::sync::Arc::new(crate::accounts::FakeIo::new(std::path::PathBuf::from(
        "prof",
    )));
    io.set_read(
        "claude",
        crate::accounts::DEFAULT_ID,
        "name@example.com",
        "",
    );
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the account row", |f| {
        f.ctl.borrow_mut().refresh();
        f.h.comp.get_quick_account_y() >= 0.0
    });
    assert_eq!(f.h.comp.get_quick_account().plan.as_str(), "");
    f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(ApiAnswer {
        account: 0,
        at_unix: unix_now(),
        result: Ok(ClaudeReading {
            plan: Some("Max 20x".into()),
            ..ClaudeReading::default()
        }),
        retry_unix: unix_now() + 600,
    }));
    f.ctl.borrow_mut().refresh();
    assert_eq!(f.h.comp.get_quick_account().plan.as_str(), "Max 20x");
    assert_eq!(
        f.h.comp.get_quick_account().email.as_str(),
        "name@example.com"
    );
}

/// Rule 1529: a failed try still shows Claude's plan from its login (Max, 2026-12-12: "it's not telling me what plan
/// I'm on"), the failure still speaks in the foot and no limits time is stamped; the plan is kept for the next start,
/// and a kept plan is read before any reading. The Plan row is gone (rule 1555), so this reads the plan the card's
/// facts carry.
#[test]
fn the_plan_shows_when_the_limits_fail_and_is_kept() {
    use crate::usage_api::{ApiAnswer, ClaudeReading, Failure};
    use flare_settings::quick_view::{remember_plan, remembered_plan};
    let f = live_side();
    let mut l = default_sections();
    l[0].on = ids_of(&["ai.weekly"]);
    set_quickview_sections(&f.prefs, &l);
    f.ctl.borrow_mut().refresh();
    let plan_row = |f: &Fx| f.ctl.borrow().quick_facts().usage.plan;
    assert_ne!(plan_row(&f).as_deref(), Some("Max 20x"));
    let retry = unix_now() + 600;
    f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(ApiAnswer {
        account: 0,
        at_unix: unix_now(),
        result: Ok(ClaudeReading {
            plan: Some("Max 20x".into()),
            failed: Some(Failure::Busy),
            ..ClaudeReading::default()
        }),
        retry_unix: retry,
    }));
    assert_eq!(plan_row(&f).as_deref(), Some("Max 20x"));
    assert!(
        f.h.comp
            .get_quick_problem()
            .as_str()
            .starts_with("Anthropic is busy"),
        "the failure still says why"
    );
    assert_eq!(f.ctl.borrow().usage.limits_at(), None, "no limits reading");
    assert_eq!(
        remembered_plan(&f.prefs, "claude").as_deref(),
        Some("Max 20x")
    );

    // A new start with a kept plan: shown before any answer, no "no plan" line.
    let g = live_side();
    remember_plan(&g.prefs, "claude", Some("Max 5x"));
    remember_plan(&g.prefs, "agy", Some("Google AI Pro"));
    set_quickview_sections(&g.prefs, &l);
    g.ctl.borrow_mut().refresh();
    assert_eq!(plan_row(&g).as_deref(), Some("Max 5x"));
    // agy found by a line with no plan (the first lines come before agy reads its plan).
    g.ctl
        .borrow_mut()
        .quick_agy_line(crate::usage_feed::AiUsage::default());
    g.ctl.borrow_mut().quick_ai_picked("agy");
    assert_eq!(plan_row(&g).as_deref(), Some("Google AI Pro"));
    assert_eq!(
        g.h.comp.get_quick_problem().as_str(),
        "",
        "the kept plan needs no hint"
    );
    // agy not found (it can be a brief spawn failure): the kept plan stays.
    assert!(g.ctl.borrow().quick.agy.running(), "agy's source is on");
    g.ctl.borrow_mut().on_msg(UiMsg::AgyApi(ApiAnswer {
        account: 0,
        at_unix: unix_now(),
        result: Err(Failure::NoLogin),
        retry_unix: retry,
    }));
    assert_eq!(
        remembered_plan(&g.prefs, "agy").as_deref(),
        Some("Google AI Pro")
    );

    // A Claude login read badly (locked or half-written): the plan stays, the foot says why.
    let claude_answer = |f: &Fx, result| {
        f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(ApiAnswer {
            account: 0,
            at_unix: unix_now(),
            result,
            retry_unix: retry,
        }))
    };
    claude_answer(
        &f,
        Ok(ClaudeReading {
            failed: Some(Failure::NoLogin),
            ..ClaudeReading::default()
        }),
    );
    assert_eq!(plan_row(&f).as_deref(), Some("Max 20x"));
    assert_eq!(
        remembered_plan(&f.prefs, "claude").as_deref(),
        Some("Max 20x")
    );
    // Truly signed out: forgotten in this run and for the next start.
    claude_answer(&f, Err(Failure::NoLogin));
    assert_ne!(plan_row(&f).as_deref(), Some("Max 20x"));
    assert_eq!(remembered_plan(&f.prefs, "claude"), None);
}

// ---- the strip's hover and its tooltips (rules 1590 and 1591) ----

/// The card's strip in the window: its left and top edges, its width, and the cells' width (css px).
pub(super) struct StripAt {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) cell: f32,
}

impl StripAt {
    pub(super) fn of(f: &Fx) -> Self {
        let c = &f.h.comp;
        let w = c.get_quick_card_w() - 20.0;
        Self {
            x: c.get_quick_card_x() + 10.0,
            y: c.get_quick_card_y() + c.get_quick_strip_y(),
            w,
            cell: (w - 8.0) / 3.0,
        }
    }

    /// The left edge of cell `k` in the window.
    pub(super) fn left(&self, k: usize) -> f32 {
        self.x + 2.0 + k as f32 * (self.cell + 2.0)
    }

    /// The cell the point belongs to: the middle of a gap is the edge between two cells.
    fn owner(&self, x: f32) -> usize {
        (0..2)
            .take_while(|k| x >= self.left(k + 1) - 1.0)
            .count()
            .min(2)
    }

    /// The fill of cell `k`, beside its logo.
    pub(super) fn fill(&self, f: &Fx, frame: &crate::ui_harness::Frame, k: usize) -> [u8; 4] {
        frame.px(
            f.h.phys(self.left(k) + self.cell / 4.0),
            f.h.phys(self.y + 11.0),
        )
    }
}

/// A live sidebar whose strip shows Claude, Codex and agy.
pub(super) fn live_strip(scale: f32) -> Fx {
    live_strip_of(scale, &flare_agent::kinds::RESUMABLE_AGENTS[..3])
}

fn live_strip_of(scale: f32, found: &[AgentKind]) -> Fx {
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\a", None)],
            scale,
            ..Opts::default()
        },
        |p| set_sidebar_mode_stored(p, SidebarMode::Open),
    );
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    f.ctl.borrow_mut().refresh();
    f.ctl.borrow_mut().on_msg(UiMsg::PcCaps(all_caps()));
    f.ctl.borrow_mut().quick_found(found.to_vec());
    f.h.advance(0);
    assert_eq!(ais(&f).len(), found.len());
    f
}

/// The pointer rests until a tip shows, and its fade is over.
pub(super) fn rest(f: &Fx) {
    f.clock.set(f.clock.get() + 1001);
    f.ctl.borrow_mut().tick();
    f.h.advance(200);
}

/// Lit is the default `Theme.hover` (white at 6 %) over the plain fill, not some other thing over the logo's cell.
pub(super) fn lit(px: [u8; 4], plain: [u8; 4]) -> bool {
    let p = f32::from(plain[0]);
    let want = p + (255.0 - p) * 15.0 / 255.0;
    (f32::from(px[0]) - want).abs() <= 2.0
}

/// Rule 1590: at every x over the strip, one device pixel at a time, the logo under the pointer is drawn lit, with
/// its tip showing and the card drawn again by a PC reading while the pointer is still. The gaps between the cells
/// and the strip's ends belong to the nearest cell.
#[test]
fn the_logo_under_the_pointer_is_lit_at_every_pixel_of_the_strip() {
    let mut bad = Vec::new();
    // The selected logo has its own fill, so each logo is also looked at while another is selected. The whole strip
    // at 100 percent; at 150, and the other way round, only near the cells' edges (a frame takes long to draw).
    for (scale, selected, whole) in [
        (1.0_f32, "claude", true),
        (1.0, "agy", true),
        (1.5, "claude", false),
        (1.5, "agy", false),
    ] {
        let f = live_strip(scale);
        f.ctl.borrow_mut().quick_ai_picked(selected);
        f.h.advance(0);
        let sel = ais(&f).iter().position(|a| a.1).unwrap();
        let s = StripAt::of(&f);
        let plain = s.fill(&f, &f.h.render(), (1 + sel) % 3);
        let near_edge = |x: f32| {
            (0..3).any(|k| (x - s.left(k)).abs() < 3.0 || (x - s.left(k) - s.cell).abs() < 3.0)
        };
        let from = (s.x * scale).ceil() as i32;
        let to = ((s.x + s.w) * scale).floor() as i32;
        let mut xs: Vec<f32> = (from..to).map(|px| (px as f32 + 0.5) / scale).collect();
        if !whole {
            xs.retain(|x| near_edge(*x));
            xs.reverse();
        }
        let mut cpu = 0.1;
        for x in xs {
            let k = s.owner(x);
            f.h.move_to(x, s.y + 11.0);
            f.h.advance(0);
            rest(&f);
            cpu = if cpu > 0.8 { 0.1 } else { cpu + 0.05 };
            f.ctl.borrow_mut().on_msg(UiMsg::Pc(PcReading {
                cpu: Some(cpu),
                ..PcReading::default()
            }));
            f.h.advance(0);
            if k == sel {
                continue;
            }
            let px = s.fill(&f, &f.h.render(), k);
            if !lit(px, plain) {
                bad.push(format!(
                    "{scale} {selected} x {:.2} cell {k}: {px:?}, plain {plain:?}",
                    x - s.x
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} places with no lit logo:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// Rule 1590: a logo's tip never lies over the strip, so the next logo is seen lit from the moment the pointer is on
/// it; the last tip goes at once, and after a rest the logo's own tip shows, above it.
#[test]
fn a_logos_tip_is_above_it_and_never_hides_the_next_logos_highlight() {
    let f = live_strip(1.0);
    let ids = flare_agent::kinds::RESUMABLE_AGENTS.map(AgentKind::as_str);
    let names = ["Claude", "Codex"];
    // Both ways, and with the pointer jumping from one logo to the next as a quick hand does.
    for (selected, from, to) in [(2, 0, 1), (2, 1, 0), (0, 2, 1)] {
        f.ctl.borrow_mut().quick_ai_picked(ids[selected]);
        f.h.leave();
        f.h.advance(0);
        rest(&f);
        let s = StripAt::of(&f);
        let mid = |k: usize| s.left(k) + s.cell / 2.0;
        let plain = s.fill(&f, &f.h.render(), to);
        f.h.move_to(mid(from), s.y + 11.0);
        f.h.advance(0);
        rest(&f);
        let c = &f.h.comp;
        assert!(c.get_tip_visible(), "{from}");
        let foot = c.get_tip_y() + c.get_tip_h();
        f.h.move_to(mid(to), s.y + 11.0);
        f.h.advance(0);
        // A logo is an icon: since rule 1770 its tip shows at once, so the last tip is gone or is already this one's.
        assert!(
            !c.get_tip_visible() || c.get_tip_text().as_str() == names[to],
            "{from} to {to}: the last tip goes"
        );
        for ms in [0, 40, 40] {
            f.h.advance(ms);
            let px = s.fill(&f, &f.h.render(), to);
            assert!(
                lit(px, plain),
                "{from} to {to} after {ms} ms: {px:?}, plain {plain:?}"
            );
        }
        assert!(
            foot <= s.y,
            "the tip ends at {foot}, the strip is at {}",
            s.y
        );
        rest(&f);
        assert!(c.get_tip_visible(), "{from} to {to}: its own tip");
        assert_eq!(c.get_tip_text().as_str(), names[to]);
        assert_eq!(c.get_tip_side(), 1, "above");
    }
}

/// Rule 1590: an AI found while the pointer rests on the strip gives the place under it another logo. The tip is that
/// logo's, at its new box, with no move of the pointer.
#[test]
fn the_tip_follows_the_logos_when_an_ai_is_found_under_a_still_pointer() {
    let all = &flare_agent::kinds::RESUMABLE_AGENTS[..3];
    // The pointer's place in the strip's width, the AIs there first, and the logo under it before and after.
    for (at, first, before, after) in [
        // The same cell, another AI.
        (0.1, &all[1..], "Codex", (0, "Claude")),
        // The same AI in the same cell, which is narrower.
        (0.6, &all[..2], "Codex", (1, "Codex")),
        // Another cell.
        (0.9, &all[..2], "Codex", (2, "Antigravity")),
    ] {
        let f = live_strip_of(1.0, first);
        let s = StripAt::of(&f);
        f.h.move_to(s.x + s.w * at, s.y + 11.0);
        f.h.advance(0);
        rest(&f);
        let c = &f.h.comp;
        assert!(c.get_tip_visible());
        assert_eq!(c.get_tip_text().as_str(), before, "{at}");
        f.ctl.borrow_mut().quick_found(all.to_vec());
        f.h.advance(0);
        assert_eq!(ais(&f).len(), 3);
        rest(&f);
        assert!(c.get_tip_visible(), "{at}");
        assert_eq!(c.get_tip_text().as_str(), after.1, "{at}");
        let mid = s.left(after.0) + s.cell / 2.0;
        let point = c.get_tip_x() + c.get_tip_arrow();
        assert!((point - mid).abs() <= 1.0, "{at}: {point} for {mid}");
    }
}

/// Rule 1590: the popover's strip asks for its tips above the logos too.
#[test]
fn a_logo_in_the_popover_has_its_tip_above_it() {
    let f = live_strip(1.0);
    f.ctl.borrow_mut().quick_clicked();
    f.h.advance(0);
    let c = &f.h.comp;
    assert!(c.get_quick_popover_open());
    // The strip is 12 px in on both sides, under the 24 px title; the middle logo.
    let top = c.get_quick_pop_y() + 12.0 + 24.0 + 6.0;
    let mid = c.get_quick_pop_x() + c.get_quick_pop_w() / 2.0;
    f.h.move_to(mid, top + 11.0);
    f.h.advance(0);
    rest(&f);
    assert!(c.get_tip_visible());
    assert_eq!(c.get_tip_text().as_str(), "Codex");
    assert_eq!(c.get_tip_side(), 1, "above");
    assert!(c.get_tip_y() + c.get_tip_h() <= top);
    assert!((c.get_tip_x() + c.get_tip_arrow() - mid).abs() <= 1.0);
}
