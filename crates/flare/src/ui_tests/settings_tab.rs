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
fn focus_box(f: &Fx) -> Option<(f32, f32, f32, f32)> {
    let inner = WindowInner::from_pub(f.h.comp.window());
    let item = inner.focus_item.borrow().upgrade()?;
    let g = item.geometry();
    let p = item.map_to_window(LogicalPoint::new(g.origin.x, g.origin.y));
    Some((p.x, p.y, g.width(), g.height()))
}

/// One place the keys stopped: the row it is in ("save:<section>" for a heading's Save) and where it is drawn.
#[derive(Clone, Debug, PartialEq)]
struct Stop {
    row: String,
    x: i32,
    y: i32,
}

fn tab(f: &Fx, back: bool) {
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
fn origin(f: &Fx) -> (f32, f32) {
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
fn stop(f: &Fx, o: (f32, f32)) -> Option<Stop> {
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
            row = format!("save:{}", s.id);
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
                SetKind::ColourMenu => 1 + 2 * usize::from(r.value == "custom"),
                SetKind::Colour => 2 + usize::from(r.reset),
                SetKind::Key => 1 + usize::from(r.reset && !r.capturing),
                SetKind::Mic => 2,
                SetKind::Stepper => 3,
                SetKind::Text => usize::from(!r.off),
                SetKind::Save => usize::from(r.save_dirty),
                SetKind::None => usize::from(r.tap && !r.off && buttons == 0),
                SetKind::Pill => 0,
            };
            control + buttons
        }
        BlockKind::Tick => usize::from(!r.off),
        BlockKind::Slint | BlockKind::Machine => 1,
        _ => buttons,
    }
}

/// The stops a page should give, in order: (row or "save:<section>", how many).
fn expected(f: &Fx) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for s in f.sections() {
        if s.action_save && s.action_dirty {
            out.push((format!("save:{}", s.id), 1));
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
fn to_rail_end(f: &Fx, o: (f32, f32)) {
    let last = f.b().get_rail().row_count() - 1;
    f.h.comp.invoke_settings_focus_rail(last as i32);
    f.h.advance(0);
    assert!(stop(f, o).is_none(), "the walk starts on the rail");
}

/// Tabs from the rail's end into the pane and on until the keys leave it; the stops met in the pane.
fn walk_forward(f: &Fx, o: (f32, f32)) -> Vec<Stop> {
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

/// Rule 1805: on every page, Tab from the rail meets each control of each row once, in row order, every one in view,
/// then leaves the pane; Shift+Tab from there meets the same stops backwards and leaves the pane for the rail.
fn tab_walks_every_page_in_row_order_at(f: &Fx) {
    let o = origin(f);
    let pages: Vec<String> = f.b().get_rail().iter().map(|r| r.id.to_string()).collect();
    for p in pages {
        f.page(&p);
        f.quiet();
        let want = expected(f);
        let stops = walk_forward(f, o);
        assert_eq!(
            runs(&stops),
            want,
            "{p}: the stops Tab met, row by row, against what the rows hold"
        );
        let Some(last) = stops.last().cloned() else {
            continue;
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
}

#[test]
fn tab_walks_every_page_in_row_order() {
    for s in [SCALES[0], SCALES[2], SCALES[5]] {
        tab_walks_every_page_in_row_order_at(&fx_at(s));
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

/// Rule 1805: every stop Tab reaches draws its focus look (a ring, an edge or the row's fill): the stop's box, with
/// 4 px round it, is drawn otherwise once the keys go to the Find field (which leaves the pane where it is).
#[test]
fn every_stop_tab_reaches_draws_its_focus() {
    let f = fx_at(1.0);
    let o = origin(&f);
    let pages: Vec<String> = f.b().get_rail().iter().map(|r| r.id.to_string()).collect();
    for p in pages {
        f.page(&p);
        f.quiet();
        let n = walk_forward(&f, o).len();
        for k in 1..=n {
            to_rail_end(&f, o);
            for _ in 0..k {
                tab(&f, false);
            }
            let at = stop(&f, o).expect("a stop in the pane");
            let (x, y, w, h) = focus_box(&f).expect("a focus");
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
}
