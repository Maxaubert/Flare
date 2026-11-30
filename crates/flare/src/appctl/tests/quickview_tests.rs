//! The sidebar quick view in the real window controller (issue #354, rules 1402 to 1407): a status line reading drawn
//! on the card, a passed reset shown as the dash, the switch and the layout hiding it, the checklist's choices written
//! to the prefs (the last item locked, the order, the look), the PC sampler running only while RAM or CPU shows, and
//! the setup link.

use flare_settings::quick_view::{
    QuickLook, quickview_items, quickview_look, set_quickview_items, set_quickview_on,
};
use flare_settings::tab_layout::{TabLayout, set_tab_layout};
use slint::Model;

use super::*;
use crate::usage_feed::{Limit, Report, unix_now};

/// A live tab with vertical tabs (the fixture's default is the strip).
fn live_side() -> Fx {
    let f = fx_with_prefs(
        Opts {
            saved: vec![("C:\\a", None)],
            ..Opts::default()
        },
        |p| set_tab_layout(p, TabLayout::Vertical),
    );
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    f.ctl.borrow_mut().refresh();
    f
}

fn report(f: &Fx, tab: &str, r: Report) {
    ctl_call(
        f,
        crate::ctl_app::CtlOp::UsageReport {
            tab: tab.to_string(),
            report: r,
        },
    )
    .expect("the report is taken");
}

fn values(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_quick_rows();
    (0..rows.row_count())
        .filter_map(|i| rows.row_data(i))
        .map(|r| r.value.to_string())
        .collect()
}

fn ids_of(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_status_line_reading_shows_62_on_the_card() {
    let f = live_side();
    assert!(
        f.h.comp.get_quick_shown(),
        "on by default with vertical tabs"
    );
    assert_eq!(
        values(&f),
        vec!["\u{2013}", "\u{2013}", "\u{2013}"],
        "no reading yet"
    );
    assert!(
        f.h.comp.get_quick_link(),
        "the setup link waits for the feed"
    );
    let id = f.ctl.borrow().front_id().unwrap();
    let now = unix_now();
    report(
        &f,
        &id,
        Report {
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now + 7800,
            }),
            weekly: Some(Limit {
                used: 84.0,
                resets_at: now + 3 * 86_400,
            }),
            context: Some(41.0),
        },
    );
    assert_eq!(values(&f), vec!["62%", "84%", "41%"]);
    let rows = f.h.comp.get_quick_rows();
    let first = rows.row_data(0).unwrap();
    assert_eq!((first.ticks, first.tone), (12, 0));
    assert_eq!(rows.row_data(1).unwrap().tone, 1, "84 % is warn");
    assert_eq!(
        f.h.comp.get_quick_label().as_str(),
        "Quick view: 5-hour 62 %, weekly 84 %, context 41 %. Opens the choices."
    );
    assert!(!f.h.comp.get_quick_link());
    assert_eq!(
        f.h.comp.get_quick_source().as_str(),
        "From the status line, just now"
    );
}

#[test]
fn a_limit_whose_reset_passed_shows_the_dash() {
    let f = live_side();
    let id = f.ctl.borrow().front_id().unwrap();
    let now = unix_now();
    report(
        &f,
        &id,
        Report {
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now - 10,
            }),
            weekly: Some(Limit {
                used: 50.0,
                resets_at: now + 600,
            }),
            context: None,
        },
    );
    assert_eq!(values(&f), vec!["\u{2013}", "50%", "\u{2013}"]);
    assert_eq!(f.h.comp.get_quick_rows().row_data(0).unwrap().ticks, 0);
}

#[test]
fn the_card_hides_with_the_switch_off_or_horizontal_tabs_and_the_popover_closes() {
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    assert!(f.h.comp.get_quick_open());
    set_tab_layout(&f.prefs, TabLayout::Horizontal);
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_quick_shown());
    assert!(
        !f.h.comp.get_quick_open(),
        "the layout switch closes the popover"
    );
    assert!(!f.ctl.borrow().quick.open);
    set_tab_layout(&f.prefs, TabLayout::Vertical);
    f.ctl.borrow_mut().refresh();
    assert!(f.h.comp.get_quick_shown());
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_quick_shown());
    // No known item ticked: nothing to show.
    set_quickview_on(&f.prefs, true);
    set_quickview_items(&f.prefs, &ids_of(&["plugin.ci"]));
    f.ctl.borrow_mut().refresh();
    assert!(!f.h.comp.get_quick_shown());
}

#[test]
fn the_checklist_writes_the_choices_and_keeps_the_last_item() {
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    let picks = f.h.comp.get_quick_picks();
    assert_eq!(picks.row_count(), 6);
    assert_eq!(picks.row_data(0).unwrap().heading.as_str(), "Claude");
    assert_eq!(picks.row_data(4).unwrap().heading.as_str(), "This PC");
    // Untick down to one: the last one stays, its box locked.
    f.ctl.borrow_mut().quick_toggle("claude.five_hour");
    f.ctl.borrow_mut().quick_toggle("claude.context");
    assert_eq!(quickview_items(&f.prefs), ids_of(&["claude.weekly"]));
    f.ctl.borrow_mut().quick_toggle("claude.weekly");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly"]),
        "locked"
    );
    assert!(f.h.comp.get_quick_picks().row_data(0).unwrap().locked);
    // Tick RAM, move it up with Alt+Up, then by the grip back down; an unknown id keeps its slot.
    set_quickview_items(&f.prefs, &ids_of(&["claude.weekly", "plugin.ci"]));
    f.ctl.borrow_mut().quick_toggle("pc.ram");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "plugin.ci", "pc.ram"])
    );
    f.ctl.borrow_mut().quick_shift("pc.ram", -1);
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["pc.ram", "plugin.ci", "claude.weekly"])
    );
    assert_eq!(values(&f).len(), 2, "the unknown id is skipped on the card");
    let picks = f.h.comp.get_quick_picks();
    let weekly = (0..picks.row_count())
        .filter_map(|i| picks.row_data(i))
        .find(|p| p.id == "claude.weekly")
        .unwrap();
    f.ctl.borrow_mut().quick_dropped("pc.ram", weekly.y + 14.0);
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "plugin.ci", "pc.ram"])
    );
    // The look.
    f.ctl.borrow_mut().quick_look_picked(1);
    assert_eq!(quickview_look(&f.prefs), QuickLook::Dials);
    assert_eq!(f.h.comp.get_quick_look(), 1);
    assert_eq!(f.h.comp.get_quick_note().as_str(), "");
    f.ctl.borrow_mut().quick_toggle("pc.cpu");
    f.ctl.borrow_mut().quick_toggle("claude.context");
    assert_eq!(f.h.comp.get_quick_note().as_str(), "Dials show 3 items");
    assert_eq!(f.h.comp.get_quick_rows().row_count(), 3);
    f.ctl.borrow_mut().quick_dismissed();
    assert!(!f.h.comp.get_quick_open());
}

/// Rule 1407: RAM and CPU are read only while the card shows one, or the popover (which lists them) is open.
#[test]
fn the_pc_sampler_runs_only_while_ram_or_cpu_shows() {
    let f = live_side();
    let running = |f: &Fx| f.ctl.borrow().quick.sampler.running();
    assert!(!running(&f), "the defaults show no PC item");
    f.ctl.borrow_mut().quick_clicked();
    assert!(running(&f), "the popover lists RAM and CPU");
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Pc(crate::pc_stats::PcReading {
            ram: Some((21 << 30, 64 << 30)),
            cpu: Some(0.12),
        }));
    let picks = f.h.comp.get_quick_picks();
    let ram = (0..picks.row_count())
        .filter_map(|i| picks.row_data(i))
        .find(|p| p.id == "pc.ram")
        .unwrap();
    assert_eq!(ram.value.as_str(), "21 / 64 GB");
    f.ctl.borrow_mut().quick_dismissed();
    assert!(!running(&f));
    // A late reading after the stop is dropped.
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Pc(crate::pc_stats::PcReading {
            ram: Some((1, 2)),
            cpu: None,
        }));
    assert_eq!(
        f.ctl.borrow().quick.pc,
        crate::pc_stats::PcReading::default()
    );
    set_quickview_items(&f.prefs, &ids_of(&["pc.cpu"]));
    f.ctl.borrow_mut().refresh();
    assert!(running(&f), "CPU on the card");
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!running(&f), "the card is gone");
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
