//! Tab and Shift+Tab walk every settings page's controls in row order (rule 1805); headless only.
//!
//! The walk reads the window's real keyboard focus (Slint's focus item, through the private API the app already uses
//! for the mouse cursor) and maps it to the row it is drawn in. What each row should give is worked out from the row's
//! own data (its kind, buttons and state), never from where the focus went.

use slint::platform::Key;
use slint::private_unstable_api::re_exports::{LogicalPoint, WindowInner};
use slint::{ComponentHandle, Model};

use super::settings_flows::{Fx, fx_at};
use crate::ui_harness::SCALES;
use crate::{BlockKind, SetKind, SetRow};

/// The focus item's box in the window (x, y, width, height), or None.
pub(super) fn focus_box(f: &Fx) -> Option<(f32, f32, f32, f32)> {
    let inner = WindowInner::from_pub(f.h.comp.window());
    let item = inner.focus_item.borrow().upgrade()?;
    let g = item.geometry();
    let p = item.map_to_window(LogicalPoint::new(g.origin.x, g.origin.y));
    Some((p.x, p.y, g.width(), g.height()))
}

/// One place the keys stopped: the row it is in ("action:<section>" for a heading's action, such as Reset all) and where it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stop {
    pub(super) row: String,
    pub(super) x: i32,
    y: i32,
}

pub(super) fn tab(f: &Fx, back: bool) {
    if back {
        f.h.key_with(true, false, &char::from(Key::Tab).to_string());
    } else {
        f.h.key_text(&char::from(Key::Tab).to_string());
    }
    f.pump();
    f.h.advance(0);
}

/// Where the Settings frame sits in the window. The Find field's Tab goes to the rail's first page, whose box starts
/// at x 12 and at the rail item's y.
pub(super) fn origin(f: &Fx) -> (f32, f32) {
    f.h.comp.invoke_settings_focus_find();
    f.h.advance(0);
    tab(f, false);
    let (x, y, _, h) = focus_box(f).expect("the rail's first page has the keys");
    assert!(
        (h - 36.0).abs() < 0.5,
        "the Find field's Tab reached a rail item"
    );
    let rail0 = f.b().get_rail().row_data(0).expect("a rail");
    (x - 12.0, y - rail0.y)
}

/// The pane's stop the keys are at, or None when they are outside the pane (the rail, the Find field, the window).
pub(super) fn stop(f: &Fx, o: (f32, f32)) -> Option<Stop> {
    let (x, y, w, h) = focus_box(f)?;
    let (px, py) = (x - o.0, y - o.1);
    let pane_x = 1000.0 - f.b().get_pane_w();
    if w <= 0.0 || px + w / 2.0 < pane_x {
        return None;
    }
    // Every stop is wholly in view: the pane scrolled to it (the pane is the window's 640 high).
    assert!(
        py >= -0.5 && py + h <= 640.5,
        "a stop at y {py} (height {h}) is out of view"
    );
    let cy = py + h / 2.0 + f.b().get_scroll_y();
    let mut row = format!("? at {cy}");
    for s in f.sections() {
        if cy >= s.title_y && cy < s.panel_y {
            row = format!("action:{}", s.id);
        }
        for r in s.rows.iter() {
            let top = s.panel_y + r.y;
            if cy >= top && cy < top + r.h + 1.0 {
                row = r.id.to_string();
            }
        }
    }
    Some(Stop {
        row,
        x: px.round() as i32,
        y: cy.round() as i32,
    })
}

/// How many stops a row gives, from its data.
fn stops_of(r: &SetRow) -> usize {
    let buttons = r.buttons.row_count() + r.lead_buttons.row_count();
    match r.block {
        BlockKind::Row => {
            let control = match r.kind {
                SetKind::Switch | SetKind::Select | SetKind::Slider => 1,
                SetKind::Segmented | SetKind::Icons => r.options.row_count(),
                // The code field and its swatch come before the menu while Custom is picked.
                SetKind::ColourMenu => {
                    1 + 2 * usize::from(r.value == "custom") + usize::from(r.reset)
                }
                SetKind::Colour => 2 + usize::from(r.reset),
                SetKind::Key => 1 + usize::from(r.reset && !r.capturing),
                SetKind::Mic => 2,
                SetKind::Stepper => 3,
                SetKind::Text => usize::from(!r.off),
                SetKind::None => usize::from(r.tap && !r.off && buttons == 0),
                SetKind::Pill => 0,
            };
            control + buttons
        }
        BlockKind::Tick => usize::from(!r.off),
        BlockKind::Slint | BlockKind::Machine => 1,
        // The terminal preview's four tabs: Code, PowerShell, Git and Claude (rule 1808).
        BlockKind::TermPreview => 4,
        // The avatar, the sign in button, the menu; "No account" has only its button. Asking, Cancel and Remove.
        BlockKind::Account if r.testing => 2,
        BlockKind::Account => 2 * usize::from(!r.off) + usize::from(!r.button_title.is_empty()),
        _ => buttons,
    }
}

/// The stops a page should give, in order: (row or "action:<section>", how many).
fn expected(f: &Fx) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for s in f.sections() {
        if !s.action_label.is_empty() && s.action_on {
            out.push((format!("action:{}", s.id), 1));
        }
        for r in s.rows.iter() {
            let n = stops_of(&r);
            if n > 0 {
                out.push((r.id.to_string(), n));
            }
        }
    }
    out
}

/// The rows in the order the stops met them, each with its count.
fn runs(stops: &[Stop]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for s in stops {
        match out.last_mut() {
            Some((row, n)) if *row == s.row => *n += 1,
            _ => out.push((s.row.clone(), 1)),
        }
    }
    out
}

/// Puts the keys on the rail's last page (About), just before the pane in the window's Tab order.
pub(super) fn to_rail_end(f: &Fx, o: (f32, f32)) {
    let last = f.b().get_rail().row_count() - 1;
    f.h.comp.invoke_settings_focus_rail(last as i32);
    f.h.advance(0);
    assert!(stop(f, o).is_none(), "the walk starts on the rail");
}

/// Tabs from the rail's end into the pane and on until the keys leave it; the stops met in the pane.
pub(super) fn walk_forward(f: &Fx, o: (f32, f32)) -> Vec<Stop> {
    to_rail_end(f, o);
    let mut stops: Vec<Stop> = Vec::new();
    for _ in 0..400 {
        tab(f, false);
        match stop(f, o) {
            Some(s) => {
                assert!(
                    !stops.contains(&s),
                    "Tab came back to a stop it had passed: {s:?} after {stops:?}"
                );
                stops.push(s);
            }
            None => return stops,
        }
    }
    panic!("Tab never left the pane: {stops:?}");
}

/// Walks one page both ways: Tab from the rail meets each control of each row once, in row order, every one in view,
/// then leaves the pane; Shift+Tab from there meets the same stops backwards and leaves the pane for the rail.
fn check_page(f: &Fx, o: (f32, f32), p: &str) {
    f.page(p);
    f.quiet();
    let want = expected(f);
    let stops = walk_forward(f, o);
    assert_eq!(
        runs(&stops),
        want,
        "{p}: the stops Tab met, row by row, against what the rows hold"
    );
    let Some(last) = stops.last().cloned() else {
        return;
    };
    // The keys left the pane; Shift+Tab brings them back to the last stop, then walks the rest backwards.
    let mut back = Vec::new();
    for _ in 0..stops.len() {
        tab(f, true);
        back.push(
            stop(f, o)
                .unwrap_or_else(|| panic!("{p}: Shift+Tab left the pane early after {back:?}")),
        );
    }
    assert_eq!(
        back[0].row, last.row,
        "{p}: Shift+Tab came back to the last stop"
    );
    back.reverse();
    // Shift+Tab scrolls the pane the other way, so a stop is matched by its row and x.
    let key = |s: &Stop| (s.row.clone(), s.x);
    assert_eq!(
        back.iter().map(key).collect::<Vec<_>>(),
        stops.iter().map(key).collect::<Vec<_>>(),
        "{p}: Shift+Tab met the stops in reverse"
    );
    tab(f, true);
    assert!(
        stop(f, o).is_none(),
        "{p}: Shift+Tab from the first stop leaves the pane for the rail"
    );
}

/// Rule 1805: every page, then the states that bring more controls: the Tabs page's colour rows (the Bar indicator),
/// and on Appearance the tick lines (Git info on) and a lit Reset all.
fn tab_walks_every_page_in_row_order_at(f: &Fx) {
    let o = origin(f);
    let pages: Vec<String> = f.b().get_rail().iter().map(|r| r.id.to_string()).collect();
    for p in &pages {
        check_page(f, o, p);
    }
    f.b()
        .invoke_row_choose("agent-indicator".into(), "minimal".into());
    f.pump();
    check_page(f, o, "tabs");
    assert!(
        expected(f).iter().any(|(r, _)| r == "agent-color"),
        "the colour rows were walked"
    );
    f.b().invoke_row_switch("git-info".into(), true);
    f.pump();
    f.event(flare_settings::actions::Event::Choose {
        row: "window-accent".into(),
        option: "blue".into(),
    });
    check_page(f, o, "appearance");
    let want = expected(f);
    assert!(
        want.iter().any(|(r, _)| r.starts_with("action:"))
            && want.iter().any(|(r, _)| r == "git-push"),
        "a lit Reset all and the tick lines were walked: {want:?}"
    );
    // The person's own words: two buttons a word, then the row that adds one while dictation is on.
    f.prefs.set("flare.dictation.words", TWO_WORDS);
    for (on, add) in [("0", 0), ("1", 1)] {
        f.prefs.set("flare.dictation.enabled", on);
        f.pump();
        check_page(f, o, "dictation");
        let want = expected(f);
        let stops = |row: &str| want.iter().find(|(r, _)| r == row).map_or(0, |(_, n)| *n);
        assert_eq!(stops("dictation-word:github"), 2, "{want:?}");
        assert_eq!(stops("dictation-word:kari"), 2, "{want:?}");
        assert_eq!(stops("dictation-words"), add, "{want:?}");
    }
}

const TWO_WORDS: &str = r#"[{"word":"GitHub","sounds":["git hub"]},{"word":"Kari","sounds":[]}]"#;

#[test]
fn tab_walks_every_page_in_row_order() {
    for s in [SCALES[0], SCALES[2], SCALES[5]] {
        tab_walks_every_page_in_row_order_at(&fx_at(s));
    }
}

/// Rule 1805: a linked machine's menu button and an account's avatar, buttons and menu are Tab stops too, in row order.
#[test]
fn machine_and_account_rows_take_the_keys_in_row_order() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, PoisonError};

    let f = fx_at(1.0);
    let post: crate::appctl::Post = {
        let q = Arc::clone(&f.q);
        Arc::new(move |m| {
            q.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(m);
        })
    };
    let io = crate::machines_page::fake::FakeIo::default();
    *io.list.lock().unwrap_or_else(PoisonError::into_inner) = vec![crate::machines::Machine {
        id: "mac".into(),
        name: "Mac Mini".into(),
        ssh: "mini".into(),
        flare: "flare".into(),
        ..Default::default()
    }];
    f.ctl
        .borrow_mut()
        .set_machines(crate::machines_page::MachinesPage::new(
            Arc::new(io),
            post.clone(),
        ));
    let aio = Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        aio, post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // The hub's answers come to the window as their own messages: they go to the hub, the rest to Settings.
    while !hub.borrow().loaded() {
        assert!(std::time::Instant::now() < end, "the accounts were read");
        std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: test code only
        let msgs: Vec<crate::appctl::UiMsg> =
            f.q.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drain(..)
                .collect();
        for m in msgs {
            match m {
                crate::appctl::UiMsg::Accounts(m) => {
                    hub.borrow_mut().on_msg(m);
                }
                crate::appctl::UiMsg::Settings(m) => f.ctl.borrow_mut().on_msg(m),
                _ => {}
            }
        }
    }
    f.ctl.borrow_mut().accounts_changed();
    let o = origin(&f);
    for (p, block) in [
        ("machines", BlockKind::Machine),
        ("accounts", BlockKind::Account),
    ] {
        f.page(p);
        f.quiet();
        assert!(
            f.sections()
                .iter()
                .any(|s| s.rows.iter().any(|r| r.block == block)),
            "{p} shows a {block:?} row"
        );
        check_page(&f, o, p);
        check_looks(&f, o, p);
    }
}

/// Rule 1805: a change made by the keys rebuilds the page, and the keys stay where they were, so the next Tab goes on
/// to the next control (it used to start over from the top of the window).
#[test]
fn the_keys_stay_put_through_the_rebuild_a_change_makes() {
    let f = fx_at(1.0);
    let o = origin(&f);
    f.page("terminal");
    f.quiet();
    let stops = walk_forward(&f, o);
    let switches: Vec<String> = f
        .sections()
        .iter()
        .flat_map(|s| s.rows.iter().collect::<Vec<_>>())
        .filter(|r| r.block == BlockKind::Row && r.kind == SetKind::Switch && !r.off)
        .map(|r| r.id.to_string())
        .collect();
    let first = stops
        .iter()
        .position(|s| switches.contains(&s.row))
        .expect("the page has a switch");
    // Tab to that switch, press Space (the page is rebuilt), then Tab once more.
    to_rail_end(&f, o);
    for _ in 0..=first {
        tab(&f, false);
    }
    assert_eq!(stop(&f, o).map(|s| s.row), Some(stops[first].row.clone()));
    let before = f.ctl.borrow().rebuilds;
    f.h.key_text(" ");
    f.pump();
    f.h.advance(0);
    assert!(
        f.ctl.borrow().rebuilds > before,
        "the switch's change rebuilt the page"
    );
    assert_eq!(
        stop(&f, o).map(|s| s.row),
        Some(stops[first].row.clone()),
        "the switch still has the keys after the rebuild"
    );
    tab(&f, false);
    assert_eq!(
        stop(&f, o).map(|s| s.row),
        Some(stops[first + 1].row.clone()),
        "Tab goes on to the next control"
    );
}

/// Rule 1822: the Find field and the rail's first page are neighbours both ways, so Shift+Tab goes on inside Settings
/// (it used to leave the first page for a zero-size stop in the window's top row), and from the field to the page's
/// last control.
#[test]
fn shift_tab_from_the_first_page_goes_to_the_find_field_and_on_to_the_page() {
    let f = fx_at(1.0);
    let o = origin(&f);
    f.page("terminal");
    f.quiet();
    let last = walk_forward(&f, o).pop().expect("the page has controls");
    let after = focus_box(&f);
    f.h.comp.invoke_settings_focus_find();
    f.h.advance(0);
    let find = focus_box(&f).expect("the Find field has the keys");
    assert_eq!(after, Some(find), "Tab from the last control goes to Find");
    // Forward and back again.
    tab(&f, false);
    assert_ne!(focus_box(&f), Some(find), "Tab left the field");
    // With Ctrl held it is another key (the previous tab's), so the keys stay on the page.
    let first_page = focus_box(&f);
    f.h.key_with(true, true, &char::from(Key::Tab).to_string());
    f.h.advance(0);
    assert_eq!(focus_box(&f), first_page, "Ctrl+Shift+Tab moves nothing");
    tab(&f, true);
    assert_eq!(
        focus_box(&f),
        Some(find),
        "Shift+Tab from the first page goes back to the Find field"
    );
    // The keys typed now land in the field.
    f.h.key_text("z");
    f.pump();
    assert_eq!(f.b().get_find_text().as_str(), "z");
    f.h.key_text(&char::from(Key::Backspace).to_string());
    f.pump();
    f.quiet();
    tab(&f, true);
    assert_eq!(
        stop(&f, o).map(|s| s.row),
        Some(last.row),
        "Shift+Tab from the field goes to the page's last control"
    );
    // From another page of the rail, Shift+Tab goes to the page above it.
    f.h.comp.invoke_settings_focus_rail(0);
    f.h.advance(0);
    let first = focus_box(&f);
    f.h.comp.invoke_settings_focus_rail(1);
    f.h.advance(0);
    tab(&f, true);
    assert_eq!(focus_box(&f), first, "the second page goes to the first");
}

/// Every stop Tab reaches on the page draws its focus look (a ring, an edge or the row's fill): the stop's box, with
/// 4 px round it, is drawn otherwise once the keys go to the Find field (which leaves the pane where it is).
fn check_looks(f: &Fx, o: (f32, f32), p: &str) {
    f.page(p);
    f.quiet();
    let n = walk_forward(f, o).len();
    for k in 1..=n {
        to_rail_end(f, o);
        for _ in 0..k {
            tab(f, false);
        }
        let at = stop(f, o).expect("a stop in the pane");
        let (x, y, w, h) = focus_box(f).expect("a focus");
        let on = f.h.render();
        f.h.comp.invoke_settings_focus_find();
        f.h.advance(0);
        let off = f.h.render();
        let (x0, y0) = ((x - 4.0).max(0.0) as u32, (y - 4.0).max(0.0) as u32);
        let (x1, y1) = ((x + w + 4.0) as u32, (y + h + 4.0) as u32);
        let mut changed = 0;
        for yy in y0..y1.min(on.h) {
            for xx in x0..x1.min(on.w) {
                if on.px(xx, yy) != off.px(xx, yy) {
                    changed += 1;
                }
            }
        }
        assert!(changed > 0, "{p}: stop {k} ({at:?}) draws no focus");
    }
}

/// Rule 1805: every stop Tab reaches draws its focus, on every page and in the states with more controls.
#[test]
fn every_stop_tab_reaches_draws_its_focus() {
    let f = fx_at(1.0);
    let o = origin(&f);
    let pages: Vec<String> = f.b().get_rail().iter().map(|r| r.id.to_string()).collect();
    for p in &pages {
        check_looks(&f, o, p);
    }
    f.b()
        .invoke_row_choose("agent-indicator".into(), "minimal".into());
    f.pump();
    check_looks(&f, o, "tabs");
    f.b().invoke_row_switch("git-info".into(), true);
    f.pump();
    f.event(flare_settings::actions::Event::Choose {
        row: "window-accent".into(),
        option: "blue".into(),
    });
    check_looks(&f, o, "appearance");
    f.prefs.set("flare.dictation.words", TWO_WORDS);
    f.prefs.set("flare.dictation.enabled", "1");
    f.pump();
    check_looks(&f, o, "dictation");
}
