//! Component tests for the sidebar quick view (issue #354, rules 1403 to 1406 and 1412 to 1417), headless: the card's
//! place between the plugin sections and the foot (a tall card too), its sections and tones, when it hides, its click
//! and keys and its focus ring, and the popover's keys, presses, grips and foot. The drag's behaviour through the real
//! glue is in `appctl/tests/quickview_tests.rs`. With `FLARE_QUICKVIEW_SHOTS=<folder>` the screenshot test saves the
//! card, the popover (at rest and mid-drag) and the window at 100 and 150 percent.

use std::cell::RefCell;
use std::rc::Rc;

use flare_settings::quick_view::{PERF, QuickSection, SectionStyle, USAGE, default_sections};
use slint::platform::{Key, PointerEventButton};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::account_limits::{self, Unread, Who};
use crate::appctl::quickview_glue::{limit_line, pick_model};
use crate::pc_stats::{Caps, PcReading};
use crate::quick_drag::{Drag, Slot};
use crate::quick_items::{self as qi, AccountNote, Facts};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::usage_api::Failure;
use crate::usage_feed::{AiUsage, NamedLimit, Window};
use crate::{
    AppWindow, PluginRow, QuickPick, QuickRow, QuickViewPopoverPreview, TabRow, TabSidebarPreview,
};

const NOW: i64 = 1_796_000_000;
/// The default `Theme.text-soft` (a lit neutral tick), `Theme.warn` and `Theme.accent-hi` (the focus ring).
const SOFT: [u8; 4] = [194, 191, 181, 255];
const WARN: [u8; 4] = [240, 169, 52, 255];
const ACCENT: [u8; 4] = [246, 162, 91, 255];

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

fn facts() -> Facts {
    Facts {
        now_unix: NOW,
        usage: AiUsage {
            limits: vec![
                NamedLimit::pct(None, Window::FiveHour, "5-hour", 62.0, Some(NOW + 7800)),
                NamedLimit::pct(None, Window::Weekly, "Weekly", 84.0, Some(NOW + 3 * 86_400)),
                NamedLimit::pct(
                    Some("fable"),
                    Window::Weekly,
                    "Fable",
                    16.0,
                    Some(NOW + 3 * 86_400),
                ),
            ],
            plan: Some("Max 20x".into()),
            credits: Some("Off".into()),
            at: Some(NOW - 180),
        },
        agents: (2, 5),
        pc: PcReading {
            ram: Some((21 << 30, 64 << 30)),
            cpu: Some(0.23),
            cores: Some(vec![
                0.12, 0.55, 0.08, 0.31, 0.9, 0.04, 0.22, 0.17, 0.64, 0.09, 0.38, 0.05, 0.71, 0.13,
                0.27, 0.46,
            ]),
            gpu: Some(0.47),
            vram: Some(((93 << 30) / 10, 16 << 30)),
            gpu_temp: Some(71.0),
            cpu_temp: Some(58.0),
            disk: Some((812 << 30, 1000 << 30)),
            disk_io: Some((1_200_000.0, 300_000.0)),
            net: Some((4_200_000.0, 300_000.0)),
            battery: Some((76.0, true)),
            uptime: Some(3 * 86_400 + 4 * 3600),
        },
        limits_at: Some(NOW - 180),
        ..Facts::default()
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The sections with the usage section's ticks, style and the Performance section's, in that order.
fn sections(
    usage: &[&str],
    u_style: SectionStyle,
    perf: &[&str],
    p_style: SectionStyle,
) -> Vec<QuickSection> {
    let mut l = default_sections();
    l[0].on = ids(usage);
    l[0].style = u_style;
    l[1].on = ids(perf);
    l[1].style = p_style;
    qi::normalize(&l)
}

/// The card's rows as the glue makes them, and their height.
fn card(list: &[QuickSection]) -> (Vec<QuickRow>, f32) {
    card_with(list, &facts())
}

/// The card's rows for these facts, and their height.
fn card_with(list: &[QuickSection], f: &Facts) -> (Vec<QuickRow>, f32) {
    let (rows, h) = qi::card_layout(list, &all_caps(), f, &qi::local_fields);
    let models = rows
        .iter()
        .map(|r| QuickRow {
            id: r.item.id.into(),
            label: r.item.label.as_str().into(),
            value: r.item.value.as_str().into(),
            dial: r.item.dial.as_str().into(),
            ticks: qi::ticks_on(r.item.fraction),
            tone: r.item.tone,
            arc: qi::arc_path(r.item.fraction).into(),
            kind: match r.item.kind {
                _ if r.item.na => 2,
                qi::Kind::Cores => 1,
                qi::Kind::Text => 2,
                qi::Kind::Heading => 3,
                qi::Kind::Strip => 4,
                qi::Kind::Account => 5,
                _ => 0,
            },
            na: r.item.na,
            style: i32::from(r.style == SectionStyle::Dials),
            col: r.col,
            y: r.y,
            h: r.h,
            rule: r.rule,
            cores: ModelRc::new(VecModel::from(r.item.cores.clone())),
        })
        .collect();
    (models, h)
}

/// The usage section alone in Bars, in the order Agents working, Weekly, 5-hour: 2 of 5 (40 %) neutral, 84 % warn,
/// 62 % neutral.
fn three_bars() -> Vec<QuickSection> {
    let list = sections(
        &["ai.five_hour", "ai.weekly", "ai.agents"],
        SectionStyle::Bars,
        &[],
        SectionStyle::Dials,
    );
    qi::reorder_items(&list, USAGE, &["ai.agents", "ai.weekly", "ai.five_hour"]).unwrap()
}

fn tab_rows(n: usize) -> Vec<TabRow> {
    (0..n)
        .map(|i| TabRow {
            id: format!("t{i}").into(),
            label: format!("tab {i}").into(),
            folder: format!("~\\work\\tab{i}").into(),
            active: i == 0,
            kept: true,
            prog: -1.0,
            ..TabRow::default()
        })
        .collect()
}

fn side(scale: f32, tabs: usize, list: &[QuickSection]) -> Harness<TabSidebarPreview> {
    let (rows, h) = card(list);
    let hh = Harness::new(scale, 700, 500, move || {
        let c = TabSidebarPreview::new().expect("the preview builds");
        c.set_rows(ModelRc::new(VecModel::from(tab_rows(tabs))));
        c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
        c.set_quick_content_h(h);
        c.set_quick_shown(true);
        c.set_quick_label("Quick view".into());
        c
    });
    hh.advance(0);
    hh
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// Rule 1403: the card is a fixed-height item right above the foot; the tab list takes the rest. The defaults: two
/// Bars rows (Weekly and Fable), the rule and a row of three dials (CPU temp is not ticked by default, rule 1460).
#[test]
fn the_card_sits_above_the_foot_and_the_tab_list_keeps_the_rest() {
    for s in SCALES {
        let h = side(s, 3, &qi::in_force(&default_sections(), &all_caps()));
        assert!(h.comp.get_quick_visible(), "scale {s}");
        let ch = h.comp.get_quick_h();
        assert!(
            near(ch, 10.0 + 20.0 + 8.0 + 20.0 + 19.0 + 46.0 + 10.0, 1.0),
            "scale {s}: card {ch}"
        );
        // 8 below the card, then the foot (51).
        let foot = h.comp.get_quick_y() + ch + 8.0;
        assert!(near(foot, 500.0 - 51.0, 1.5), "scale {s}: foot at {foot}");
        let list = h.comp.get_list_h();
        assert!(
            near(list, 500.0 - 50.0 - (ch + 12.0) - 51.0, 2.0),
            "scale {s}: list {list}"
        );
        assert!(near(h.comp.get_quick_x(), 8.0, 0.5));
        assert!(near(h.comp.get_quick_w(), 204.0, 0.5));
    }
    // v1's three Bars rows: 10, three 20 px rows 8 apart, 10.
    let h = side(1.0, 3, &three_bars());
    assert!(near(h.comp.get_quick_h(), 96.0, 1.0));
}

/// Rule 1403: ten items ticked make a tall card; it takes at most half of what the find box, the sections and the
/// foot leave (and scrolls inside), so the tab list keeps the other half and still scrolls to its end with 30 tabs.
#[test]
fn a_tall_card_keeps_half_and_the_tab_list_still_scrolls() {
    let ten = sections(
        &["ai.weekly", "ai.five_hour", "ai.agents"],
        SectionStyle::Bars,
        &[
            "pc.cpu",
            "pc.ram",
            "pc.gpu",
            "pc.vram",
            "pc.disk",
            "pc.gpu_temp",
            "pc.battery",
        ],
        SectionStyle::Bars,
    );
    let (_, want) = card(&ten);
    assert!(want > 280.0, "ten Bars rows: {want}");
    for s in SCALES {
        let h = side(s, 30, &ten);
        let ch = h.comp.get_quick_h();
        let cap = (500.0 - 50.0 - 51.0 - 12.0) / 2.0;
        assert!(near(ch, cap, 1.0), "scale {s}: card {ch}, cap {cap}");
        let list = h.comp.get_list_h();
        assert!(list >= cap - 1.0, "scale {s}: the list keeps half: {list}");
        let content = h.comp.get_list_content_h();
        for _ in 0..80 {
            h.wheel(110.0, 120.0, 0.0, -120.0);
            h.advance(16);
        }
        h.advance(500);
        let scroll = h.comp.get_list_scroll();
        assert!(
            near(scroll, -(content - list), 2.0),
            "scale {s}: the list scrolls to its end: {scroll} of {}",
            content - list
        );
        assert!(
            near(h.comp.get_quick_y() + ch + 8.0, 449.0, 1.5),
            "scale {s}"
        );
    }
}

/// Rule 1404: hidden while collapsed, switched off (the glue says not shown) or with nothing ticked; then it takes no
/// room.
#[test]
fn the_card_hides_collapsed_switched_off_or_empty() {
    let h = side(1.0, 3, &three_bars());
    let with = h.comp.get_list_h();
    h.comp.set_collapsed(true);
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "collapsed");
    h.comp.set_collapsed(false);
    h.comp.set_quick_shown(false);
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "switched off");
    assert!(
        near(h.comp.get_list_h(), with + 108.0, 1.0),
        "the list gets the room back"
    );
    h.comp.set_quick_shown(true);
    h.comp
        .set_quick_rows(ModelRc::new(VecModel::from(Vec::<QuickRow>::new())));
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "nothing ticked");
}

/// Rule 1403: the plugin sections keep their 45 percent with a tall card shown, and the list keeps a share.
#[test]
fn the_plugin_sections_keep_their_45_percent_with_the_card() {
    let mut plugin = Vec::new();
    for s in 0..6 {
        let sid: SharedString = format!("p{s}/k").into();
        plugin.push(PluginRow {
            kind: 0,
            sid: sid.clone(),
            text: "P".into(),
            check: -1,
            ..PluginRow::default()
        });
        for i in 0..50 {
            plugin.push(PluginRow {
                kind: 1,
                sid: sid.clone(),
                id: format!("i{i}").into(),
                text: "x".into(),
                check: -1,
                ..PluginRow::default()
            });
        }
    }
    for list in [
        three_bars(),
        sections(
            &["ai.weekly", "ai.five_hour", "ai.agents"],
            SectionStyle::Bars,
            &[
                "pc.cpu",
                "pc.ram",
                "pc.gpu",
                "pc.vram",
                "pc.disk",
                "pc.gpu_temp",
                "pc.battery",
            ],
            SectionStyle::Bars,
        ),
    ] {
        let (rows, ch) = card(&list);
        let plugin = plugin.clone();
        let h = Harness::new(1.0, 700, 500, move || {
            let c = TabSidebarPreview::new().expect("the preview builds");
            c.set_rows(ModelRc::new(VecModel::from(tab_rows(3))));
            c.set_plugin_rows(ModelRc::new(VecModel::from(plugin)));
            c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
            c.set_quick_content_h(ch);
            c.set_quick_shown(true);
            c
        });
        h.advance(0);
        assert!(h.comp.get_sections_h() <= 500.0 * 0.45 + 1.0);
        assert!(h.comp.get_sections_h() > 200.0);
        let list = h.comp.get_list_h();
        let total = 50.0 + list + h.comp.get_sections_h() + h.comp.get_quick_h() + 12.0 + 51.0;
        assert!(near(total, 500.0, 2.0), "{total}");
        assert!(list > 40.0, "the list keeps a share: {list}");
    }
}

/// Rule 1406: 40 % (2 of 5 agents) lights 8 neutral ticks, 62 % 12; 84 % lights 16 in the warn tone.
#[test]
fn the_ticks_light_in_5_percent_steps_and_turn_warn_at_80() {
    for s in [1.0_f32, 1.5, 2.25] {
        let h = side(s, 3, &three_bars());
        let f = h.render();
        // The span: card x 8, padding 10, label 46 and 6 gap; value 32 and 6 gap.
        let x0 = 8.0 + 10.0 + 52.0;
        let w = 204.0 - 20.0 - 52.0 - 38.0;
        let pitch = (w + 2.0) / 20.0;
        let mid = |k: f32| h.phys(x0 + k * pitch + (pitch - 2.0) / 2.0);
        let y_of = |row: f32| h.phys(h.comp.get_quick_y() + 10.0 + row * 28.0 + 10.0);
        let at = |k: f32, row: f32| f.px(mid(k), y_of(row));
        // One order everywhere (rule 1462): 5-hour, Weekly, then Agents, whatever the ticks' order. Agents' 40 %
        // lights 8.
        assert!(
            Frame::near(at(7.0, 2.0), SOFT, 8),
            "scale {s}: tick 8 of 40 % {:?}",
            at(7.0, 2.0)
        );
        assert!(
            !Frame::near(at(8.0, 2.0), SOFT, 40),
            "scale {s}: tick 9 of 40 % is unlit"
        );
        assert!(
            Frame::near(at(11.0, 0.0), SOFT, 8),
            "scale {s}: tick 12 of 62 % {:?}",
            at(11.0, 0.0)
        );
        assert!(
            !Frame::near(at(12.0, 0.0), SOFT, 40),
            "scale {s}: tick 13 of 62 % is unlit"
        );
        assert!(
            Frame::near(at(15.0, 1.0), WARN, 8),
            "scale {s}: tick 16 of 84 % {:?}",
            at(15.0, 1.0)
        );
        assert!(
            !Frame::near(at(16.0, 1.0), WARN, 40),
            "scale {s}: tick 17 of 84 % is unlit"
        );
    }
}

/// Rule 1414: each section in its own style, a hairline between them: usage Bars above Performance Dials, then the
/// other way round.
#[test]
fn each_section_draws_in_its_own_style_with_a_rule_between() {
    let list = qi::in_force(&default_sections(), &all_caps());
    let h = side(1.0, 1, &list);
    let f = h.render();
    let top = h.comp.get_quick_y();
    // Weekly's ticks (Bars, 84 %: warn) on the first row; a dial's track under the rule (the CPU dial's left end).
    let tick = f.px(h.phys(8.0 + 10.0 + 52.0 + 1.0), h.phys(top + 10.0 + 10.0));
    assert!(Frame::near(tick, WARN, 8), "Weekly's first tick {tick:?}");
    let rule_y = top + 77.0 - 9.0 - 1.0;
    let ground = f.px(h.phys(60.0), h.phys(rule_y - 3.0));
    let rule = f.px(h.phys(60.0), h.phys(rule_y));
    assert_ne!(rule, ground, "the rule between the sections");
    // Performance first, in Bars; usage under it in Dials: the first row's label is CPU's, in Bars.
    let mut rev = list.clone();
    rev.reverse();
    rev[0].style = SectionStyle::Bars;
    rev[1].style = SectionStyle::Dials;
    rev[1].on.push("ai.five_hour".into());
    let (rows, _) = card(&rev);
    assert_eq!(rows[0].id.as_str(), "pc.cpu");
    assert_eq!((rows[0].style, rows[0].col), (0, -1));
    let usage: Vec<(i32, i32)> = rows
        .iter()
        .filter(|r| r.id.starts_with("ai."))
        .map(|r| (r.style, r.col))
        .collect();
    assert_eq!(usage, vec![(1, 0), (1, 1), (1, 2)]);
}

/// Rule 1420: a tab row cut by the list's foot (here the card) fades out as it scrolls under, by its opacity: the row
/// the edge cuts is drawn fainter than a row that fits, against the ground between rows.
#[test]
fn a_row_cut_by_the_card_fades_out() {
    for s in SCALES {
        // A card with two dial rows (the defaults and CPU temp) leaves the list a whole number of rows tall, so the
        // list is scrolled part way: the edge then cuts a row.
        let h = side(s, 12, &with_cpu_temp());
        h.wheel(110.0, 120.0, 0.0, -20.0);
        h.advance(600);
        let f = h.render();
        let list_h = h.comp.get_list_h();
        let bottom = h.comp.get_quick_y() - 4.0;
        let top = bottom - list_h;
        let pitch = 46.0 + 4.0;
        // Row 0's top, above the list's top once scrolled.
        let first = top + h.comp.get_list_scroll();
        let cut = ((bottom - first) / pitch).floor();
        let row_top = first + cut * pitch;
        let shows = bottom - row_top;
        assert!(
            shows > 2.0 && shows < 44.0,
            "scale {s}: the edge cuts row {cut} ({shows} px of it show)"
        );
        let x = h.phys(120.0);
        let at = |y: f32| f.px(x, h.phys(y));
        // The ground between the cut row and the whole row above it.
        let ground = at(row_top - 2.0);
        let gap = |c: [u8; 4]| {
            (0..3)
                .map(|i| (i32::from(c[i]) - i32::from(ground[i])).abs())
                .sum::<i32>()
        };
        let full = gap(at(row_top - pitch + shows / 2.0));
        let faded = gap(at(row_top + shows / 2.0));
        assert!(full > 0, "scale {s}: a row shows against the ground");
        assert!(
            faded < full,
            "scale {s}: the cut row is fainter ({faded} against {full})"
        );
    }
}

/// Rule 1405: a click, Enter and Space each ask once; the card has no button of its own.
#[test]
fn a_click_enter_or_space_on_the_card_asks_for_the_popover() {
    let h = side(1.0, 3, &three_bars());
    let n = Rc::new(RefCell::new(0));
    let k = Rc::clone(&n);
    h.comp.on_quick_clicked(move || *k.borrow_mut() += 1);
    let (x, y) = (110.0, h.comp.get_quick_y() + 30.0);
    h.click(x, y);
    assert_eq!(*n.borrow(), 1);
    h.comp.invoke_focus_quick();
    h.advance(0);
    assert!(h.comp.get_quick_has_focus());
    h.key_text(&char::from(Key::Return).to_string());
    h.key_text(" ");
    assert_eq!(*n.borrow(), 3);
}

/// Rule 1415 (keyboard-only focus ring): a click on the card focuses it but draws no accent ring; focus from the
/// keyboard (Tab) draws it.
#[test]
fn only_keyboard_focus_draws_the_ring() {
    for s in [1.0_f32, 1.5] {
        let h = side(s, 1, &three_bars());
        let ring_at = |f: &Frame| {
            // The card's left edge, halfway down.
            let y = h.phys(h.comp.get_quick_y() + h.comp.get_quick_h() / 2.0);
            Frame::near(f.px(h.phys(8.0), y), ACCENT, 60)
                || Frame::near(f.px(h.phys(8.0) + 1, y), ACCENT, 60)
        };
        h.click(110.0, h.comp.get_quick_y() + 30.0);
        h.advance(0);
        assert!(
            h.comp.get_quick_has_focus(),
            "scale {s}: the click focused the card"
        );
        assert!(!h.comp.get_quick_ring(), "scale {s}: no ring on a click");
        assert!(!ring_at(&h.render()), "scale {s}: no accent drawn");
        // Tab around until the card has the focus again, from the keyboard this time.
        h.comp.invoke_focus_quick();
        h.advance(0);
        let tab = char::from(Key::Tab).to_string();
        let mut reached = false;
        for _ in 0..12 {
            h.key_text(&tab);
            h.advance(0);
            if h.comp.get_quick_has_focus() {
                reached = true;
                break;
            }
        }
        assert!(reached, "scale {s}: Tab reaches the card");
        assert!(h.comp.get_quick_ring(), "scale {s}: the ring on Tab");
        assert!(ring_at(&h.render()), "scale {s}: the accent is drawn");
        // A press on it takes the ring away again.
        h.click(110.0, h.comp.get_quick_y() + 30.0);
        h.advance(0);
        assert!(
            !h.comp.get_quick_ring(),
            "scale {s}: a press clears the ring"
        );
    }
}

/// A narrow sidebar (150 px) draws the ticks as one bar and the dials smaller; nothing overflows the card.
#[test]
fn a_narrow_sidebar_keeps_the_card_inside() {
    for list in [three_bars(), qi::in_force(&default_sections(), &all_caps())] {
        let h = side(1.0, 3, &list);
        h.comp.set_side_width(150.0);
        h.advance(0);
        assert!(near(h.comp.get_quick_w(), 134.0, 0.5));
        let f = h.render();
        // Nothing of the card is drawn past its right edge (css 142) into the panel's margin.
        let panel = f.px(h.phys(146.0), h.phys(h.comp.get_quick_y() + 20.0));
        for y in [20.0, 40.0, 80.0] {
            let p = f.px(h.phys(146.0), h.phys(h.comp.get_quick_y() + y));
            assert_eq!(p, panel, "drawn past the card at y {y}");
        }
    }
}

// ---- the popover ----

struct Pop {
    h: Harness<QuickViewPopoverPreview>,
    said: Rc<RefCell<Vec<String>>>,
}

/// The popover's rows for `list`, with a drag's offsets when one is given (its frozen slots from the rows).
fn pick_models(
    list: &[QuickSection],
    drag: Option<(&str, bool, f32)>,
) -> (Vec<QuickPick>, f32, Option<(f32, f32, f32)>) {
    pick_models_caps(list, drag, &all_caps())
}

/// [`pick_models`] on a PC with these sources.
fn pick_models_caps(
    list: &[QuickSection],
    drag: Option<(&str, bool, f32)>,
    caps: &Caps,
) -> (Vec<QuickPick>, f32, Option<(f32, f32, f32)>) {
    let (picks, list_h) = qi::picks(list, caps, &facts(), &qi::local_fields);
    let mut shift = vec![(0.0, false); picks.len()];
    let mut lift = None;
    if let Some((id, section, dy)) = drag {
        if section {
            let heads: Vec<usize> = picks
                .iter()
                .enumerate()
                .filter(|(_, p)| p.item.is_none())
                .map(|(i, _)| i)
                .collect();
            let slots: Vec<Slot> = heads
                .iter()
                .enumerate()
                .map(|(k, &i)| {
                    let end = heads
                        .get(k + 1)
                        .map_or(list_h, |&n| picks[n].y - qi::SECTION_SPACE);
                    Slot {
                        top: picks[i].y,
                        h: end - picks[i].y,
                    }
                })
                .collect();
            let from = picks
                .iter()
                .find(|p| p.item.is_none() && p.sec_id == id)
                .unwrap()
                .sec;
            let mut d = Drag::new(slots.clone(), qi::SECTION_SPACE, from).unwrap();
            d.follow(dy);
            for (i, p) in picks.iter().enumerate() {
                shift[i] = if p.sec == from {
                    (0.0, true)
                } else {
                    (d.shift(p.sec), false)
                };
            }
            lift = Some((slots[from].top, slots[from].h, d.dy));
        } else {
            let me = picks.iter().find(|p| p.id() == id).unwrap();
            let mine: Vec<usize> = picks
                .iter()
                .enumerate()
                .filter(|(_, p)| p.item.is_some() && p.sec_id == me.sec_id)
                .map(|(i, _)| i)
                .collect();
            let slots: Vec<Slot> = mine
                .iter()
                .map(|&i| Slot {
                    top: picks[i].y,
                    h: picks[i].h,
                })
                .collect();
            let from = mine.iter().position(|&i| picks[i].id() == id).unwrap();
            let mut d = Drag::new(slots.clone(), 0.0, from).unwrap();
            d.follow(dy);
            for (k, &i) in mine.iter().enumerate() {
                shift[i] = if k == from {
                    (0.0, true)
                } else {
                    (d.shift(k), false)
                };
            }
            lift = Some((slots[from].top, slots[from].h, d.dy));
        }
    }
    let models = picks
        .iter()
        .zip(shift)
        .map(|(p, (s, l))| pick_model(p, s, l))
        .collect();
    (models, list_h, lift)
}

/// The popover with its foot as the window would set it for this account note and limits.
fn pop_with(
    scale: f32,
    list: &[QuickSection],
    limits: bool,
    account: AccountNote,
    drag: Option<(&str, bool, f32)>,
) -> Pop {
    pop_with_caps(scale, list, limits, account, drag, &all_caps())
}

/// [`pop_with`] on a PC with these sources.
fn pop_with_caps(
    scale: f32,
    list: &[QuickSection],
    limits: bool,
    account: AccountNote,
    drag: Option<(&str, bool, f32)>,
    caps: &Caps,
) -> Pop {
    let (models, list_h, lift) = pick_models_caps(list, drag, caps);
    let limits_at = limits.then_some(NOW - 180);
    let ticked = qi::shown_ids(list, caps)
        .iter()
        .any(|id| matches!(*id, "ai.five_hour" | "ai.weekly"));
    let foot = qi::foot(limits_at, account, ticked, &qi::local_fields);
    let h = Harness::new(scale, 760, 760, move || {
        let c = QuickViewPopoverPreview::new().expect("the preview builds");
        c.set_picks(ModelRc::new(VecModel::from(models)));
        c.set_list_h(list_h);
        c.set_missing(foot.missing.as_str().into());
        c.set_problem(foot.problem.as_str().into());
        c.set_link(foot.link);
        if let Some((y, hh, dy)) = lift {
            c.set_phase(1);
            c.set_lift_y(y);
            c.set_lift_h(hh);
            c.set_drag_dy(dy);
        }
        c
    });
    let said = Rc::new(RefCell::new(Vec::new()));
    let s = Rc::clone(&said);
    h.comp
        .on_dismissed(move || s.borrow_mut().push("dismissed".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_ai_picked(move |id| s.borrow_mut().push(format!("ai {id}")));
    let s = Rc::clone(&said);
    h.comp
        .on_toggle(move |id| s.borrow_mut().push(format!("toggle {id}")));
    let s = Rc::clone(&said);
    h.comp
        .on_style_picked(move |id, k| s.borrow_mut().push(format!("style {id} {k}")));
    let s = Rc::clone(&said);
    h.comp
        .on_key_move(move |id, d, sec| s.borrow_mut().push(format!("key {id} {d} {sec}")));
    let s = Rc::clone(&said);
    h.comp
        .on_drag_start(move |id, k| s.borrow_mut().push(format!("start {id} {k}")));
    let s = Rc::clone(&said);
    h.comp
        .on_drag_move(move |dy| s.borrow_mut().push(format!("move {}", dy.round())));
    let s = Rc::clone(&said);
    h.comp
        .on_drag_end(move || s.borrow_mut().push("end".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_link_clicked(move || s.borrow_mut().push("link".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_offer_clicked(move || s.borrow_mut().push("offer".into()));
    h.comp.invoke_focus_list();
    h.advance(0);
    Pop { h, said }
}

fn defaults() -> Vec<QuickSection> {
    qi::in_force(&default_sections(), &all_caps())
}

/// The defaults with CPU temp ticked too: a second dial row.
fn with_cpu_temp() -> Vec<QuickSection> {
    let mut l = defaults();
    l[1].on.push("pc.cpu_temp".into());
    l
}

/// The defaults with a Performance section that ends at RAM, so the popover still fits the 760 px preview with its
/// tallest foot, or with every account's limits.
fn short() -> Vec<QuickSection> {
    let mut l = defaults();
    l[1].items.retain(|id| id == "pc.cpu" || id == "pc.ram");
    l[1].on.retain(|id| id == "pc.cpu" || id == "pc.ram");
    l
}

fn pop(scale: f32) -> Pop {
    pop_with(scale, &defaults(), true, AccountNote::Fine, None)
}

impl Pop {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.borrow_mut())
    }

    /// A row's middle in the window.
    fn row_mid(&self, id: &str) -> (f32, f32) {
        let picks = self.h.comp.get_picks();
        let p = (0..slint::Model::row_count(&picks))
            .filter_map(|i| slint::Model::row_data(&picks, i))
            .find(|p| p.id == id)
            .unwrap();
        (
            self.h.comp.get_card_x() + 12.0,
            self.h.comp.get_list_y() + p.y + p.h / 2.0,
        )
    }
}

/// Rule 1405: the popover's foot is on the card's, right of the sidebar, 456 wide.
#[test]
fn the_popover_opens_right_of_the_sidebar_on_the_cards_foot() {
    for s in SCALES {
        let p = pop(s);
        let c = &p.h.comp;
        assert!(near(c.get_card_x(), 234.0, 0.5), "scale {s}");
        assert!(near(c.get_card_w(), 456.0, 0.5));
        assert!(
            near(c.get_card_y() + c.get_card_h(), 720.0, 1.0),
            "scale {s}"
        );
    }
}

#[test]
fn escape_and_a_press_outside_close_the_popover() {
    let p = pop(1.0);
    p.h.key_text(&char::from(Key::Escape).to_string());
    assert_eq!(p.take(), vec!["dismissed"]);
    p.h.comp.invoke_focus_list();
    p.h.press(50.0, 50.0, PointerEventButton::Left);
    p.h.release(50.0, 50.0, PointerEventButton::Left);
    assert_eq!(p.take(), vec!["dismissed"]);
    // A press inside the card is the card's.
    let c = &p.h.comp;
    p.h.click(c.get_card_x() + 20.0, c.get_card_y() + 24.0);
    assert!(p.take().is_empty());
}

/// Up and Down walk the items (the headings are passed over), Space ticks; Alt+Up and Alt+Down ask to move the item,
/// Alt+Shift its section.
#[test]
fn the_keys_walk_the_items_tick_and_move() {
    let p = pop(1.0);
    let down = char::from(Key::DownArrow).to_string();
    let up = char::from(Key::UpArrow).to_string();
    p.h.key_text(&down);
    assert_eq!(p.h.comp.get_hi(), 1, "the first item, past the heading");
    p.h.key_text(" ");
    assert_eq!(p.take(), vec!["toggle ai.weekly"]);
    p.h.key_alt(&down);
    assert_eq!(p.take(), vec!["key ai.weekly 1 false"]);
    for _ in 0..6 {
        p.h.key_text(&down);
    }
    assert_eq!(p.h.comp.get_hi(), 8, "over the Performance heading to CPU");
    p.h.key_text(&up);
    assert_eq!(p.h.comp.get_hi(), 6, "back over it to Agents working");
    let alt_shift_up = || {
        let alt = SharedString::from(char::from(Key::Alt));
        let shift = SharedString::from(char::from(Key::Shift));
        let w = p.h.comp.window();
        w.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: alt.clone() });
        w.dispatch_event(slint::platform::WindowEvent::KeyPressed {
            text: shift.clone(),
        });
        p.h.key_text(&up);
        w.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: shift });
        w.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: alt });
    };
    alt_shift_up();
    assert_eq!(p.take(), vec!["key ai.agents -1 true"]);
    for _ in 0..30 {
        p.h.key_text(&down);
    }
    let last = slint::Model::row_count(&p.h.comp.get_picks()) as i32 - 1;
    assert_eq!(
        p.h.comp.get_hi(),
        last,
        "down past the end stays on the last item"
    );
}

/// A press on an item ticks it; Bars | Dials on a heading picks that section's style.
#[test]
fn a_press_on_a_row_ticks_it_and_each_heading_picks_its_style() {
    let p = pop(1.0);
    let (x, y) = p.row_mid("ai.agents");
    p.h.click(x + 120.0, y);
    assert_eq!(p.take(), vec!["toggle ai.agents"]);
    // Dials on the usage heading, Bars on Performance's: the right half of each switch.
    let right = p.h.comp.get_card_x() + p.h.comp.get_card_w() - 12.0;
    let (_, uy) = p.row_mid(USAGE);
    p.h.click(right - 2.0 - 23.0, uy);
    let (_, py) = p.row_mid(PERF);
    p.h.click(right - 2.0 - 48.0 - 23.0, py);
    assert_eq!(
        p.take(),
        vec![format!("style {USAGE} 1"), format!("style {PERF} 0")]
    );
}

/// A grip drag reports its start (the row and its kind), each move from the press, and its release; a heading's grip
/// drags its section.
#[test]
fn a_grip_drag_reports_start_moves_and_release() {
    let p = pop(1.0);
    let (x, y) = p.row_mid("ai.weekly");
    p.h.drag((x + 3.0, y), (x + 3.0, y + 45.0), 3);
    assert_eq!(
        p.take(),
        vec!["start ai.weekly 1", "move 15", "move 30", "move 45", "end"]
    );
    let (x, y) = p.row_mid(USAGE);
    p.h.drag((x + 3.0, y), (x + 3.0, y + 200.0), 2);
    assert_eq!(
        p.take(),
        vec![
            format!("start {USAGE} 0"),
            "move 100".into(),
            "move 200".into(),
            "end".into()
        ]
    );
    // A plain click on a grip is no drag.
    p.h.click(x + 3.0, y);
    assert!(p.take().is_empty());
}

/// Rule 1412: mid-drag the lifted row follows the drag's offset and the others are moved aside (drawn there).
#[test]
fn mid_drag_the_rows_are_drawn_moved_aside() {
    // Weekly dragged 40 px down: past Fable's midpoint and its dead zone, so Fable moves up one row.
    let p = pop_with(
        1.0,
        &defaults(),
        true,
        AccountNote::Fine,
        Some(("ai.weekly", false, 40.0)),
    );
    p.h.advance(400);
    let picks = p.h.comp.get_picks();
    let get = |id: &str| {
        (0..slint::Model::row_count(&picks))
            .filter_map(|i| slint::Model::row_data(&picks, i))
            .find(|p| p.id == id)
            .unwrap()
    };
    assert!(get("ai.weekly").lifted);
    assert_eq!(get("ai.models").shift, -qi::PICK_H);
    assert_eq!(get("ai.five_hour").shift, 0.0);
    assert_eq!(get("ai.agents").shift, 0.0);
    // Fable's name is drawn a row higher: in Weekly's old place.
    let f = p.h.render();
    let x = p.h.phys(p.h.comp.get_card_x() + 12.0 + 40.0);
    let at = |y: f32| {
        f.count_where(
            x,
            p.h.phys(p.h.comp.get_list_y() + y),
            x + 60,
            p.h.phys(p.h.comp.get_list_y() + y + qi::PICK_H),
            |q| u32::from(q[0]) > 150,
        )
    };
    let fable_slot = get("ai.models").y;
    assert!(at(fable_slot - qi::PICK_H) > 0, "Fable's text moved up");
}

/// Rule 1412 (no jump): at the commit the rows take their new places and the offsets go to none in one frame with no
/// easing, so the frame right after the commit is the frame of the committed list drawn fresh. The rows are changed in
/// place (`set_row_data`), as the glue does, so any easing still running would show.
#[test]
fn the_commit_draws_the_new_order_with_no_jump() {
    for s in [1.0_f32, 1.5] {
        let list = defaults();
        let (models, list_h, lift) = pick_models(&list, Some(("ai.weekly", false, 40.0)));
        let model = Rc::new(VecModel::from(models));
        let m = Rc::clone(&model);
        let h = Harness::new(s, 760, 760, move || {
            let c = QuickViewPopoverPreview::new().expect("the preview builds");
            c.set_picks(ModelRc::from(m));
            c.set_list_h(list_h);
            let (y, hh, dy) = lift.unwrap();
            c.set_phase(1);
            c.set_lift_y(y);
            c.set_lift_h(hh);
            c.set_drag_dy(dy);
            c
        });
        // Every frame is drawn, as on screen: an easing starts only from a value that was drawn.
        h.advance(16);
        h.render();
        h.advance(400);
        h.render();
        // The release: the glide to the slot (Weekly one row down), to its end.
        h.comp.set_phase(2);
        h.comp.set_drag_dy(qi::PICK_H);
        h.advance(16);
        h.render();
        h.advance(400);
        h.render();
        // The commit, in one go: the new order, no offsets, no drag.
        let done =
            qi::reorder_items(&list, USAGE, &["ai.five_hour", "ai.weekly", "ai.agents"]).unwrap();
        let (fresh, _, _) = pick_models(&done, None);
        for (i, r) in fresh.iter().enumerate() {
            slint::Model::set_row_data(&*model, i, r.clone());
        }
        h.comp.set_phase(0);
        h.comp.set_drag_dy(0.0);
        h.advance(0);
        let after = h.render();
        let again = pop_with(s, &done, true, AccountNote::Fine, None);
        again.h.comp.set_hi(-1);
        again.h.advance(0);
        let want = again.h.render();
        let mut bad = 0;
        for y in (0..h.phys(760.0)).step_by(2) {
            for x in (0..h.phys(760.0)).step_by(2) {
                if !Frame::near(after.px(x, y), want.px(x, y), 6) {
                    bad += 1;
                }
            }
        }
        assert_eq!(
            bad, 0,
            "scale {s}: the frame after the commit is the committed list's"
        );
    }
}

/// Rule 1416: the foot shows only when something is wrong or missing, and grows a line for each.
#[test]
fn the_foot_shows_only_on_a_problem_or_no_reading() {
    let h = |limits, account| {
        pop_with(1.0, &short(), limits, account, None)
            .h
            .comp
            .get_card_h()
    };
    let fine = h(true, AccountNote::Fine);
    let base = 12.0 + 24.0 + 8.0 + 12.0;
    let (_, list_h, _) = pick_models(&short(), None);
    assert!(near(fine, base + list_h, 1.0), "{fine}");
    let busy = h(true, AccountNote::Failed(Failure::Busy, NOW + 600));
    assert!(
        near(busy - fine, 10.0 + 1.0 + 10.0 + 16.0, 1.0),
        "{fine} {busy}"
    );
    let none = h(false, AccountNote::Asking);
    assert!(
        near(none - fine, 21.0 + 16.0 + 4.0 + 16.0, 1.0),
        "missing and the setup link: {none}"
    );
    // No limit ticked: no foot even with no reading.
    let no_limits = sections(
        &["ai.agents"],
        SectionStyle::Bars,
        &["pc.cpu"],
        SectionStyle::Dials,
    );
    let a = pop_with(1.0, &no_limits, false, AccountNote::Asking, None)
        .h
        .comp
        .get_card_h();
    let (_, lh, _) = pick_models(&no_limits, None);
    assert!(near(a, base + lh, 1.0));
}

/// Rule 1416: with no reading the foot offers the setup link; a press asks for it.
#[test]
fn the_foot_link_asks_for_the_setup_page() {
    for s in SCALES {
        let p = pop_with(s, &defaults(), false, AccountNote::Asking, None);
        let c = &p.h.comp;
        let foot_y = c.get_card_y() + c.get_card_h() - 12.0 - 8.0;
        let right = c.get_card_x() + c.get_card_w() - 12.0;
        p.h.click(right - 30.0, foot_y);
        assert_eq!(p.take(), vec!["link"], "scale {s}");
    }
}

/// Rule 1485: with no CPU temp source on a supported PC the foot offers the helper: one more line with "Install
/// helper" at its right, which asks for the sheet. While it installs the line stays and the button goes.
#[test]
fn the_foot_offers_the_cpu_temperature_helper() {
    for s in SCALES {
        let p = pop(s);
        let c = &p.h.comp;
        let fine = c.get_card_h();
        c.set_offer(crate::temp_helper::OFFER_LINE.into());
        c.set_offer_button(true);
        p.h.advance(0);
        let with = c.get_card_h();
        assert!(
            near(with - fine, 10.0 + 1.0 + 10.0 + 16.0, 1.0),
            "scale {s}: {fine} {with}"
        );
        let foot_y = c.get_card_y() + c.get_card_h() - 12.0 - 8.0;
        let right = c.get_card_x() + c.get_card_w() - 12.0;
        p.h.click(right - 30.0, foot_y);
        assert_eq!(p.take(), vec!["offer"], "scale {s}");
        // The line itself is not a button.
        p.h.click(c.get_card_x() + 40.0, foot_y);
        assert!(p.take().is_empty(), "scale {s}");
        c.set_offer_button(false);
        p.h.advance(0);
        p.h.click(right - 30.0, foot_y);
        assert!(
            p.take().is_empty(),
            "scale {s}: no button while it installs"
        );
        assert!(near(c.get_card_h(), with, 0.5));
    }
}

// ---- every account's limits over the popover's list ----

/// The popover over the short list with these accounts' limits; the block's height too.
fn pop_of_accounts(scale: f32, all: &[Who]) -> (Pop, f32) {
    let p = pop_with(scale, &short(), true, AccountNote::Fine, None);
    let (lines, height) = account_limits::lines(all, NOW, &qi::local_fields);
    let lines: Vec<crate::QuickLimitLine> = lines.iter().map(limit_line).collect();
    p.h.comp.set_accounts(ModelRc::new(VecModel::from(lines)));
    p.h.comp.set_accounts_h(height);
    p.h.advance(0);
    (p, height)
}

/// An account read `ago` seconds ago: `five` percent of its 5-hour limit, `week` of its weekly one.
fn who(name: &str, five: f32, week: f32, ago: i64) -> Who {
    let limit = |w, name, used, left| NamedLimit {
        read_at: Some(NOW - ago),
        ..NamedLimit::pct(None, w, name, used, Some(NOW + left))
    };
    Who {
        name: name.into(),
        in_use: false,
        same_login: false,
        signed_out: false,
        used: vec![
            limit(Window::FiveHour, "5-hour", five, 7_800),
            limit(Window::Weekly, "Weekly", week, 3 * 86_400),
        ],
        at: Some(NOW - ago),
        failed: None,
        ai: crate::usage_feed::AgentKind::Claude,
    }
}

fn who_in_use() -> Who {
    Who {
        in_use: true,
        ..who("name@example.com", 62.0, 20.0, 0)
    }
}

/// The block stands over the list and moves it down by its height; a press on it does nothing; a grip under it still
/// drags its row.
#[test]
fn the_accounts_block_moves_the_list_down_and_a_drag_still_works() {
    for s in SCALES {
        let plain = pop_with(s, &short(), true, AccountNote::Fine, None);
        let c = &plain.h.comp;
        let (h0, y0) = (c.get_card_h(), c.get_list_y() - c.get_card_y());
        let all = [who_in_use(), who("work@company.com", 5.0, 12.0, 0)];
        let (p, height) = pop_of_accounts(s, &all);
        let c = &p.h.comp;
        assert!(height > 100.0, "two accounts have rows: {height}");
        assert!(near(c.get_card_h(), h0 + height, 1.0), "scale {s}");
        assert!(
            near(c.get_list_y() - c.get_card_y(), y0 + height, 1.0),
            "scale {s}"
        );
        // Its title and each of its lines are drawn.
        let f = p.h.render();
        let (x, top) = (c.get_card_x() + 12.0, c.get_list_y() - height);
        let ground = f.px(p.h.phys(x + 4.0), p.h.phys(top + 14.0));
        let lines = c.get_accounts();
        let rows = (0..slint::Model::row_count(&lines))
            .filter_map(|i| slint::Model::row_data(&lines, i))
            .map(|l| (l.y, l.h));
        for (y, h) in [(0.0, account_limits::ACC_TITLE_H)].into_iter().chain(rows) {
            let ink = f.count_where(
                p.h.phys(x + 14.0),
                p.h.phys(top + y + 3.0),
                p.h.phys(x + 60.0),
                p.h.phys(top + y + h - 3.0),
                |q| !Frame::near(q, ground, 40),
            );
            assert!(ink > 0, "scale {s}: nothing drawn at {y}");
        }
        // The title, a head and a limit.
        for y in [14.0, 42.0, 66.0] {
            p.h.click(x + 80.0, top + y);
        }
        assert!(p.take().is_empty(), "scale {s}: the block has no press");
        let (gx, gy) = p.row_mid("ai.weekly");
        p.h.drag((gx + 3.0, gy), (gx + 3.0, gy + 45.0), 3);
        assert_eq!(
            p.take(),
            vec!["start ai.weekly 1", "move 15", "move 30", "move 45", "end"],
            "scale {s}"
        );
    }
}

/// A line of the block in a picture: its px rows, and the inked columns.
fn line_ink(p: &Pop, f: &Frame, height: f32, i: usize) -> ((u32, u32), (u32, u32)) {
    let c = &p.h.comp;
    let l = slint::Model::row_data(&c.get_accounts(), i).expect("the line");
    let (x, y) = (c.get_card_x() + 12.0, c.get_list_y() - height + l.y);
    let (y0, y1) = (p.h.phys(y + 3.0), p.h.phys(y + l.h - 3.0));
    let ground = f.px(p.h.phys(x + 4.0), p.h.phys(y + l.h / 2.0));
    let right = p.h.phys(c.get_card_x() + c.get_card_w() - 8.0);
    let (a, _, b, _) = f
        .bbox_where(p.h.phys(x + 8.0), y0, right, y1, |q| {
            !Frame::near(q, ground, 40)
        })
        .expect("the line is drawn");
    ((y0, y1), (a, b + 1))
}

/// A long email gives way to its account's state: the longest state is drawn whole, 8 px clear of the cut name.
#[test]
fn a_long_email_is_cut_before_its_state() {
    let failed = |name: &str| Who {
        in_use: true,
        failed: Some(Unread {
            failure: Failure::Expired,
            gone: false,
        }),
        ..who(name, 62.0, 20.0, 7_800)
    };
    let other = who("work@company.com", 5.0, 12.0, 0);
    for s in SCALES {
        let (alone, h) = pop_of_accounts(s, &[failed(""), other.clone()]);
        let alone_f = alone.h.render();
        let ((y0, y1), (l, r)) = line_ink(&alone, &alone_f, h, 0);
        let (both, h) = pop_of_accounts(s, &[failed(LONG_EMAIL), other.clone()]);
        let both_f = both.h.render();
        let same = (y0..y1).all(|y| (l..r).all(|x| both_f.px(x, y) == alone_f.px(x, y)));
        assert!(same, "scale {s}: the state is cut");
        let (_, (name_l, _)) = line_ink(&both, &both_f, h, 0);
        assert!(name_l < l, "scale {s}: no name");
        let gap = both.h.phys(7.0);
        let ground = both_f.px(l - gap, y0);
        let clear =
            (y0..y1).all(|y| (l - gap..l).all(|x| Frame::near(both_f.px(x, y), ground, 40)));
        assert!(clear, "scale {s}: the name runs into the state");
    }
}

/// A fresh limit at 84 % has the warning colour; the same one from an old reading is dim.
#[test]
fn an_old_reading_has_no_warning_colour() {
    let warm = |ago: i64| {
        let mut w = who("work@company.com", 5.0, 84.0, ago);
        w.in_use = true;
        let (p, h) = pop_of_accounts(1.0, &[w, who("side@example.com", 1.0, 1.0, 0)]);
        let f = p.h.render();
        // The head, the 5-hour limit, the weekly one.
        let ((y0, y1), (l, r)) = line_ink(&p, &f, h, 2);
        f.count_where(l, y0, r, y1, |q| q[0] > q[2].saturating_add(70))
    };
    assert!(warm(0) > 0);
    assert_eq!(warm(3_600), 0);
}

/// The keys keep the highlighted row in view when the popover is taller than the window allows, and Up at the first
/// item shows the block over it again.
#[test]
fn the_highlighted_row_stays_in_view_when_the_list_scrolls() {
    const BLOCK: f32 = 500.0;
    let p = pop(1.0);
    let c = &p.h.comp;
    c.set_accounts_h(BLOCK);
    p.h.advance(0);
    let (_, list_h, _) = pick_models(&defaults(), None);
    let (top, foot) = (
        c.get_card_y() + 12.0 + 24.0 + 8.0,
        c.get_card_y() + c.get_card_h() - 12.0,
    );
    assert!(BLOCK + list_h > foot - top + 100.0, "it scrolls");
    assert!(near(c.get_list_y(), top + BLOCK, 1.0), "at its top");
    let in_view = |what: &str| {
        let row = slint::Model::row_data(&c.get_picks(), c.get_hi() as usize).unwrap();
        let y = c.get_list_y() + row.y;
        assert!(
            y >= top - 0.5 && y + row.h <= foot + 0.5,
            "{what}: {} at {y} of {top} to {foot}",
            row.id
        );
    };
    let down = char::from(Key::DownArrow).to_string();
    let up = char::from(Key::UpArrow).to_string();
    for _ in 0..30 {
        p.h.key_text(&down);
        p.h.advance(16);
        in_view("down");
    }
    assert!(c.get_list_y() < top + BLOCK - 50.0, "it scrolled");
    for _ in 0..30 {
        p.h.key_text(&up);
        p.h.advance(16);
        in_view("up");
    }
    assert_eq!(c.get_hi(), 1);
    assert!(near(c.get_list_y(), top + BLOCK, 1.0), "the block is back");
}

// ---- the window: a second click on the card closes the popover ----

#[test]
fn a_second_press_on_the_card_closes_the_popover_and_does_not_open_it_again() {
    let h = Harness::new(1.0, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    let c = &h.comp;
    c.set_has_tabs(true);
    c.set_tab_rows(ModelRc::new(VecModel::from(tab_rows(2))));
    let (rows, ch) = card(&three_bars());
    c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
    c.set_quick_content_h(ch);
    c.set_quick_shown(true);
    h.advance(0);
    assert!(c.get_quick_visible());
    let said = Rc::new(RefCell::new(Vec::<&str>::new()));
    let s = Rc::clone(&said);
    c.on_quick_clicked(move || s.borrow_mut().push("clicked"));
    let s = Rc::clone(&said);
    c.on_quick_dismissed(move || s.borrow_mut().push("dismissed"));
    let (x, y) = (
        c.get_quick_card_x() + 40.0,
        c.get_quick_card_y() + c.get_quick_card_h() / 2.0,
    );
    h.click(x, y);
    assert_eq!(*said.borrow(), vec!["clicked"]);
    c.set_quick_open(true);
    h.advance(0);
    assert!(c.get_quick_popover_open());
    assert!(c.get_overlay_open(), "the popover joins overlay-open");
    assert!(near(
        c.get_quick_pop_y() + c.get_quick_pop_h(),
        c.get_quick_card_y() + c.get_quick_card_h(),
        1.0
    ));
    h.click(x, y);
    assert_eq!(*said.borrow(), vec!["clicked", "dismissed"]);
    // The last tab closes: the start screen has no sidebar, so no card and no popover.
    c.set_has_tabs(false);
    h.advance(0);
    assert!(!c.get_quick_visible() && !c.get_quick_popover_open());
    assert!(!c.get_overlay_open());
}

// ---- the AI strip (provider tabs, rule 1469) ----

/// The strip's three AIs (Claude, Codex, Antigravity, the one agent list's order and the logos'), the one at `sel`
/// selected.
fn three_ais(sel: usize) -> Vec<crate::QuickAi> {
    flare_agent::kinds::RESUMABLE_AGENTS
        .iter()
        .enumerate()
        .map(|(k, a)| crate::QuickAi {
            id: a.as_str().into(),
            name: a.display_name().into(),
            logo: k as i32,
            on: k == sel,
        })
        .collect()
}

/// The sidebar with the strip at the top of the usage section, as the glue sets it.
fn side_with_strip(ais: Vec<crate::QuickAi>) -> (Harness<TabSidebarPreview>, f32) {
    side_with_strip_at(1.0, &three_bars(), ais, facts())
}

/// The sidebar at this scale with these sections, these facts and the strip for these AIs; and the strip's top in the
/// card.
fn side_with_strip_at(
    scale: f32,
    list: &[QuickSection],
    ais: Vec<crate::QuickAi>,
    f: Facts,
) -> (Harness<TabSidebarPreview>, f32) {
    let f = Facts {
        strip: ais.len() > 1,
        ..f
    };
    let (models, h) = card_with(list, &f);
    let strip_y = models.iter().find(|r| r.kind == 4).map_or(0.0, |r| r.y);
    let sel = ais.iter().position(|a| a.on).map_or(-1, |k| k as i32);
    let hh = Harness::new(scale, 700, 500, move || {
        let c = TabSidebarPreview::new().expect("the preview builds");
        c.set_rows(ModelRc::new(VecModel::from(tab_rows(3))));
        c.set_quick_rows(ModelRc::new(VecModel::from(models)));
        c.set_quick_content_h(h);
        c.set_quick_shown(true);
        c.set_quick_label("Quick view".into());
        c.set_quick_ais(ModelRc::new(VecModel::from(ais)));
        c.set_quick_ai_sel(sel);
        c.set_quick_strip_y(strip_y);
        c
    });
    hh.advance(0);
    (hh, strip_y)
}

/// The facts as this AI's reading gives them: Claude's are `facts()`; Codex has a 5-hour, a Weekly and one model
/// limit; agy reports what is left, its Gemini group only (rule 1530).
fn facts_for(ai: crate::usage_feed::AgentKind) -> Facts {
    use crate::usage_feed::AgentKind;
    let mut f = facts();
    f.ai = ai;
    match ai {
        AgentKind::Claude => {}
        AgentKind::Codex => {
            f.usage = AiUsage {
                limits: vec![
                    NamedLimit::pct(None, Window::FiveHour, "5-hour", 12.0, Some(NOW + 3600)),
                    NamedLimit::pct(None, Window::Weekly, "Weekly", 41.0, Some(NOW + 4 * 86_400)),
                    NamedLimit {
                        group_name: "GPT-5.3-Codex-Spark".into(),
                        ..NamedLimit::pct(
                            Some("codex_bengalfox"),
                            Window::Weekly,
                            "Weekly",
                            8.0,
                            Some(NOW + 4 * 86_400),
                        )
                    },
                ],
                plan: Some("Plus".into()),
                credits: None,
                at: Some(NOW - 60),
            };
        }
        AgentKind::Agy => {
            // Only the Gemini group: its source drops every other (rule 1530).
            let lim = |w: Window, used: f32| NamedLimit {
                as_left: true,
                ..NamedLimit::pct(
                    None,
                    w,
                    if w == Window::FiveHour {
                        "5-hour"
                    } else {
                        "Weekly"
                    },
                    used,
                    Some(NOW + 2 * 3600),
                )
            };
            f.usage = AiUsage {
                limits: vec![lim(Window::FiveHour, 30.0), lim(Window::Weekly, 15.0)],
                plan: Some("Pro".into()),
                credits: Some("250 left".into()),
                at: Some(NOW - 60),
            };
        }
    }
    f
}

/// A logo's middle in the window: the strip is the card's width less 10 px each side, three cells sharing it.
fn logo_mid(h: &Harness<TabSidebarPreview>, strip_y: f32, k: usize) -> (f32, f32) {
    let c = &h.comp;
    let w = (c.get_quick_w() - 20.0 - 2.0 - 3.0 * 2.0) / 3.0;
    (
        c.get_quick_x() + 10.0 + 2.0 + k as f32 * (w + 2.0) + w / 2.0,
        c.get_quick_y() + strip_y + 11.0,
    )
}

/// Rule 1469: a press on a logo picks its AI and never opens the popover; a press on a row still does; Left and Right
/// on the strip move and pick.
#[test]
fn a_logo_press_picks_its_ai_and_never_opens_the_popover() {
    let (h, strip_y) = side_with_strip(three_ais(0));
    assert!(strip_y > 0.0, "the strip has its place");
    let picked = Rc::new(RefCell::new(Vec::<String>::new()));
    let p = Rc::clone(&picked);
    h.comp
        .on_quick_ai_picked(move |id| p.borrow_mut().push(id.to_string()));
    let n = Rc::new(RefCell::new(0));
    let k = Rc::clone(&n);
    h.comp.on_quick_clicked(move || *k.borrow_mut() += 1);
    let (x, y) = logo_mid(&h, strip_y, 1);
    h.click(x, y);
    assert_eq!(*picked.borrow(), vec!["codex"]);
    assert_eq!(*n.borrow(), 0, "the popover is not asked for");
    let (x, y) = logo_mid(&h, strip_y, 2);
    h.click(x, y);
    assert_eq!(picked.borrow().last().map(String::as_str), Some("agy"));
    // Rule 1590: a press on one logo let go on another picks neither, and the card under them gets nothing.
    let from = logo_mid(&h, strip_y, 1);
    let to = logo_mid(&h, strip_y, 2);
    h.move_to(from.0, from.1);
    h.press(from.0, from.1, PointerEventButton::Left);
    h.move_to(to.0, to.1);
    h.release(to.0, to.1, PointerEventButton::Left);
    assert_eq!(picked.borrow().len(), 2, "no third pick");
    assert_eq!(*n.borrow(), 0);
    // Below the strip, the card still opens the popover.
    h.click(110.0, h.comp.get_quick_y() + h.comp.get_quick_h() - 12.0);
    assert_eq!(*n.borrow(), 1);
    // The keys: the strip took the focus with the press; Right from the selected Claude picks Codex, Left wraps to
    // Antigravity.
    let (x, y) = logo_mid(&h, strip_y, 0);
    h.click(x, y);
    picked.borrow_mut().clear();
    h.key_text(&char::from(Key::RightArrow).to_string());
    h.key_text(&char::from(Key::LeftArrow).to_string());
    let ids: Vec<String> = three_ais(0)[1..].iter().map(|a| a.id.to_string()).collect();
    assert_eq!(*picked.borrow(), ids, "Codex, then Antigravity");
}

/// Rule 1530: with the default ticks agy draws one Weekly row, no headings, so its card is as tall as another AI's
/// with the same rows (Max 2026-12-12: "right now it's taller than the others").
#[test]
fn agys_card_is_as_tall_as_anothers_with_the_same_rows() {
    use crate::usage_feed::AgentKind;
    let bars = sections(
        &["ai.weekly", "ai.models"],
        SectionStyle::Bars,
        &[],
        SectionStyle::Dials,
    );
    let agy = facts_for(AgentKind::Agy);
    let (rows, _) = card_with(&bars, &agy);
    assert_eq!(rows.iter().filter(|r| r.kind != 4).count(), 1, "one Weekly");
    let mut codex = facts_for(AgentKind::Codex);
    codex.usage.limits.retain(|l| l.group.is_none());
    let (ha, _) = side_with_strip_at(1.0, &bars, three_ais(2), agy);
    let (hc, _) = side_with_strip_at(1.0, &bars, three_ais(1), codex);
    assert!(ha.comp.get_quick_h() > 0.0);
    assert_eq!(ha.comp.get_quick_h(), hc.comp.get_quick_h());
}

/// Rule 1469: with one AI there is no strip; a press where it would be opens the popover.
#[test]
fn one_ai_draws_no_strip() {
    let mut one = three_ais(0);
    one.truncate(1);
    let (h, strip_y) = side_with_strip(one);
    assert_eq!(strip_y, 0.0, "no place for a strip");
    let picked = Rc::new(RefCell::new(0));
    let p = Rc::clone(&picked);
    h.comp.on_quick_ai_picked(move |_| *p.borrow_mut() += 1);
    let n = Rc::new(RefCell::new(0));
    let k = Rc::clone(&n);
    h.comp.on_quick_clicked(move || *k.borrow_mut() += 1);
    h.click(110.0, h.comp.get_quick_y() + 16.0);
    assert_eq!((*picked.borrow(), *n.borrow()), (0, 1));
}

/// A popover item drawn with these words: the picture, its row's middle line of px (top, bottom), and the words' inked
/// columns (left, right), the box and the grip left out.
fn words_of(p: &Pop, id: &str, name: &str, value: &str) -> (Frame, (u32, u32), (u32, u32)) {
    use slint::Model;
    let picks = p.h.comp.get_picks();
    let (i, row) = (0..picks.row_count())
        .filter_map(|i| Some((i, picks.row_data(i)?)))
        .find(|(_, r)| r.id == id)
        .unwrap();
    picks.set_row_data(
        i,
        QuickPick {
            name: name.into(),
            value: value.into(),
            ..row.clone()
        },
    );
    p.h.advance(0);
    let f = p.h.render();
    let (x, y) = (p.h.comp.get_card_x() + 12.0, p.h.comp.get_list_y() + row.y);
    let right = p.h.comp.get_card_x() + p.h.comp.get_card_w() - 8.0;
    let (x0, x1) = (p.h.phys(x + 33.0), p.h.phys(right));
    let (y0, y1) = (p.h.phys(y + 3.0), p.h.phys(y + row.h - 3.0));
    let ground = f.px(x0, p.h.phys(y + row.h / 2.0));
    let (l, _, r, _) = f
        .bbox_where(x0, y0, x1, y1, |q| !Frame::near(q, ground, 40))
        .expect("the words are drawn");
    picks.set_row_data(i, row);
    (f, (y0, y1), (l, r + 1))
}

/// Rule 1815: the longest countdown, with its pace, and its limit's name are both drawn whole, with a gap between them,
/// at every scale.
/// A cut value is narrower than its two halves drawn apart; side by side, each draws exactly as it does alone.
#[test]
fn the_longest_countdown_and_its_name_are_not_cut() {
    let (a, b) = (
        "99% left \u{b7} Wed 23:59",
        "\u{b7} in 23 h 59 m \u{b7} runs out early",
    );
    let long = format!("{a} {b}");
    for s in SCALES {
        let p = pop(s);
        for (id, name) in [("ai.weekly", "Weekly limit"), ("ai.models", "Model limits")] {
            let at = format!("scale {s}, {name}");
            let wide = |v: &str| {
                let (_, _, (l, r)) = words_of(&p, id, "", v);
                r - l
            };
            assert!(wide(&long) > wide(a) + wide(b), "{at}: the value is cut");
            let (value_f, _, (value_l, value_r)) = words_of(&p, id, "", &long);
            let (name_f, _, (name_l, name_r)) = words_of(&p, id, name, "");
            assert!(
                value_l >= name_r + p.h.phys(7.0),
                "{at}: the name ends at {name_r}, the value starts at {value_l}"
            );
            let (both, (y0, y1), _) = words_of(&p, id, name, &long);
            let same = |alone: &Frame, l: u32, r: u32| {
                (y0..y1).all(|y| (l..r).all(|x| both.px(x, y) == alone.px(x, y)))
            };
            assert!(same(&name_f, name_l, name_r), "{at}: the name is cut");
            assert!(same(&value_f, value_l, value_r), "{at}: the value is cut");
        }
    }
}

/// The popover's strip under its title picks too, and moves the list down by its room.
#[test]
fn the_popover_strip_picks_and_moves_the_list_down() {
    let p = pop(1.0);
    // The card grows up from its foot, so the list's place is read from the card's top.
    let y0 = p.h.comp.get_list_y() - p.h.comp.get_card_y();
    p.h.comp.set_ais(ModelRc::new(VecModel::from(three_ais(0))));
    p.h.comp.set_ai_sel(0);
    p.h.advance(0);
    let y1 = p.h.comp.get_list_y() - p.h.comp.get_card_y();
    assert!(near(y1, y0 + 30.0, 0.5), "the strip's 30 px: {y0} to {y1}");
    let c = &p.h.comp;
    let w = (c.get_card_w() - 24.0 - 2.0 - 3.0 * 2.0) / 3.0;
    let x = c.get_card_x() + 12.0 + 2.0 + 2.0 * (w + 2.0) + w / 2.0;
    let y = c.get_card_y() + 12.0 + 24.0 + 6.0 + 11.0;
    p.h.click(x, y);
    assert_eq!(p.take(), vec!["ai agy"]);
    // After a logo press the popover's keys still work: Right picks the AI after the selected Claude, Down walks to
    // the first item, Space ticks it, Escape closes.
    p.h.key_text(&char::from(Key::RightArrow).to_string());
    p.h.key_text(&char::from(Key::DownArrow).to_string());
    p.h.key_text(" ");
    p.h.key_text(&char::from(Key::Escape).to_string());
    let said = p.take();
    assert_eq!(said.len(), 3, "a pick, a tick and the close: {said:?}");
    assert_eq!(said[0], format!("ai {}", three_ais(0)[1].id));
    assert!(said[1].starts_with("toggle "), "{said:?}");
    assert_eq!(said[2], "dismissed");
}
// ---- screenshots (FLARE_QUICKVIEW_SHOTS) ----

#[test]
fn screenshots_of_the_card_and_the_popover() {
    let Ok(dir) = std::env::var("FLARE_QUICKVIEW_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    for s in [1.0_f32, 1.5] {
        let pct = (s * 100.0) as u32;
        let save =
            |f: Frame, name: &str| f.save_png(&dir.join(format!("{name}-{pct}.png"))).unwrap();
        let list = defaults();
        save(side(s, 1, &list).render(), "card-bars-dials");
        // Scrolled part way, so a tab row is half under the card and fades.
        let fade = side(s, 12, &with_cpu_temp());
        fade.wheel(110.0, 120.0, 0.0, -20.0);
        fade.advance(600);
        save(fade.render(), "card-tabs-fade");
        let mut rev = list.clone();
        rev.reverse();
        save(side(s, 1, &rev).render(), "card-perf-above");
        let mut more = list.clone();
        more[1].on = ids(&[
            "pc.cpu",
            "pc.cores",
            "pc.ram",
            "pc.gpu",
            "pc.vram",
            "pc.gpu_temp",
            "pc.net",
        ]);
        save(side(s, 1, &more).render(), "card-more-perf");
        // CPU temp beside GPU temp, in Dials and in Bars (rule 1460).
        let mut temps = list.clone();
        temps[1].on = ids(&["pc.cpu", "pc.gpu_temp", "pc.cpu_temp"]);
        save(side(s, 1, &temps).render(), "card-temps-dials");
        temps[1].style = SectionStyle::Bars;
        save(side(s, 1, &temps).render(), "card-temps-bars");
        // The AI strip (provider tabs, mockup variant 1): each AI selected, in Bars and in Dials; and the popover's.
        let dials = sections(
            &["ai.five_hour", "ai.weekly", "ai.agents"],
            SectionStyle::Dials,
            &[],
            SectionStyle::Dials,
        );
        // Each AI with its own numbers: Weekly, Model limits, 5-hour and Credits in Bars (agy: its Gemini group only, no
        // headings, rule 1530).
        let bars = sections(
            &["ai.weekly", "ai.models", "ai.five_hour", "ai.credits"],
            SectionStyle::Bars,
            &[],
            SectionStyle::Dials,
        );
        for (k, a) in flare_agent::kinds::RESUMABLE_AGENTS.iter().enumerate() {
            let ai = a.as_str();
            save(
                side_with_strip_at(s, &bars, three_ais(k), facts_for(*a))
                    .0
                    .render(),
                &format!("tabs-{ai}-bars"),
            );
            save(
                side_with_strip_at(s, &dials, three_ais(k), facts_for(*a))
                    .0
                    .render(),
                &format!("tabs-{ai}-dials"),
            );
        }
        let p = pop(s);
        p.h.comp.set_ais(ModelRc::new(VecModel::from(three_ais(1))));
        p.h.comp.set_ai_sel(1);
        p.h.advance(0);
        save(p.h.render(), "tabs-popover");
        save(pop(s).h.render(), "popover");
        let all = [
            who_in_use(),
            who("work@company.com", 5.0, 84.0, 0),
            Who {
                failed: Some(Unread {
                    failure: Failure::Expired,
                    gone: false,
                }),
                ..who(LONG_EMAIL, 40.0, 96.0, 7_800)
            },
            Who {
                signed_out: true,
                ..who("side.project@example.com", 0.0, 0.0, 0)
            },
        ];
        save(pop_of_accounts(s, &all).0.h.render(), "popover-accounts");
        // The offer shows only while no CPU temp source reads (`temp_helper::offer`), so CPU temp is not listed.
        let no_cpu_temp = Caps {
            cpu_temp: false,
            ..all_caps()
        };
        let offer = pop_with_caps(
            s,
            &qi::in_force(&default_sections(), &no_cpu_temp),
            true,
            AccountNote::Fine,
            None,
            &no_cpu_temp,
        );
        offer
            .h
            .comp
            .set_offer(crate::temp_helper::OFFER_LINE.into());
        offer.h.comp.set_offer_button(true);
        offer.h.advance(0);
        save(offer.h.render(), "popover-helper-offer");
        let p = pop_with(
            s,
            &list,
            true,
            AccountNote::Fine,
            Some(("ai.weekly", false, 40.0)),
        );
        p.h.advance(400);
        save(p.h.render(), "popover-drag-item");
        let p = pop_with(
            s,
            &list,
            true,
            AccountNote::Fine,
            Some((USAGE, true, 120.0)),
        );
        p.h.advance(400);
        save(p.h.render(), "popover-drag-section");
        save(
            pop_with(s, &list, false, AccountNote::Asking, None)
                .h
                .render(),
            "popover-no-limits",
        );
        let busy = AccountNote::Failed(Failure::Busy, NOW + 600);
        save(
            pop_with(s, &list, true, busy, None).h.render(),
            "popover-account-busy",
        );
        // The whole window in the default theme (its own warn and danger): the sidebar with the card, the popover
        // open beside it. The component shots above wear the Slint defaults.
        let h = Harness::new(s, 1000, 720, || {
            AppWindow::new().expect("the window builds")
        });
        let look = crate::chrome_apply::look_named(flare_theme::preset::HOST_DEFAULT_THEME);
        crate::chrome_apply::apply_chrome(&h.comp, &look);
        let c = &h.comp;
        c.set_has_tabs(true);
        c.set_tab_rows(ModelRc::new(VecModel::from(tab_rows(2))));
        let (rows, ch) = card(&list);
        c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
        c.set_quick_content_h(ch);
        c.set_quick_shown(true);
        let (models, list_h, _) = pick_models(&list, None);
        c.set_quick_picks(ModelRc::new(VecModel::from(models)));
        c.set_quick_list_h(list_h);
        c.set_quick_open(true);
        h.advance(0);
        save(h.render(), "window-popover");
    }
}

// ---- the account row and its menu (rule 1534) ----

/// The account in use and the menu's lines, placeholder addresses only.
fn accounts() -> (crate::QuickAccount, Vec<crate::QuickAccount>) {
    let line = |id: &str, email: &str, plan: &str, on: bool, left: i32| crate::QuickAccount {
        left,
        tone: crate::account_week::tone(left as u8),
        dim: false,
        meter: true,
        week: format!("{left}%").into(),
        spoken: "".into(),
        id: id.into(),
        email: email.into(),
        plan: plan.into(),
        letter: email[..1].to_uppercase().into(),
        own: false,
        avatar: slint::Image::default(),
        on,
        none: false,
    };
    let lines = vec![
        line("default", "name@example.com", "Max 20x", true, 22),
        line("3fa9c2d1", "work@company.com", "Pro", false, 74),
        line("5be0a7c4", "side.project@example.com", "Max 5x", false, 0),
    ];
    (lines[0].clone(), lines)
}

/// The whole window with the account row on the card (at its place in the list: listed first, it still comes after the
/// limits, so here it is the last row, rules 1462 and 1534) and, when `open`, its menu.
fn window_with_account(s: f32, open: bool) -> Harness<AppWindow> {
    window_with_account_as(s, open, None)
}

/// [`window_with_account`] with the account in use's email replaced by `email` (on the card and in the menu).
fn window_with_account_as(s: f32, open: bool, email: Option<&str>) -> Harness<AppWindow> {
    let list = sections(
        &["ai.account", "ai.weekly", "ai.five_hour"],
        SectionStyle::Bars,
        &["pc.cpu", "pc.ram"],
        SectionStyle::Bars,
    );
    let f = Facts {
        strip: true,
        account: true,
        ..facts()
    };
    let h = Harness::new(s, 1000, 720, || {
        AppWindow::new().expect("the window builds")
    });
    let look = crate::chrome_apply::look_named(flare_theme::preset::HOST_DEFAULT_THEME);
    crate::chrome_apply::apply_chrome(&h.comp, &look);
    let c = &h.comp;
    c.set_has_tabs(true);
    c.set_tab_rows(ModelRc::new(VecModel::from(tab_rows(2))));
    let (rows, ch) = card_with(&list, &f);
    let strip_y = rows.iter().find(|r| r.kind == 4).map_or(0.0, |r| r.y);
    let account_y = rows
        .iter()
        .find(|r| r.kind == 5)
        .map(|r| r.y)
        .expect("the account row");
    c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
    c.set_quick_content_h(ch);
    c.set_quick_shown(true);
    c.set_quick_ais(ModelRc::new(VecModel::from(three_ais(0))));
    c.set_quick_ai_sel(0);
    c.set_quick_strip_y(strip_y);
    let (mut current, mut lines) = accounts();
    if let Some(e) = email {
        current.email = e.into();
        lines[0].email = e.into();
    }
    c.set_quick_account(current);
    c.set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
    c.set_quick_account_y(account_y);
    h.advance(0);
    if open {
        c.set_quick_account_x(c.get_quick_card_x() + 4.0);
        c.set_quick_account_top(c.get_quick_card_y() + account_y);
        c.set_quick_account_w(c.get_quick_card_w() - 8.0);
        c.set_quick_account_open(true);
        h.advance(0);
    }
    h
}

/// The account row with no account in use and none to pick (rule 1601).
fn window_with_no_account(s: f32) -> Harness<AppWindow> {
    let h = window_with_account(s, false);
    h.comp.set_quick_account(crate::QuickAccount {
        email: "No account".into(),
        plan: "Add account".into(),
        none: true,
        ..Default::default()
    });
    h.comp
        .set_quick_account_lines(ModelRc::new(VecModel::from(Vec::new())));
    h.advance(0);
    h
}

/// Rule 1601: with no account at all a press on the row adds one and opens no empty menu; with another account there
/// the press opens the menu as ever.
#[test]
fn a_press_on_no_account_adds_one() {
    use std::{cell::Cell, rc::Rc};
    for s in [1.0_f32, 1.5] {
        for others in [false, true] {
            let h = window_with_no_account(s);
            if others {
                h.comp
                    .set_quick_account_lines(ModelRc::new(VecModel::from(accounts().1)));
                h.advance(0);
            }
            let added = Rc::new(Cell::new(0));
            let n = added.clone();
            h.comp.on_quick_account_add(move || n.set(n.get() + 1));
            let c = &h.comp;
            let x = c.get_quick_card_x() + 40.0;
            let y = c.get_quick_card_y() + c.get_quick_account_y() + 14.0;
            h.click(x, y);
            assert_eq!(added.get(), i32::from(!others), "scale {s}");
            assert_eq!(c.get_quick_account_open(), others, "scale {s}");
        }
    }
}

/// Rule 1534: the account row sits at its place in the list (here the last row), and its menu opens upward, above the
/// row and inside the window, one 32 px line per account and "Add account" after a rule.
#[test]
fn the_account_menu_opens_upward_inside_the_window() {
    for s in [1.0_f32, 1.5] {
        let h = window_with_account(s, true);
        let f = h.render();
        let c = &h.comp;
        let row_top = c.get_quick_account_top();
        assert!(row_top > 0.0 && row_top < 720.0, "{row_top}");
        // The menu's panel is the window's lightest-edged box above the row: its ground differs from the terminal's
        // just above the row's top.
        let x = h.phys(c.get_quick_account_x() + 20.0);
        let above = f.px(x, h.phys(row_top - 12.0));
        let far = f.px(
            x,
            h.phys(row_top - 4.0 - (5.0 * 2.0 + 3.0 * 32.0 + 9.0 + 32.0) - 12.0),
        );
        assert_ne!(above, far, "the menu covers the space just above the row");
    }
}

/// The left edge, the top and the width of line `i` of the account menu with `n` lines.
fn account_line_at(h: &Harness<AppWindow>, i: usize, n: usize) -> (f32, f32, f32) {
    let c = &h.comp;
    let menu_w = c.get_quick_account_w().max(330.0);
    let menu_h = 5.0 * 2.0 + n as f32 * 32.0 + 9.0 + 32.0;
    let menu_x = c.get_quick_account_x().min(1000.0 - menu_w - 4.0).max(4.0);
    let menu_y = (c.get_quick_account_top() - menu_h - 4.0).max(4.0);
    (menu_x + 5.0, menu_y + 5.0 + 32.0 * i as f32, menu_w - 10.0)
}

/// The inked runs of the account menu's line `i`, right to left, each as (left, right) in px from the line's left edge.
/// Ink closer together than 6 px is one run, so a line reads as its percent, its ring, its check when it has one, its
/// email and its avatar. The second answer is the line's width.
fn account_line_runs(h: &Harness<AppWindow>, i: usize) -> (Vec<(f32, f32)>, f32) {
    let (f, s) = (h.render(), h.phys(1000.0) as f32 / 1000.0);
    let (x, top, w) = account_line_at(h, i, 3);
    // The line's ground, between the avatar and the email.
    let ground = f.px(h.phys(x + 32.0), h.phys(top + 16.0));
    let ink = |p: [u8; 4]| (0..3).any(|k| p[k].abs_diff(ground[k]) > 40);
    let mut runs: Vec<(f32, f32)> = Vec::new();
    for px in (h.phys(x)..h.phys(x + w)).rev() {
        if !(h.phys(top + 4.0)..h.phys(top + 28.0)).any(|y| ink(f.px(px, y))) {
            continue;
        }
        let (l, r) = (px as f32 / s - x, (px + 1) as f32 / s - x);
        match runs.last_mut() {
            Some(run) if run.0 - r < 6.0 => run.0 = l,
            _ => runs.push((l, r)),
        }
    }
    (runs, w)
}

const LONG_EMAIL: &str = "a.very.long.name.for.testing@a-long-company-domain.example.com";

/// Rule 1585: in the menu the email starts at the left and every line's percent ends at the line's right edge (8 px in, as
/// the avatar is at the left), its ring always at the same place before it, with nothing between them and the email but
/// the check of the account in use, which touches neither and draws at full size (9.6 of the glyph's 16 units at 12 px,
/// plus its 1.6 px stroke). A long email is cut before them.
#[test]
fn the_account_menus_limits_end_at_the_right_edge_clear_of_the_check() {
    for s in SCALES {
        for email in [None, Some(LONG_EMAIL)] {
            let h = window_with_account_as(s, true, email);
            for i in 0..3 {
                let (runs, w) = account_line_runs(&h, i);
                let at = format!("@{s} line {i} {email:?}: {runs:?}");
                assert_eq!(runs.len(), if i == 0 { 5 } else { 4 }, "{at}");
                assert!(near(runs[0].1, w - 8.0, 1.5), "the percent's end {at}");
                assert!(near(runs[1].1, w - 52.5, 1.5), "the ring's end {at}");
                if i == 0 {
                    let check = runs[2].1 - runs[2].0;
                    assert!(near(check, 9.6 / 16.0 * 12.0 + 1.6, 1.5), "the check {at}");
                }
                let email = runs[runs.len() - 2];
                assert!(near(email.0, 36.0, 2.0), "the email's start {at}");
            }
        }
    }
}

/// The ring starts at the top and goes round clockwise as far as the percent left: a whole ring at 100, a whole one in
/// the danger ink at 0, and the empty track alone without a number, at every scale.
#[test]
fn the_ring_shows_the_part_that_is_left() {
    for s in SCALES {
        let h = window_with_account(s, true);
        let lit_at = |left: i32, dim: bool| {
            let (_, mut lines) = accounts();
            lines[1].left = left;
            lines[1].tone = i32::from(left == 0) * 2;
            lines[1].dim = dim;
            h.comp
                .set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
            h.advance(0);
            let f = h.render();
            let (x, top, w) = account_line_at(&h, 1, 3);
            let (cx, cy) = (x + w - 8.0 - 36.0 - 8.0 - 10.0, top + 16.0);
            let ground = f.px(h.phys(cx), h.phys(cy));
            [45.0_f32, 135.0, 225.0, 315.0].map(|a| {
                let a = a.to_radians();
                let p = f.px(h.phys(cx + 8.0 * a.sin()), h.phys(cy - 8.0 * a.cos()));
                // The danger red (its green and blue low), the ink, or the track, which is only just off the ground.
                if p[0] > 150 && p[1] < 110 {
                    'r'
                } else if p[0].abs_diff(ground[0]) > 80 {
                    'x'
                } else {
                    '.'
                }
            })
        };
        for (left, dim, want) in [
            (100, false, "xxxx"),
            (75, false, "xxx."),
            (50, false, "xx.."),
            (25, false, "x..."),
            (1, false, "...."),
            (0, false, "rrrr"),
            (-1, true, "...."),
            // An old number: nothing left is an empty track, never the whole grey ring of an old 100%.
            (100, true, "xxxx"),
            (50, true, "xx.."),
            (0, true, "...."),
        ] {
            let got: String = lit_at(left, dim).into_iter().collect();
            assert_eq!(got, want, "scale {s}: {left}% left, dim {dim}");
        }
    }
}

/// The ring's track and its arc draw at full size: a circle of 16 px with a 3 px stroke is 19 px across, and half left
/// is its right half.
#[test]
fn the_weekly_ring_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        let h = window_with_account(s, true);
        for (left, from) in [(100, 0.5_f32), (50, 10.0)] {
            let (_, mut lines) = accounts();
            (lines[1].left, lines[1].tone, lines[1].dim) = (left, 0, false);
            h.comp
                .set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
            h.advance(0);
            let f = h.render();
            let (x, top, w) = account_line_at(&h, 1, 3);
            let (bx, by) = (x + w - 8.0 - 36.0 - 8.0 - 20.0, top + 6.0);
            let ground = f.px(h.phys(bx + 10.0), h.phys(by + 10.0));
            let ink = |p: [u8; 4]| p[0].abs_diff(ground[0]) > 80;
            let (l, t, r, b) = f
                .bbox_where(
                    h.phys(bx - 2.0),
                    h.phys(by - 2.0),
                    h.phys(bx + 22.0),
                    h.phys(by + 22.0),
                    ink,
                )
                .expect("the ring");
            let got = [
                l as f32 / s - bx,
                t as f32 / s - by,
                (r + 1) as f32 / s - bx,
                (b + 1) as f32 / s - by,
            ];
            for (g, want) in got.into_iter().zip([from, 0.5, 19.5, 19.5]) {
                assert!(near(g, want, 1.0), "scale {s}: {left}% left: {got:?}");
            }
        }
    }
}

/// At 30% or less the ring is orange (the owner's pick), not the pale yellow of the default look's warning ink, which is
/// hardly told from the plain ink.
#[test]
fn a_low_ring_is_orange() {
    let h = window_with_account(2.25, true);
    let (_, mut lines) = accounts();
    (lines[1].left, lines[1].tone) = (30, 1);
    h.comp
        .set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
    h.advance(0);
    let (x, top, w) = account_line_at(&h, 1, 3);
    let (cx, cy) = (x + w - 8.0 - 36.0 - 8.0 - 10.0, top + 16.0);
    let p = h.render().px(h.phys(cx + 8.0), h.phys(cy));
    assert!(p[0] > 180 && p[0] > p[2].saturating_add(100), "{p:?}");
}

/// A line's words for a screen reader, and no meter where there is no number.
#[test]
fn the_account_menu_draws_words_without_a_number() {
    for s in [1.0_f32, 2.25] {
        let h = window_with_account(s, true);
        let (_, mut lines) = accounts();
        let word = &mut lines[1];
        (word.meter, word.week, word.left) = (false, "Sign in again".into(), -1);
        h.comp
            .set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
        h.advance(0);
        let (runs, w) = account_line_runs(&h, 1);
        // The words, the email and the avatar: no ring.
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert!(near(runs[0].1, w - 8.0, 1.5), "{runs:?}");
        assert!(runs[0].1 - runs[0].0 > 40.0, "{runs:?}");
    }
}

/// `FLARE_ACCOUNTS_SHOTS=<folder>` saves the open menu with every state, dark and light, at 100 and 225 percent.
#[test]
fn screenshots_of_what_is_left_in_the_account_menu() {
    let Ok(dir) = std::env::var("FLARE_ACCOUNTS_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    let (_, base) = accounts();
    let line = |email: &str, left: i32, dim: bool, words: &str| crate::QuickAccount {
        email: email.into(),
        letter: email[..1].to_uppercase().into(),
        left,
        tone: if left < 0 {
            0
        } else {
            crate::account_week::tone(left as u8)
        },
        dim,
        meter: words.is_empty() || words == "\u{2013}",
        week: if words.is_empty() {
            format!("{left}%").into()
        } else {
            words.into()
        },
        on: false,
        ..base[1].clone()
    };
    let mut picked = vec![
        line("name@example.com", 22, false, ""),
        line("work@example.com", 74, false, ""),
        line("side@example.com", 0, false, ""),
        line("old@example.com", -1, true, "Sign in again"),
    ];
    picked[0].on = true;
    let mut all = picked.clone();
    all.extend([
        line("new@example.com", -1, true, "\u{2013}"),
        line("full@example.com", 100, false, ""),
        line("earlier@example.com", 55, true, ""),
        line("spent.earlier@example.com", 0, true, ""),
        line("almost@example.com", 1, false, ""),
        line(LONG_EMAIL, -1, true, "Renews when used"),
        line("none@example.com", -1, true, "No weekly limit"),
    ]);
    for (theme, id) in [("dark", "pt-default"), ("light", "paper")] {
        for s in [1.0_f32, 2.25] {
            for (name, lines) in [("menu", &picked), ("menu-states", &all)] {
                let h = window_with_account(s, true);
                crate::chrome_apply::apply_chrome(&h.comp, &crate::chrome_apply::look_named(id));
                h.comp
                    .set_quick_account_lines(ModelRc::new(VecModel::from(lines.clone())));
                h.advance(200);
                let pct = (s * 100.0) as u32;
                h.render()
                    .save_png(&dir.join(format!("{name}-{theme}-{pct}.png")))
                    .unwrap();
            }
        }
    }
}

#[test]
fn screenshots_of_the_account_row_and_menu() {
    let Ok(dir) = std::env::var("FLARE_ACCOUNTS_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    for s in [1.0_f32, 1.5] {
        let pct = (s * 100.0) as u32;
        window_with_account(s, false)
            .render()
            .save_png(&dir.join(format!("quick-account-row-{pct}.png")))
            .unwrap();
        window_with_account(s, true)
            .render()
            .save_png(&dir.join(format!("quick-account-menu-{pct}.png")))
            .unwrap();
        window_with_account_as(s, false, Some(LONG_EMAIL))
            .render()
            .save_png(&dir.join(format!("quick-account-row-long-{pct}.png")))
            .unwrap();
        window_with_account_as(s, true, Some(LONG_EMAIL))
            .render()
            .save_png(&dir.join(format!("quick-account-menu-long-{pct}.png")))
            .unwrap();
        window_with_no_account(s)
            .render()
            .save_png(&dir.join(format!("quick-account-none-{pct}.png")))
            .unwrap();
        let same = window_with_account(s, true);
        let (_, mut lines) = accounts();
        lines[1].email = lines[0].email.clone();
        (lines[1].meter, lines[1].week) = (false, "Same login".into());
        same.comp
            .set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
        same.advance(0);
        same.render()
            .save_png(&dir.join(format!("quick-account-menu-same-{pct}.png")))
            .unwrap();
    }
}

// ---- the stroked paths draw at full size (the scan in `icons_misc.rs`) ----

/// The dial's arc spans its 54 by 30 box (left 5, top 5, foot 27, the 84 % end at 44.5 plus the stroke), and the
/// checklist's tick spans 6 by 4.5 of its 14 px box plus the stroke, at every scale.
#[test]
fn the_dials_and_the_box_tick_draw_at_full_size_at_every_scale() {
    let dials = qi::reorder_items(
        &sections(
            &["ai.five_hour", "ai.weekly", "ai.agents"],
            SectionStyle::Dials,
            &[],
            SectionStyle::Dials,
        ),
        USAGE,
        &["ai.five_hour", "ai.weekly", "ai.agents"],
    )
    .unwrap();
    for s in SCALES {
        let h = side(s, 1, &dials);
        let f = h.render();
        // The second dial (84 %, warn): its cell is a third of the card's inside, the dial centred in it.
        let cell = (204.0 - 20.0) / 3.0;
        let bx = 8.0 + 10.0 + cell + (cell - 54.0) / 2.0;
        let by = h.comp.get_quick_y() + 10.0;
        let warn = |p: [u8; 4]| Frame::near(p, WARN, 40);
        let px = |v: f32| h.phys(v);
        let tol = 1.5;
        let (left, _, _, foot) = f
            .bbox_where(px(bx), px(by), px(bx + 12.0), px(by + 32.0), warn)
            .expect("the arc's left end");
        let foot = (foot + 1) as f32 / s - by;
        assert!(
            (27.0 - tol..=29.0 + tol).contains(&foot),
            "scale {s}: foot {foot}"
        );
        let left = left as f32 / s - bx;
        assert!(near(left, 5.0, tol), "scale {s}: left {left}");
        let (_, top, _, _) = f
            .bbox_where(px(bx), px(by), px(bx + 54.0), px(by + 12.0), warn)
            .expect("the arc's top");
        let top = top as f32 / s - by;
        assert!(near(top, 5.0, tol), "scale {s}: top {top}");
        let (_, _, right, _) = f
            .bbox_where(px(bx + 38.0), px(by), px(bx + 54.0), px(by + 30.0), warn)
            .expect("the arc's end");
        let right = (right + 1) as f32 / s - bx;
        assert!(near(right, 44.5 + 2.0, tol + 0.5), "scale {s}: end {right}");

        // The tick of the first item's box (Weekly, ticked).
        let p = pop(s);
        let c = &p.h.comp;
        let x0 = c.get_card_x() + 12.0 + 15.0;
        let y0 = c.get_list_y() + qi::HEAD_H + (qi::PICK_H - 14.0) / 2.0;
        let f = p.h.render();
        let dark = |q: [u8; 4]| u32::from(q[0]) + u32::from(q[1]) + u32::from(q[2]) < 3 * 128;
        let (l, t, r, b) = f
            .bbox_where(
                p.h.phys(x0 + 1.5),
                p.h.phys(y0 + 1.5),
                p.h.phys(x0 + 12.5),
                p.h.phys(y0 + 12.5),
                dark,
            )
            .expect("the tick is drawn");
        let w = (r + 1 - l) as f32 / s;
        let hh = (b + 1 - t) as f32 / s;
        assert!(near(w, 6.0 + 1.8, 1.6), "scale {s}: tick width {w}");
        assert!(near(hh, 4.5 + 1.8, 1.6), "scale {s}: tick height {hh}");
    }
}
