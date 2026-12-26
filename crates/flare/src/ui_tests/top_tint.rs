//! A plugin's tint of the top bar (`chrome.tint`, rule 1680) and a labelled top-bar button (rule 1681), headless: the
//! whole title row takes the fill with tabs and without, on the stock, Paper and Tokyo Night themes, its window
//! buttons wear inks that read on it, a theme change paints the tint again, and a labelled button is wider than an icon
//! chip, shows its words, asks for no tooltip, and is filled with the bar's ink when checked on a tint.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{Global, ModelRc, VecModel};

use crate::menus_ui::{GLYPH_BADGE_PLUS, glyph_path};
use crate::plugin_chrome::{TintColour, paint};
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, BarTint, PluginButton, TabRow, Theme};

const THEMES: [&str; 3] = ["pt-default", "paper", "tokyonight"];

fn rgba(c: slint::Color) -> [u8; 4] {
    [c.red(), c.green(), c.blue(), 255]
}

fn hex(c: slint::Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())
}

fn look(h: &Harness<AppWindow>, id: &str) {
    let l = crate::chrome_apply::look_named(id);
    crate::chrome_apply::apply_chrome(&h.comp, &l);
    h.advance(0);
}

/// The window with three tabs in the sidebar, or with none: the start screen's top row.
fn window(has_tabs: bool, theme: &str) -> Harness<AppWindow> {
    let h = Harness::new(1.0, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    if has_tabs {
        let rows: Vec<TabRow> = (0..3)
            .map(|i| TabRow {
                id: format!("t{i}").into(),
                label: format!("tab {i}").into(),
                kept: true,
                active: i == 1,
                prog: -1.0,
                ..TabRow::default()
            })
            .collect();
        h.comp.set_tab_rows(ModelRc::new(VecModel::from(rows)));
        h.comp.set_has_tabs(true);
    }
    look(&h, theme);
    h
}

/// The most common colour in a box of the frame.
fn ground(f: &Frame, x0: u32, y0: u32, x1: u32, y1: u32) -> [u8; 4] {
    let mut counts: std::collections::HashMap<[u8; 4], u32> = Default::default();
    for y in y0..y1 {
        for x in x0..x1 {
            *counts.entry(f.px(x, y)).or_default() += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).unwrap().0
}

#[test]
fn a_tint_fills_the_whole_title_row_with_tabs_and_without_and_its_inks_read_on_every_theme() {
    for theme in THEMES {
        for has_tabs in [false, true] {
            let h = window(has_tabs, theme);
            let plain = h.render();
            // The empty part of the bar, left of the window buttons.
            let bar_plain = ground(&plain, 620, 4, 700, 30);
            paint(&h.comp, Some(TintColour::Accent));
            h.advance(0);
            let f = h.render();
            let b = BarTint::get(&h.comp);
            assert!(b.get_on());
            let fill = rgba(b.get_fill());
            let accent = Theme::get(&h.comp).get_accent();
            assert_eq!(
                hex(b.get_fill()),
                hex(accent),
                "{theme}: the accent is the fill"
            );
            let got = ground(&f, 620, 4, 700, 30);
            assert!(
                Frame::near(got, fill, 2),
                "{theme} {has_tabs}: bar {got:?}, fill {fill:?}"
            );
            assert!(
                !Frame::near(bar_plain, fill, 8),
                "{theme} {has_tabs}: the plain bar is not the fill"
            );
            // The mark's corner takes the fill too.
            assert!(
                Frame::near(ground(&f, 2, 2, 12, 34), fill, 2),
                "{theme} {has_tabs}: the mark's corner"
            );
            // The window buttons are drawn in the ink picked on the fill.
            let ink = rgba(b.get_ink());
            let x0 = h.comp.get_title_buttons_x() as u32;
            let inked = f.count_where(x0, 4, 1000, 32, |p| Frame::near(p, ink, 40));
            assert!(
                inked > 20,
                "{theme} {has_tabs}: window buttons in the ink ({inked} px)"
            );
            let r = flare_theme::ansi::contrast_ratio(&hex(b.get_ink()), &hex(b.get_fill()));
            assert!(r >= 4.5, "{theme}: ink {r:.2}");
            // The body under the bar keeps the theme's own colours.
            let body = ground(&f, 600, 300, 700, 400);
            assert!(
                !Frame::near(body, fill, 8),
                "{theme} {has_tabs}: the body is not tinted"
            );
            // No tint: the bar is the theme's again.
            paint(&h.comp, None);
            h.advance(0);
            let back = ground(&h.render(), 620, 4, 700, 30);
            assert!(
                Frame::near(back, bar_plain, 2),
                "{theme} {has_tabs}: plain again"
            );
        }
    }
}

#[test]
fn a_theme_change_paints_the_tint_again_with_the_new_themes_colours() {
    let h = window(false, "pt-default");
    paint(&h.comp, Some(TintColour::Accent));
    h.advance(0);
    let stock = hex(BarTint::get(&h.comp).get_fill());
    look(&h, "paper");
    let b = BarTint::get(&h.comp);
    assert!(b.get_on());
    assert_eq!(hex(b.get_fill()), hex(Theme::get(&h.comp).get_accent()));
    assert_ne!(
        hex(b.get_fill()),
        stock,
        "Paper's accent is not the stock one"
    );
}

fn labelled(checked: bool) -> Vec<PluginButton> {
    vec![PluginButton {
        cmd: glyph_path(GLYPH_BADGE_PLUS).into(),
        letter: "G".into(),
        tip: "Game mode: Game".into(),
        checked,
        enabled: true,
        label: "Game".into(),
    }]
}

/// Rule 1681: a labelled button's words stop at 120 px (cut with an ellipsis), so three plugins with long titles (80
/// characters each is allowed) never push the tabs off the bar.
#[test]
fn long_labels_are_cut_so_the_tabs_keep_their_room() {
    for has_tabs in [false, true] {
        let h = window(has_tabs, "pt-default");
        let long: Vec<PluginButton> = (0..3)
            .map(|i| PluginButton {
                label: format!("{i} {}", "Words ".repeat(13)).into(),
                ..labelled(false).remove(0)
            })
            .collect();
        h.comp
            .set_plugin_top_buttons(ModelRc::new(VecModel::from(long)));
        h.advance(0);
        let w = h.comp.get_plugin_bar_w();
        // Three chips of 7 + 14 + 5 + 120 + 9 px, 4 px apart, and the 10 px gap.
        let most = 3.0 * (7.0 + 14.0 + 5.0 + 120.0 + 9.0) + 2.0 * 4.0 + 10.0;
        assert!(w <= most + 1.0, "{has_tabs}: {w} > {most}");
    }
}

#[test]
fn a_labelled_button_is_wider_shows_its_words_and_asks_for_no_tooltip() {
    for has_tabs in [false, true] {
        let h = window(has_tabs, "pt-default");
        let tips: Rc<RefCell<Vec<String>>> = Rc::default();
        {
            let t = tips.clone();
            h.comp
                .on_tip_request(move |s, _, _, _, _, _| t.borrow_mut().push(s.to_string()));
        }
        let mut icon = labelled(false);
        icon[0].label = "".into();
        h.comp
            .set_plugin_top_buttons(ModelRc::new(VecModel::from(icon)));
        h.advance(0);
        let icon_w = h.comp.get_plugin_bar_w();
        assert!(
            (icon_w - (26.0 + 10.0)).abs() <= 1.0,
            "{has_tabs}: {icon_w}"
        );
        // An icon chip asks for its tooltip on hover.
        let x = h.comp.get_plugin_bar_x();
        h.move_to(x + 13.0, 18.0);
        h.advance(0);
        assert_eq!(
            tips.borrow().last().map(String::as_str),
            Some("Game mode: Game")
        );
        h.move_to(500.0, 300.0);
        h.advance(0);
        tips.borrow_mut().clear();

        h.comp
            .set_plugin_top_buttons(ModelRc::new(VecModel::from(labelled(false))));
        h.advance(0);
        let w = h.comp.get_plugin_bar_w();
        assert!(w > icon_w + 20.0, "{has_tabs}: words take room ({w})");
        let x = h.comp.get_plugin_bar_x();
        h.move_to(x + 20.0, 18.0);
        h.advance(0);
        assert!(
            tips.borrow().iter().all(|t| t.is_empty()),
            "{has_tabs}: no tooltip for a button with words: {:?}",
            tips.borrow()
        );
        // It still ends clear of the window buttons.
        assert!(x + w <= h.comp.get_title_buttons_x() + 0.5);
        // A click on its words reports the button.
        let clicked = Rc::new(RefCell::new(Vec::new()));
        {
            let c = clicked.clone();
            h.comp
                .on_plugin_top_clicked(move |i| c.borrow_mut().push(i));
        }
        h.click(x + w - 10.0 - 12.0, 18.0);
        assert_eq!(*clicked.borrow(), [0]);
    }
}

#[test]
fn a_checked_labelled_button_on_a_tint_is_filled_with_the_bars_ink() {
    for theme in THEMES {
        let h = window(false, theme);
        paint(&h.comp, Some(TintColour::Accent));
        h.comp
            .set_plugin_top_buttons(ModelRc::new(VecModel::from(labelled(true))));
        h.advance(0);
        h.move_to(500.0, 300.0);
        h.advance(0);
        let f = h.render();
        let b = BarTint::get(&h.comp);
        let (ink, fill) = (rgba(b.get_ink()), rgba(b.get_fill()));
        let x = h.comp.get_plugin_bar_x() as u32;
        let w = (h.comp.get_plugin_bar_w() - 10.0) as u32;
        let inked = f.count_where(x, 8, x + w, 28, |p| Frame::near(p, ink, 30));
        let area = (w * 20) as usize;
        assert!(
            inked * 2 > area,
            "{theme}: the pill is the ink ({inked} of {area})"
        );
        // The words and the icon are in the fill's colour on it.
        let words = f.count_where(x, 8, x + w, 28, |p| Frame::near(p, fill, 40));
        assert!(
            words > 15,
            "{theme}: words in the fill's colour ({words} px)"
        );
        // Unchecked, the pill is outlined only: the bar's fill shows through.
        h.comp
            .set_plugin_top_buttons(ModelRc::new(VecModel::from(labelled(false))));
        h.advance(0);
        let f = h.render();
        let inked = f.count_where(x, 8, x + w, 28, |p| Frame::near(p, ink, 30));
        assert!(
            inked * 4 < area,
            "{theme}: unchecked is not filled ({inked} of {area})"
        );
    }
}
