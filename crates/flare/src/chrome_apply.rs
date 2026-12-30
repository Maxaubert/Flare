//! AppliedLook written into the Slint Theme global and the grid (Task 23).
//! Source: PT `src/renderer/src/lib/paintChrome.ts` (the setters) and `core/renderer/components/TerminalPanel.tsx`
//! (the grid's palette and ground). Colours come from `flare-theme` as strings; this file turns them into
//! Slint colours and the grid's palette once, at the edge.

// The look controller (Task 26) calls these; until it lands they are reached from the tests only.
#![allow(dead_code)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use flare_render::color::{Palette, Rgba};
use flare_theme::ansi::normalize_color;
use flare_theme::colour_contrast::{composite, legible_on_strict};
use flare_theme::look::AppliedLook;
use flare_theme::resolve::TermTheme;
use slint::{Color, Global};

use crate::host::GridHost;
use crate::{AppWindow, CodeInk, ConvoInk, Motion, Theme};

/// (`--p-` token, Slint property, its setter, its getter), in `CHROME_COLOUR_TOKENS` order.
macro_rules! token_table {
    ($( ($tok:literal, $prop:literal, $set:ident, $get:ident) ),* $(,)?) => {
        /// Every chrome token and the Slint property that carries it (PT's `--p-` names, one to one).
        pub const TOKEN_TABLE: [(&str, &str); 31] = [ $( ($tok, $prop) ),* ];

        /// Writes every token: `value(token)` gives the colour string of each one.
        fn set_tokens(theme: &Theme<'_>, value: &dyn Fn(&str) -> Color) {
            $( theme.$set(value($tok)); )*
        }

        /// Reads every token back as the Slint property holds it (tests).
        #[cfg(test)]
        fn read_tokens(theme: &Theme<'_>) -> Vec<(&'static str, Color)> {
            vec![ $( ($tok, theme.$get()) ),* ]
        }
    };
}

token_table! {
    ("--p-bg", "ground", set_ground, get_ground),
    ("--p-bg-solid", "ground-solid", set_ground_solid, get_ground_solid),
    ("--p-side", "side", set_side, get_side),
    ("--p-side-flat", "side-flat", set_side_flat, get_side_flat),
    ("--p-secondary", "secondary", set_secondary, get_secondary),
    ("--p-title", "title", set_title, get_title),
    ("--p-tabs", "tabs", set_tabs, get_tabs),
    ("--p-tab-active", "tab-active", set_tab_active, get_tab_active),
    ("--p-text", "text", set_text, get_text),
    ("--p-text-soft", "text-soft", set_text_soft, get_text_soft),
    ("--p-dim", "dim", set_dim, get_dim),
    ("--p-dim2", "dim2", set_dim2, get_dim2),
    ("--p-accent", "accent", set_accent, get_accent),
    ("--p-accent-solid", "accent-solid", set_accent_solid, get_accent_solid),
    ("--p-accent-hi", "accent-hi", set_accent_hi, get_accent_hi),
    ("--p-on-accent", "on-accent", set_on_accent, get_on_accent),
    ("--p-icon", "icon", set_icon, get_icon),
    ("--p-hover", "hover", set_hover, get_hover),
    ("--p-hover-hi", "hover-hi", set_hover_hi, get_hover_hi),
    ("--p-divider", "divider", set_divider, get_divider),
    ("--p-line", "line", set_line, get_line),
    ("--p-track", "track", set_track, get_track),
    ("--p-control", "control", set_control, get_control),
    ("--p-preview", "preview", set_preview, get_preview),
    ("--p-sel-bg", "sel-bg", set_sel_bg, get_sel_bg),
    ("--p-tree-folder", "tree-folder", set_tree_folder, get_tree_folder),
    ("--p-switch-knob", "switch-knob", set_switch_knob, get_switch_knob),
    ("--p-pressed", "pressed", set_pressed, get_pressed),
    ("--p-pressed-ink", "pressed-ink", set_pressed_ink, get_pressed_ink),
    ("--p-side-text", "side-text", set_side_text, get_side_text),
    ("--p-side-dim", "side-dim", set_side_dim, get_side_dim),
}

/// Flare's own inks (`FLARE_EXTRA_TOKENS`, in order) and the Slint property each one drives.
const EXTRA_TABLE: [(&str, &str); 16] = [
    ("--f-secondary-text", "secondary-text"),
    ("--f-secondary-icon", "secondary-icon"),
    ("--f-accent-ink", "accent-ink"),
    ("--f-hover-ink", "hover-ink"),
    ("--f-pressed-ink", "pressed-text"),
    ("--f-track", "track-off"),
    ("--f-warn", "warn"),
    ("--f-danger", "danger"),
    ("--f-surface", "surface"),
    ("--f-surface-hover", "surface-hover"),
    ("--f-surface-band", "surface-band"),
    ("--f-surface-tile", "surface-tile"),
    ("--f-update-run", "update-run"),
    ("--f-update-fill", "update-fill"),
    ("--f-update-bad", "update-bad"),
    ("--f-update-hero", "update-hero"),
];

static WARNED: AtomicBool = AtomicBool::new(false);

/// The text colour of the look last applied (`--p-text`): the close question's names wear it. Empty until
/// the first apply, which reads as the default ink.
static TEXT_INK: Mutex<String> = Mutex::new(String::new());

/// The theme's text colour (`--p-text`) of a look, or M3's default ink when the look names none.
pub fn ink_of(look: &AppliedLook) -> String {
    look.chrome
        .vars
        .get("--p-text")
        .cloned()
        .unwrap_or_else(|| flare_tabs::close_flow::NAME_INK.to_string())
}

/// The theme's text colour for the dialogs that name things (the close question), or M3's default ink
/// before any look has been applied.
pub fn text_ink() -> String {
    let ink = TEXT_INK.lock().map(|s| s.clone()).unwrap_or_default();
    if ink.is_empty() {
        flare_tabs::close_flow::NAME_INK.to_string()
    } else {
        ink
    }
}

/// `#rrggbb` or `#rrggbbaa` to a Slint colour. Anything else logs one error and is transparent.
pub fn colour(hex: &str) -> Color {
    match Rgba::from_hex(hex) {
        Some(c) => Color::from_argb_u8(c.a, c.r, c.g, c.b),
        None => {
            if !WARNED.swap(true, Ordering::Relaxed) {
                log::error!("not a colour: {hex:?}; drawing it transparent");
            }
            Color::from_argb_u8(0, 0, 0, 0)
        }
    }
}

/// Writes the look's 31 chrome tokens, light or dark, into the Slint Theme (the window's clear colour is
/// `--p-bg-solid`, the solid ground).
pub fn apply_chrome(app: &AppWindow, look: &AppliedLook) {
    let theme = Theme::get(app);
    set_tokens(&theme, &|tok| {
        colour(look.chrome.vars.get(tok).map(String::as_str).unwrap_or(""))
    });
    for (tok, name) in EXTRA_TABLE {
        let c = colour(look.chrome.extra.get(tok).map(String::as_str).unwrap_or(""));
        match name {
            "secondary-text" => theme.set_secondary_text(c),
            "secondary-icon" => theme.set_secondary_icon(c),
            "accent-ink" => theme.set_accent_ink(c),
            "hover-ink" => theme.set_hover_ink(c),
            "pressed-text" => theme.set_pressed_text(c),
            "warn" => theme.set_warn(c),
            "danger" => theme.set_danger(c),
            "update-run" => theme.set_update_run(c),
            "update-fill" => theme.set_update_fill(c),
            "update-bad" => theme.set_update_bad(c),
            "update-hero" => theme.set_update_hero(c),
            "surface" => theme.set_surface(c),
            "surface-hover" => theme.set_surface_hover(c),
            "surface-band" => theme.set_surface_band(c),
            "surface-tile" => theme.set_surface_tile(c),
            _ => theme.set_track_off(c),
        }
    }
    theme.set_surface_picked(look.chrome.surface_picked);
    theme.set_light(look.light);
    // The conversation panels' diff inks are the theme's terminal green and red (stage 6).
    let pal = palette_of(&look.term);
    let ink = |c: Rgba| Color::from_argb_u8(255, c.r, c.g, c.b);
    // The terminal's ground: the page behind the grid and the resume skeleton wear it (a picked one shows no seam).
    theme.set_term_ground(ink(pal.bg));
    let diff = ConvoInk::get(app);
    diff.set_added(ink(pal.ansi[2]));
    diff.set_removed(ink(pal.ansi[1]));
    let [added, removed] = sign_inks(look);
    diff.set_added_lit(added);
    diff.set_removed_lit(removed);
    let [keyword, string, number, comment, name] = code_inks(look);
    let code = CodeInk::get(app);
    code.set_keyword(keyword);
    code.set_string(string);
    code.set_number(number);
    code.set_comment(comment);
    code.set_name(name);
    // Reduced motion, app-wide (parity line 37): every animate duration goes through Motion.d().
    Motion::get(app).set_reduced(!crate::e2e::animations_enabled());
    if let Ok(mut slot) = TEXT_INK.lock() {
        *slot = ink_of(look);
    }
    // A plugin's tint of the top bar takes the new theme's inks (rule 1680).
    crate::plugin_chrome::repaint(app);
}

/// The contrast every ink of code has on the panel's ground, whatever the theme gives.
const CODE_INK_FLOOR: f64 = 4.5;

/// The contrast a sign of the Changes view has on a selected line: a bold sign, no text to read.
const SIGN_FLOOR: f64 = 3.0;

/// What lies under the sign of a selected line: the row's tint and the selection over the panel's ground
/// (`convo.slint` and `SettingsInk.selection`).
fn selected_row(look: &AppliedLook, tint: Rgba) -> String {
    let token = |tok: &str| look.chrome.vars.get(tok).map(String::as_str).unwrap_or("");
    let over = |c: &str, alpha: u8, ground: &str| composite(&format!("{c}{alpha:02x}"), ground);
    let tint = format!("#{:02x}{:02x}{:02x}", tint.r, tint.g, tint.b);
    let accent = normalize_color(token("--p-accent"), token("--p-bg-solid"));
    over(&accent, 0x73, &over(&tint, 0x29, token("--p-bg-solid")))
}

/// The green plus and the red minus on a selected line, the least moved that reads there.
fn sign_inks(look: &AppliedLook) -> [Color; 2] {
    let ansi = palette_of(&look.term).ansi;
    [ansi[2], ansi[1]].map(|c: Rgba| {
        let own = format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
        colour(&legible_on_strict(&own, &selected_row(look, c), SIGN_FLOOR))
    })
}

/// The inks of code in the text preview, in the order keyword, string, number, comment, name: the theme's terminal
/// magenta, green, yellow and blue, and its dim text for a comment. Each is moved toward white or black, the least it
/// takes, until it reads on the panel's ground.
fn code_inks(look: &AppliedLook) -> [Color; 5] {
    let token = |tok: &str| look.chrome.vars.get(tok).map(String::as_str).unwrap_or("");
    let ground = token("--p-bg-solid");
    let ansi = palette_of(&look.term).ansi;
    let slot = |i: usize| {
        let c: Rgba = ansi[i];
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    };
    let on_ground = |c: &str| colour(&legible_on_strict(c, ground, CODE_INK_FLOOR));
    [
        on_ground(&slot(5)),
        on_ground(&slot(2)),
        on_ground(&slot(3)),
        on_ground(token("--p-dim")),
        on_ground(&slot(4)),
    ]
}

/// The grid's palette for a resolved theme. Background, foreground and cursor are opaque; the selection keeps its
/// alpha; the cursor accent is the background. A missing slot takes pt-default's colour (decision D10).
pub fn palette_of(term: &TermTheme) -> Palette {
    let base = Palette::pt_default();
    let opaque = |c: Rgba| Rgba { a: 255, ..c };
    let read = |s: &str, fallback: Rgba| Rgba::from_hex(s).unwrap_or(fallback);
    let bg = opaque(read(&term.background, base.bg));
    let fg = opaque(read(&term.foreground, base.fg));
    let cursor = opaque(read(&term.cursor, base.cursor));
    let selection = read(&term.selection_background, base.selection);
    let ansi = std::array::from_fn(|i| {
        term.ansi_at(i)
            .and_then(Rgba::from_hex)
            .unwrap_or(base.ansi[i])
    });
    Palette::new(fg, bg, cursor, bg, selection, ansi)
}

/// The grid's palette for a look: the theme's ([`palette_of`]) with the caret's colours (rule 1233): the accent,
/// or the person's own cursor colour, and the ink of the glyph under a block caret.
pub fn grid_palette(look: &AppliedLook) -> Palette {
    let mut p = palette_of(&look.term);
    if let Some(fill) = Rgba::from_hex(&look.caret.fill) {
        p.cursor = Rgba { a: 255, ..fill };
    }
    if let Some(ink) = Rgba::from_hex(&look.caret.ink) {
        p.cursor_accent = Rgba { a: 255, ..ink };
    }
    p
}

/// Hands the grid its palette (marks it dirty only on a change).
pub fn apply_to_host(host: &mut GridHost, look: &AppliedLook) {
    crate::term_ui::set_worn_link(&look.link_colour);
    crate::term_ui::set_worn_find(&look.find);
    crate::term_ui::set_worn_selection(&look.term.selection_background);
    host.set_look(grid_palette(look));
}

/// A preset's window colours (its ground, text and accent) as picks over Flare's look, for the tests that wear a
/// light or another dark look since themes went (2026-12-21). `pt-default` is Flare's own look with nothing picked.
#[cfg(test)]
pub(crate) fn look_named(id: &str) -> AppliedLook {
    use flare_theme::look::{ColourOverrides, LookInput, apply_look};
    let p = flare_theme::preset::find_preset(id).unwrap_or_else(|| panic!("no preset {id}"));
    let mut i = LookInput::default();
    if id != flare_theme::preset::HOST_DEFAULT_THEME {
        i.overrides = ColourOverrides {
            background: Some(p.bg.to_string()),
            text: Some(p.fg.to_string()),
            accent: p.accent.map(str::to_string),
            ..ColourOverrides::default()
        };
    }
    apply_look(&i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{GridHost, GridPainter, GridSource};
    use crate::ui_harness::Frame;
    use crate::ui_harness::Harness;
    use flare_render::glyph::FakeGlyphs;
    use flare_render::grid::Grid;
    use flare_theme::chrome::CHROME_COLOUR_TOKENS;
    use flare_theme::look::{LookInput, apply_look};
    use flare_theme::preset::find_preset;
    use flare_theme::resolve::resolve_preset;

    /// A blank grid of whatever size it is given: every cell is the default one.
    #[derive(Default)]
    struct BlankSource {
        cols: usize,
        rows: usize,
    }

    impl GridSource for BlankSource {
        fn resize(&mut self, cols: usize, rows: usize) {
            self.cols = cols;
            self.rows = rows;
        }
        fn grid(&mut self) -> Grid {
            Grid::new(self.cols, self.rows)
        }
    }

    fn look_of(id: &str) -> AppliedLook {
        crate::chrome_apply::look_named(id)
    }

    fn argb(c: Color) -> (u8, u8, u8, u8) {
        (c.alpha(), c.red(), c.green(), c.blue())
    }

    #[test]
    fn the_close_question_ink_is_the_applied_text_token() {
        let look = look_of("pt-default");
        assert_eq!(ink_of(&look), look.chrome.vars["--p-text"]);
        let mut bare = look.clone();
        bare.chrome.vars.remove("--p-text");
        assert_eq!(ink_of(&bare), flare_tabs::close_flow::NAME_INK);
    }

    #[test]
    fn the_token_table_has_all_31_in_order() {
        assert_eq!(TOKEN_TABLE.len(), 31);
        for (i, (tok, prop)) in TOKEN_TABLE.iter().enumerate() {
            assert_eq!(*tok, CHROME_COLOUR_TOKENS[i]);
            let expected = match *tok {
                "--p-bg" => "ground",
                "--p-bg-solid" => "ground-solid",
                other => other.trim_start_matches("--p-"),
            };
            assert_eq!(*prop, expected, "token {tok}");
        }
    }

    #[test]
    fn colour_parses_hex6_and_hex8_and_survives_junk() {
        assert_eq!(argb(colour("#fe8f34")), (255, 254, 143, 52));
        assert_eq!(colour("#ffffff0f").alpha(), 15);
        assert_eq!(argb(colour("soup")), (0, 0, 0, 0));
    }

    #[test]
    fn applying_a_theme_sets_every_slint_token() {
        let look = look_of("paper");
        let h = Harness::new(1.0, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        apply_chrome(&h.comp, &look);
        let theme = Theme::get(&h.comp);
        for ((tok, _), (_, got)) in TOKEN_TABLE.iter().zip(read_tokens(&theme)) {
            let want = colour(&look.chrome.vars[*tok]);
            assert_eq!(argb(got), argb(want), "token {tok}");
        }
        assert!(theme.get_light());
        assert_eq!(
            argb(theme.get_text()),
            argb(colour(&look.chrome.vars["--p-text"]))
        );
        // Flare's own inks each reach their own property (a missing arm would land on `track-off`).
        let extras = [
            ("--f-warn", theme.get_warn()),
            ("--f-danger", theme.get_danger()),
            ("--f-track", theme.get_track_off()),
            ("--f-update-run", theme.get_update_run()),
            ("--f-update-fill", theme.get_update_fill()),
            ("--f-update-bad", theme.get_update_bad()),
            ("--f-update-hero", theme.get_update_hero()),
        ];
        for (tok, got) in extras {
            assert_eq!(argb(got), argb(colour(&look.chrome.extra[tok])), "{tok}");
        }
    }

    #[test]
    fn every_code_ink_reads_four_and_a_half_to_one_on_every_preset() {
        use flare_theme::ansi::contrast_ratio;
        let hex = |c: Color| format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue());
        for p in flare_theme::preset::presets() {
            let look = look_of(p.id);
            let ground = look.chrome.vars["--p-bg-solid"].clone();
            for (i, c) in code_inks(&look).into_iter().enumerate() {
                assert_eq!(c.alpha(), 255, "{}: ink {i}", p.id);
                let got = contrast_ratio(&hex(c), &ground);
                assert!(got >= CODE_INK_FLOOR, "{}: ink {i} reads {got:.2}", p.id);
            }
        }
    }

    #[test]
    fn the_signs_of_a_selected_line_read_in_every_theme_and_keep_their_colour() {
        use flare_theme::ansi::contrast_ratio;
        let hex = |c: Color| format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue());
        let mut told_apart = 0;
        let all = flare_theme::preset::presets();
        for p in all {
            let look = look_of(p.id);
            let ansi = palette_of(&look.term).ansi;
            let inks = sign_inks(&look);
            for (c, tint) in inks.into_iter().zip([ansi[2], ansi[1]]) {
                let got = contrast_ratio(&hex(c), &selected_row(&look, tint));
                assert!(got >= SIGN_FLOOR, "{}: a sign reads {got:.2}", p.id);
            }
            told_apart += usize::from(inks[0].green() > inks[1].green());
        }
        assert!(
            told_apart * 10 >= all.len() * 9,
            "{told_apart} of {}",
            all.len()
        );
    }

    #[test]
    fn applying_a_theme_sets_the_code_inks() {
        let look = look_of("paper");
        let h = Harness::new(1.0, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        apply_chrome(&h.comp, &look);
        let code = CodeInk::get(&h.comp);
        let got = [
            code.get_keyword(),
            code.get_string(),
            code.get_number(),
            code.get_comment(),
            code.get_name(),
        ];
        assert_eq!(got, code_inks(&look));
        // Four kinds of code, four colours.
        assert!(got[..3].iter().all(|c| *c != got[4]) && got[0] != got[1] && got[1] != got[2]);
    }

    #[test]
    fn the_window_ground_is_the_opaque_solid_ground() {
        let h = Harness::new(1.0, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        apply_chrome(&h.comp, &look_of("pt-default"));
        let solid = Theme::get(&h.comp).get_ground_solid();
        assert_eq!(solid.alpha(), 255);
        assert_eq!(argb(Theme::get(&h.comp).get_ground()), argb(solid));
    }

    #[test]
    fn palette_of_uses_the_themes_sixteen_and_names_the_cursor_accent() {
        let term = resolve_preset(find_preset("pt-default").expect("pt-default"));
        let p = palette_of(&term);
        assert_eq!(p.ansi[1], Rgba::rgb(0xff, 0x61, 0x5a));
        assert_eq!(p.cursor_accent, p.bg);
        assert_eq!(p.selection, Rgba::from_hex("#bbbbbb55").expect("hex"));
    }

    #[test]
    fn the_grid_caret_wears_the_accent_and_the_persons_cursor_wins() {
        let look = look_of("pt-default");
        let p = grid_palette(&look);
        assert_eq!(p.cursor, Rgba::from_hex("#fe8f34").expect("hex"));
        assert_eq!(Some(p.cursor), Rgba::from_hex(&look.caret.fill));
        assert_eq!(Some(p.cursor_accent), Rgba::from_hex(&look.caret.ink));
        // The rest of the palette is the theme's.
        let theme = palette_of(&look.term);
        assert_eq!((p.fg, p.bg, p.ansi), (theme.fg, theme.bg, theme.ansi));

        let mut picked = LookInput::default();
        picked.overrides.cursor = Some("#ff00aa".into());
        let own = apply_look(&picked);
        assert_eq!(
            grid_palette(&own).cursor,
            Rgba::from_hex("#ff00aa").expect("hex")
        );
    }

    #[test]
    fn palette_of_fills_a_missing_slot_from_pt_default() {
        let mut term = resolve_preset(find_preset("pt-default").expect("pt-default"));
        term.ansi = Default::default();
        term.ansi[1] = Some("#ff615a".to_string());
        let p = palette_of(&term);
        assert_eq!(p.ansi[2], Palette::pt_default().ansi[2]);
        assert_eq!(p.ansi[2], Rgba::rgb(0xb1, 0xe9, 0x69));
        assert_eq!(p.ansi[1], Rgba::rgb(0xff, 0x61, 0x5a));
    }

    /// A picked Terminal background unlike the window Background: the page behind the grid wears the terminal's
    /// ground, so a strip the grid does not cover (a frozen width) shows no seam of the window's ground.
    #[test]
    fn the_page_behind_the_grid_wears_a_picked_terminal_ground() {
        let mut i = LookInput::default();
        i.overrides.term_bg = Some("#203040".into());
        let look = apply_look(&i);
        for scale in [1.0_f32, 2.0] {
            let h = Harness::new(scale, 1000, 640, || {
                AppWindow::new().expect("the window builds")
            });
            apply_chrome(&h.comp, &look);
            let theme = Theme::get(&h.comp);
            assert_eq!(argb(theme.get_term_ground()), (255, 0x20, 0x30, 0x40));
            assert_ne!(argb(theme.get_ground()), argb(theme.get_term_ground()));
            h.comp.set_front_kind(0);
            h.comp.set_grid_frozen_width(200.0);
            let frame = h.render();
            let px = frame.px(frame.w - (40.0 * scale) as u32, frame.h / 2);
            assert!(
                Frame::near(px, [0x20, 0x30, 0x40, 255], 2),
                "scale {scale}: beside the grid {px:?}"
            );
        }
    }

    #[test]
    fn a_rendered_window_wears_the_themes_ground() {
        for scale in [1.0_f32, 1.5, 2.25] {
            let look = look_of("paper");
            let h = Harness::new(scale, 1000, 640, || {
                AppWindow::new().expect("the window builds")
            });
            apply_chrome(&h.comp, &look);
            let (gw, gh) = (
                h.comp.get_grid_phys_width() as u32,
                h.comp.get_grid_phys_height() as u32,
            );
            let mut host = GridHost::new(Box::new(FakeGlyphs::new(8, 16)), GridPainter::Cpu);
            host.set_source(Box::new(BlankSource::default()));
            apply_to_host(&mut host, &look);
            host.resize(gw, gh, scale);
            if let Some(img) = host.render() {
                h.comp.set_grid_image(img);
            }
            let frame = h.render();
            let want = [0xf6, 0xf4, 0xee, 255];
            let mid = frame.px(frame.w / 2, frame.h / 2);
            assert!(
                Frame::near(mid, want, 2),
                "scale {scale}: grid centre {mid:?}"
            );
            let tabs = colour(&look.chrome.vars["--p-tabs"]);
            let title = frame.px(2, 2);
            assert!(
                Frame::near(title, [tabs.red(), tabs.green(), tabs.blue(), 255], 2),
                "scale {scale}: title row {title:?}"
            );
        }
    }
}
