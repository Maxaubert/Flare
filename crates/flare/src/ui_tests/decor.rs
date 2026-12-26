//! The decor chip on a tab (plugins phase 1), headless: it draws before the end of the tab's card in the sidebar, the
//! name gives way to it, and only its own row changes.

use slint::{ModelRc, VecModel};

use crate::menus_ui::{GLYPH_BADGE_PHONE, glyph_path};
use crate::ui_harness::{Frame, Harness};
use crate::{TabRow, TabSidebarPreview};

/// Three tabs, none in front, with no names (so only the chip inks the middle of a card).
fn rows() -> Vec<TabRow> {
    (0..3)
        .map(|i| TabRow {
            id: format!("t{i}").into(),
            label: "".into(),
            tip: format!("C:\\t{i}").into(),
            kept: true,
            prog: -1.0,
            ..TabRow::default()
        })
        .collect()
}

/// A progress at half and one phone badge.
fn decorate(r: &mut TabRow) {
    r.prog = 0.5;
    r.chip_count = 1;
    r.chip1_cmd = glyph_path(GLYPH_BADGE_PHONE).into();
}

/// The sidebar with these tabs: 220 px wide, the cards at css x 8..212, y 50, 100 and 150, 46 px tall.
fn side(s: f32, rows: Vec<TabRow>) -> Frame {
    let h = Harness::new(s, 700, 500, move || {
        let c = TabSidebarPreview::new().expect("the preview builds");
        c.set_rows(ModelRc::new(VecModel::from(rows)));
        c
    });
    h.advance(0);
    h.render()
}

fn px(s: f32, css: f32) -> u32 {
    (css * s).round() as u32
}

#[test]
fn the_name_gives_way_to_the_pill() {
    let long: slint::SharedString = "abcdefghij".repeat(6).into();
    let mut r = rows();
    r[1].label = long;
    let bare = side(1.0, r.clone());
    decorate(&mut r[1]);
    let f = side(1.0, r);
    let ink = |f: &Frame, x0: u32, x1: u32| {
        let card = f.px(100, 102);
        f.count_where(x0, 101, x1, 145, |p| !Frame::near(p, card, 3))
    };
    // The name starts at 8 + 56 = 64. Without the pill its box ends 8 + 18 + 10 px before the card's right edge (212),
    // at 176: past where the pill will stand.
    assert!(ink(&bare, 128, 140) > 0, "the bare name is that long");
    // The pill (18 + 3 + 14 px of chips and two 4 px pads: 43) ends 8 + 18 + 6 px before the edge, so it starts at 137
    // and its first ink at 141; the name's box ends 10 px before it, at 127.
    assert_eq!(ink(&f, 128, 140), 0, "the name crossed into the pill");
    assert!(ink(&f, 64, 127) > 0, "the name is still drawn");
    assert!(ink(&f, 141, 177) > 0, "the pill is drawn");
}

#[test]
fn a_sidebar_row_draws_its_chips_and_only_that_row_changes() {
    let drawn = |decorated: bool| {
        let mut r = rows();
        for row in &mut r {
            row.label = "api".into();
            row.folder = "~\\api".into();
        }
        if decorated {
            decorate(&mut r[2]);
        }
        side(1.0, r)
    };
    let (a, b) = (drawn(false), drawn(true));
    let mut changed: Option<(u32, u32, u32, u32)> = None;
    for y in 0..a.h {
        for x in 0..a.w {
            if !Frame::near(a.px(x, y), b.px(x, y), 3) {
                changed = Some(match changed {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    let (x0, y0, x1, y1) = changed.expect("the decorated row changed");
    // One pill with both chips (35 px of ink, no ring) on one row (20 px), inside the 220 px sidebar.
    assert!((x1 + 1 - x0).abs_diff(35) <= 3, "{x0}..{x1}");
    assert!(y1 + 1 - y0 <= 22, "{y0}..{y1}");
    assert!(y0 >= 150 && y1 < 196, "on its own card: {y0}..{y1}");
    assert!(x1 < 220, "right of the sidebar: {x1}");
}

/// Every badge glyph draws at its full size (14 px, stroke 1.8) at every scaling: the box is grown by one stroke
/// and moved back by half, as every stroked glyph's is (`icons_tabs.rs`). The scan in `icons_misc.rs` lists it.
#[test]
fn every_badge_glyph_draws_at_full_size_at_every_scale() {
    use super::icons_tabs::{Ink, expected_extent_px, ink_edges};
    const ACCENT_HI: [f32; 3] = [246.0, 162.0, 91.0];
    let one = |s: f32, cmd: &str| {
        let mut r = rows();
        r[1].chip_count = 1;
        r[1].chip1_cmd = cmd.into();
        r[1].chip1_tone = 1;
        side(s, r)
    };
    for s in crate::ui_harness::SCALES {
        for icon in flare_ctl::decor::BADGE_ICONS {
            let cmd = glyph_path(crate::menus_ui::badge_glyph(icon).expect("a built-in badge"));
            let f = one(s, cmd);
            // The one 14 px glyph on card 1 (css y 100..146): css x 162..176, y 116..130, on the bare card.
            let region = (px(s, 156.0), px(s, 104.0), px(s, 182.0), px(s, 142.0));
            let bg = f.px(region.0, region.1);
            let got = ink_edges(&f, region, &Ink::new(bg, ACCENT_HI))
                .unwrap_or_else(|| panic!("{icon} at {s} is drawn"));
            let want = expected_extent_px(cmd, 14.0, 24.0, 1.8 * 14.0 / 24.0, s);
            let (w, h) = (got.2 - got.0, got.3 - got.1);
            assert!(
                (w - want.0).abs() <= 1.0,
                "{icon} at {s}: width {w}, want {}",
                want.0
            );
            assert!(
                (h - want.1).abs() <= 1.0,
                "{icon} at {s}: height {h}, want {}",
                want.1
            );
        }
    }
}
