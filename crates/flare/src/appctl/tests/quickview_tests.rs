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
    // No known item ticked (all from a newer Flare): the defaults show, so the card can still be clicked.
    set_quickview_on(&f.prefs, true);
    set_quickview_items(&f.prefs, &ids_of(&["plugin.ci"]));
    f.ctl.borrow_mut().refresh();
    assert!(f.h.comp.get_quick_shown());
    assert_eq!(values(&f).len(), 3);
}

fn pick_ids(f: &Fx) -> Vec<String> {
    let picks = f.h.comp.get_quick_picks();
    (0..picks.row_count())
        .filter_map(|i| picks.row_data(i))
        .map(|p| p.id.to_string())
        .collect()
}

#[test]
fn the_checklist_writes_the_choices_and_keeps_the_last_item() {
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    let picks = f.h.comp.get_quick_picks();
    assert_eq!(picks.row_count(), 6);
    assert_eq!(picks.row_data(0).unwrap().heading.as_str(), "Claude");
    assert_eq!(picks.row_data(4).unwrap().heading.as_str(), "This PC");
    let rows = pick_ids(&f);
    // Untick down to one: the last one stays, its box locked; no row moves.
    f.ctl.borrow_mut().quick_toggle("claude.five_hour");
    f.ctl.borrow_mut().quick_toggle("claude.context");
    assert_eq!(quickview_items(&f.prefs), ids_of(&["claude.weekly"]));
    f.ctl.borrow_mut().quick_toggle("claude.weekly");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly"]),
        "locked"
    );
    assert!(f.h.comp.get_quick_picks().row_data(1).unwrap().locked);
    // Tick RAM: it joins the card where the list holds it; the rows stay where they are.
    f.ctl.borrow_mut().quick_toggle("pc.ram");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "pc.ram"])
    );
    assert_eq!(pick_ids(&f), rows);
    // RAM to the top (across the groups), then dropped by its grip on Weekly's row.
    f.ctl.borrow_mut().quick_shift("pc.ram", -4);
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["pc.ram", "claude.weekly"])
    );
    assert_eq!(pick_ids(&f)[0], "pc.ram");
    assert_eq!(values(&f).len(), 2);
    let picks = f.h.comp.get_quick_picks();
    let weekly = (0..picks.row_count())
        .filter_map(|i| picks.row_data(i))
        .find(|p| p.id == "claude.weekly")
        .unwrap();
    f.ctl.borrow_mut().quick_dropped("pc.ram", weekly.y + 14.0);
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "pc.ram"])
    );
    // An unknown id is kept at the end through every change.
    f.ctl.borrow_mut().quick_dismissed();
    set_quickview_items(&f.prefs, &ids_of(&["claude.weekly", "plugin.ci"]));
    f.ctl.borrow_mut().quick_clicked();
    f.ctl.borrow_mut().quick_toggle("pc.ram");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "pc.ram", "plugin.ci"])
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

/// The real window, driven by the pointer and the keys only (rule 1405): a click on the card opens the popover, Space
/// twice on a row undoes itself, Alt+Down moves the row, a RAM reading in the middle of a grip drag does not end it,
/// and Escape closes it.
#[test]
fn the_popover_works_by_pointer_and_keys_in_the_real_window() {
    let f = live_side();
    let h = &f.h;
    let c = &h.comp;
    h.advance(0);
    let (x, y) = (
        c.get_quick_card_x() + 40.0,
        c.get_quick_card_y() + c.get_quick_card_h() / 2.0,
    );
    h.click(x, y);
    h.advance(0);
    assert!(c.get_quick_popover_open(), "the click opened it");
    let down = char::from(slint::platform::Key::DownArrow).to_string();
    // Down onto the first row, then Space twice: the same item flips back.
    h.key_text(&down);
    let before = quickview_items(&f.prefs);
    h.key_text(" ");
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "claude.context"])
    );
    h.key_text(" ");
    assert_eq!(
        quickview_items(&f.prefs),
        before,
        "the second Space undid the first"
    );
    // Alt+Down moves 5-hour below Weekly.
    h.key_alt(&down);
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.weekly", "claude.five_hour", "claude.context"])
    );
    // A grip drag of Context to the top, with a RAM reading arriving while it is held.
    let rows = pick_ids(&f);
    let at = rows.iter().position(|r| r == "claude.context").unwrap();
    let picks = c.get_quick_picks();
    let ctx_y = picks.row_data(at).unwrap().y;
    let gx = c.get_quick_pop_x() + 12.0 + 3.0;
    let list_top = c.get_quick_pop_y() + 12.0 + 24.0 + 10.0;
    let gy = list_top + ctx_y + 14.0;
    h.press(gx, gy, slint::platform::PointerEventButton::Left);
    h.move_to(gx, gy - 20.0);
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Pc(crate::pc_stats::PcReading {
            ram: Some((21 << 30, 64 << 30)),
            cpu: Some(0.12),
        }));
    h.move_to(gx, gy - 40.0);
    h.move_to(gx, list_top + picks.row_data(0).unwrap().y + 4.0);
    h.release(
        gx,
        list_top + picks.row_data(0).unwrap().y + 4.0,
        slint::platform::PointerEventButton::Left,
    );
    assert_eq!(
        quickview_items(&f.prefs),
        ids_of(&["claude.context", "claude.weekly", "claude.five_hour"]),
        "the drop landed though a reading came mid-drag"
    );
    // Escape closes it.
    h.key_text(&char::from(slint::platform::Key::Escape).to_string());
    assert!(!c.get_quick_popover_open());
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

// ---- the account source (rules 1408 to 1411) ----

fn api_running(f: &Fx) -> bool {
    f.ctl.borrow().quick.api.running()
}

fn answer(f: &Fx, result: Result<Report, crate::usage_api::Failure>, retry_unix: i64) {
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::UsageApi(crate::usage_api::ApiAnswer {
            at_unix: unix_now(),
            result,
            retry_unix,
        }));
}

/// Rule 1408: off by default, so nothing asks the account; on, it asks only while the card shows.
#[test]
fn the_account_source_is_off_by_default_and_runs_only_while_the_card_shows() {
    use flare_settings::quick_view::{quickview_api, set_quickview_api};
    let f = live_side();
    assert!(!quickview_api(&f.prefs));
    assert!(!api_running(&f), "off by default: no worker");
    assert!(
        f.h.comp.get_quick_account_link(),
        "the popover offers the account while it is off"
    );
    assert_eq!(f.h.comp.get_quick_problem().as_str(), "");
    set_quickview_api(&f.prefs, true);
    f.ctl.borrow_mut().refresh();
    assert!(api_running(&f));
    assert!(!f.h.comp.get_quick_account_link());
    assert_eq!(
        f.h.comp.get_quick_source().as_str(),
        "Asking your Claude account."
    );
    set_quickview_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!api_running(&f), "the card is gone");
    set_quickview_on(&f.prefs, true);
    set_tab_layout(&f.prefs, TabLayout::Horizontal);
    f.ctl.borrow_mut().refresh();
    assert!(!api_running(&f), "no sidebar");
    set_tab_layout(&f.prefs, TabLayout::Vertical);
    f.ctl.borrow_mut().refresh();
    assert!(api_running(&f));
    set_quickview_api(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert!(!api_running(&f), "switched off");
}

/// Rule 1411: an account reading fills the limits like a status line's and the newest source is named.
#[test]
fn an_account_reading_shows_on_the_card_and_the_newest_source_wins() {
    use flare_settings::quick_view::set_quickview_api;
    let f = live_side();
    set_quickview_api(&f.prefs, true);
    f.ctl.borrow_mut().refresh();
    let now = unix_now();
    answer(
        &f,
        Ok(Report {
            five_hour: None,
            weekly: Some(Limit {
                used: 5.0,
                resets_at: now + 86_400,
            }),
            context: None,
        }),
        now + 120,
    );
    assert_eq!(values(&f), vec!["\u{2013}", "5%", "\u{2013}"]);
    assert_eq!(
        f.h.comp.get_quick_source().as_str(),
        "From your Claude account, just now"
    );
    assert!(!f.h.comp.get_quick_link(), "a reading: no setup link");
    let id = f.ctl.borrow().front_id().unwrap();
    report(
        &f,
        &id,
        Report {
            five_hour: Some(Limit {
                used: 62.0,
                resets_at: now + 7800,
            }),
            weekly: Some(Limit {
                used: 6.0,
                resets_at: now + 86_400,
            }),
            context: Some(41.0),
        },
    );
    assert_eq!(values(&f), vec!["62%", "6%", "41%"]);
    assert_eq!(
        f.h.comp.get_quick_source().as_str(),
        "From the status line, just now"
    );
}

/// Rule 1410 and 1411: a failed try says why on its own line; an answer after the switch went off is dropped.
#[test]
fn a_failed_try_says_why_and_a_late_answer_is_dropped() {
    use crate::usage_api::Failure;
    use flare_settings::quick_view::set_quickview_api;
    let f = live_side();
    set_quickview_api(&f.prefs, true);
    f.ctl.borrow_mut().refresh();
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
    assert_eq!(f.h.comp.get_quick_source().as_str(), "No limits yet.");
    assert!(f.h.comp.get_quick_link(), "no reading yet: the setup link");
    answer(&f, Err(Failure::NoLogin), retry);
    assert_eq!(
        f.h.comp.get_quick_problem().as_str(),
        "Not signed in to Claude Code."
    );
    set_quickview_api(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    assert_eq!(f.h.comp.get_quick_problem().as_str(), "", "off: no problem");
    let now = unix_now();
    answer(
        &f,
        Ok(Report {
            five_hour: None,
            weekly: Some(Limit {
                used: 5.0,
                resets_at: now + 86_400,
            }),
            context: None,
        }),
        now,
    );
    assert_eq!(
        f.ctl.borrow().usage.limits_at(),
        None,
        "a late answer is dropped"
    );
}

/// Rule 1408: "Read from your account" switches the source on (the person asked) and keeps the popover open.
#[test]
fn read_from_your_account_switches_the_source_on() {
    use flare_settings::quick_view::quickview_api;
    let f = live_side();
    f.ctl.borrow_mut().quick_clicked();
    assert!(f.h.comp.get_quick_open());
    f.ctl.borrow_mut().quick_account_clicked();
    assert!(quickview_api(&f.prefs));
    assert!(api_running(&f));
    assert!(f.h.comp.get_quick_open(), "the popover stays open");
    assert!(!f.h.comp.get_quick_account_link());
}
