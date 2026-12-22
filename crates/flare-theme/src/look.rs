//! The look: settings in, what the window wears out (Task 14).
//! Source: PT `src/renderer/src/lib/paintChrome.ts`, `core/renderer/components/TerminalPanel.tsx`
//! (`groundedTheme`, `currentLinkColor`) and `core/renderer/settings/theme/palette.ts` (`cardAnsi`).
//! Pure: no runtime dependencies.

use crate::ansi::{bright_of, contrast_ratio, ensure_contrast, idx, normalize_color};
use crate::chrome::{chrome_tokens_with_surface, ChromeOverrides, ChromeTokens};
use crate::edges::{WindowEdges, DEFAULT_WINDOW_EDGES};
use crate::find_ink::{find_ink, FindInk};
use crate::links::link_colour;
use crate::marks::Mode;
use crate::preset::{find_preset, Preset, HOST_DEFAULT_THEME};
use crate::resolve::{on_ground, resolve_preset, TermTheme};

/// The colours a person picks over Flare's own look (2026-12-21: no themes). Each `None` (or an empty string)
/// is Flare's own colour. A set value is a `#rrggbb` or `#rrggbbaa`; only the accent keeps its alpha.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColourOverrides {
    /// The window ground. The terminal sits on it too unless the terminal background is picked.
    pub background: Option<String>,
    /// The sidebar and the title bar.
    pub secondary: Option<String>,
    /// The raised surfaces (tab cards, settings cards, the quick view's cards).
    pub surface: Option<String>,
    pub accent: Option<String>,
    /// The window's text, worn as picked; every ink derived from the text follows.
    pub text: Option<String>,
    /// The window's dim text, worn as picked.
    pub dim: Option<String>,
    /// The window's lines and dividers; the Edges setting keeps their strength.
    pub line: Option<String>,
    /// The terminal's ground; unset follows `background`.
    pub term_bg: Option<String>,
    /// The terminal's text.
    pub term_fg: Option<String>,
    /// The terminal's cursor. Unset, the caret wears the accent.
    pub cursor: Option<String>,
    /// ANSI 1 to 6; each one picked also gives its bright (9 to 14) through `bright_of`.
    pub red: Option<String>,
    pub green: Option<String>,
    pub yellow: Option<String>,
    pub blue: Option<String>,
    pub magenta: Option<String>,
    pub cyan: Option<String>,
    /// ANSI 8 (bright black).
    pub grey: Option<String>,
}

/// Everything the settings say about the look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookInput {
    pub overrides: ColourOverrides,
    pub edges: WindowEdges,
}

impl Default for LookInput {
    /// Flare's own look: nothing picked, the default edges.
    fn default() -> Self {
        Self {
            overrides: ColourOverrides::default(),
            edges: DEFAULT_WINDOW_EDGES,
        }
    }
}

/// The preset every look starts from: Flare's own (`pt-default`).
pub fn base_preset() -> &'static Preset {
    find_preset(HOST_DEFAULT_THEME).unwrap_or(&crate::preset::presets()[0])
}

/// The accent the base asks for (Flare's orange): what the chrome and the agent marks start from.
pub fn base_accent() -> Option<&'static str> {
    base_preset().accent
}

/// What the window wears.
#[derive(Clone, Debug, PartialEq)]
pub struct AppliedLook {
    /// What the grid wears: the base on its ground (`on_ground`) with the terminal picks over it.
    pub term: TermTheme,
    /// `link_colour(term.background, term.foreground)`.
    pub link_colour: String,
    /// The find highlights, held to the theme's foreground (`find_ink`).
    pub find: FindInk,
    pub chrome: ChromeTokens,
    /// The chrome's `--p-bg-solid`.
    pub solid_ground: String,
    /// The chrome is in light mode.
    pub light: bool,
    pub edges: WindowEdges,
    /// The terminal caret's colours (`caret_ink`).
    pub caret: CaretInk,
}

/// The caret's fill and the ink of the glyph under a block caret, both opaque `#rrggbb` (rule 1233).
#[derive(Clone, Debug, PartialEq)]
pub struct CaretInk {
    pub fill: String,
    pub ink: String,
}

/// The caret wears the chrome's accent (`--p-accent-solid`, held to 3:1 on the terminal ground), unless the
/// person's own cursor colour is worn: a picked Cursor. The glyph under a block caret takes the on-accent ink or the ground, whichever stands out more
/// on the fill.
pub fn caret_ink(term: &TermTheme, chrome: &ChromeTokens, own_cursor: bool) -> CaretInk {
    let ground = normalize_color(&term.background, "#171717");
    let fill = if own_cursor {
        normalize_color(&term.cursor, "#bbbbbb")
    } else {
        let accent = chrome
            .vars
            .get("--p-accent-solid")
            .map_or("#5b5bd6", String::as_str);
        ensure_contrast(&normalize_color(accent, "#5b5bd6"), &ground, 3.0)
    };
    let on_accent = normalize_color(
        chrome
            .vars
            .get("--p-on-accent")
            .map_or("#ffffff", String::as_str),
        "#ffffff",
    );
    let ink = if contrast_ratio(&on_accent, &fill) > contrast_ratio(&ground, &fill) {
        on_accent
    } else {
        ground
    };
    CaretInk { fill, ink }
}

/// A pick, or None for unset or empty.
fn pick(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|c| !c.trim().is_empty())
}

/// The base terminal theme with the terminal picks laid over it, exactly as picked (never lifted for contrast). The
/// base is first floored on `ground` as it always was (`on_ground`), so only the unpicked slots move. ANSI 0, 7 and
/// 15 stay Flare's; a picked 1 to 6 also sets its bright (9 to 14); an unpicked one keeps the base's curated pair. The
/// selection follows a picked Cursor.
fn term_with_picks(base: &TermTheme, ground: Option<&str>, o: &ColourOverrides) -> TermTheme {
    let mut term = on_ground(base, ground);
    let exact = |c: &str, fallback: &str| normalize_color(c, fallback);
    if let Some(c) = pick(&o.term_fg) {
        term.foreground = exact(c, &term.foreground);
    }
    if let Some(c) = pick(&o.cursor) {
        term.cursor = exact(c, &term.cursor);
        // The selection is the cursor's colour, held to show on the ground as every derived one is.
        let shown = ensure_contrast(&term.cursor, &term.background, 3.0);
        term.selection_background = format!("{shown}55");
    }
    let hues = [
        (idx::RED, &o.red),
        (idx::GREEN, &o.green),
        (idx::YELLOW, &o.yellow),
        (idx::BLUE, &o.blue),
        (idx::MAGENTA, &o.magenta),
        (idx::CYAN, &o.cyan),
    ];
    for (i, v) in hues {
        if let Some(c) = pick(v) {
            let normal = exact(c, term.ansi_at(i).unwrap_or("#888888"));
            term.ansi[i + 8] = Some(bright_of(&normal));
            term.ansi[i] = Some(normal);
        }
    }
    if let Some(c) = pick(&o.grey) {
        let own = term
            .ansi_at(idx::BRIGHT_BLACK)
            .unwrap_or("#6b6b6b")
            .to_string();
        term.ansi[idx::BRIGHT_BLACK] = Some(exact(c, &own));
    }
    term
}

/// Settings in, everything the window wears out (PT `paintChrome` plus `groundedTheme`): Flare's own look
/// (`pt-default`) with the picks over it.
pub fn apply_look(i: &LookInput) -> AppliedLook {
    let o = &i.overrides;
    let base_p = base_preset();
    let base = resolve_preset(base_p);
    let background = pick(&o.background);

    // The chrome reads the base and the window picks only: a terminal pick never moves it.
    let mut chrome_theme = base.clone();
    if let Some(b) = background {
        chrome_theme.background = b.to_string();
    }
    let chrome = chrome_tokens_with_surface(
        &chrome_theme,
        base_p.accent,
        i.edges,
        pick(&o.accent),
        pick(&o.secondary),
        pick(&o.surface),
        &ChromeOverrides {
            text: pick(&o.text),
            dim: pick(&o.dim),
            line: pick(&o.line),
        },
    );

    // The terminal's ground: its own pick, else the window's Background, else the base's.
    let ground = pick(&o.term_bg).or(background);
    let term = term_with_picks(&base, ground, o);
    let solid_ground = chrome
        .vars
        .get("--p-bg-solid")
        .cloned()
        .unwrap_or_else(|| term.background.clone());
    let own_cursor = pick(&o.cursor).is_some();
    let caret = caret_ink(&term, &chrome, own_cursor);
    AppliedLook {
        caret,
        link_colour: link_colour(&term.background, &term.foreground),
        find: find_ink(
            &term.background,
            &term.foreground,
            chrome
                .vars
                .get("--p-accent-solid")
                .map_or("#5b5bd6", String::as_str),
        ),
        light: chrome.mode == Mode::Light,
        term,
        chrome,
        solid_ground,
        edges: i.edges,
    }
}

/// The five colours a theme card's miniature session reads.
#[derive(Clone, Debug, PartialEq)]
pub struct CardAnsi {
    pub green: String,
    pub yellow: String,
    pub blue: String,
    pub cyan: String,
    pub red: String,
}

/// The card's five colours, with the fallbacks a theme missing one of them gets.
pub fn card_ansi(theme: &TermTheme) -> CardAnsi {
    let pick = |c: Option<&str>, fallback: &str| c.unwrap_or(fallback).to_string();
    CardAnsi {
        green: pick(theme.green(), "#8cc265"),
        yellow: pick(theme.ansi_at(crate::ansi::idx::YELLOW), "#d1a54b"),
        blue: pick(theme.blue(), "#4aa5f0"),
        cyan: pick(theme.ansi_at(crate::ansi::idx::CYAN), "#42b3c2"),
        red: pick(theme.red(), "#e05561"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::{contrast_ratio, PartialAnsi};
    use crate::chrome::chrome_tokens;
    use crate::testutil::fixture;
    use std::collections::{BTreeMap, BTreeSet};

    fn input() -> LookInput {
        LookInput {
            overrides: ColourOverrides::default(),
            edges: WindowEdges::Hairline,
        }
    }

    fn with(f: impl FnOnce(&mut ColourOverrides)) -> AppliedLook {
        let mut i = input();
        f(&mut i.overrides);
        apply_look(&i)
    }

    fn vars_of(c: &ChromeTokens) -> BTreeMap<String, String> {
        c.vars
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    fn want_of(v: &serde_json::Value) -> BTreeMap<String, String> {
        v.as_object()
            .expect("tokens")
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().expect("string").to_string()))
            .collect()
    }

    fn v<'a>(c: &'a ChromeTokens, k: &str) -> &'a str {
        c.vars.get(k).unwrap_or_else(|| panic!("token {k}"))
    }

    /// The chrome tokens (PT's and Flare's) that differ between two looks.
    fn changed(a: &ChromeTokens, b: &ChromeTokens) -> BTreeSet<&'static str> {
        let mut out = BTreeSet::new();
        for (k, x) in a.vars.iter().chain(a.extra.iter()) {
            let y = b.vars.get(k).or_else(|| b.extra.get(k));
            if y != Some(x) {
                out.insert(*k);
            }
        }
        out
    }

    /// The ANSI slots that differ between two terminal themes.
    fn slots_changed(a: &TermTheme, b: &TermTheme) -> Vec<usize> {
        (0..16).filter(|&k| a.ansi_at(k) != b.ansi_at(k)).collect()
    }

    #[test]
    fn unset_overrides_wear_flare_exactly() {
        let a = apply_look(&input());
        let all = fixture("chrome_presets.json");
        assert_eq!(vars_of(&a.chrome), want_of(&all["pt-default"]["theme"]));
        let base = resolve_preset(base_preset());
        assert_eq!(a.term, base);
        // Every token, Flare's own included, is what the chrome gives the base with nothing picked.
        assert_eq!(
            a.chrome,
            chrome_tokens(&base, base_accent(), WindowEdges::Hairline, None, None)
        );
        assert_eq!(base_accent(), Some("#fe8f34"));
        // Empty strings are no picks.
        let empty = with(|o| {
            for f in [
                &mut o.background,
                &mut o.secondary,
                &mut o.surface,
                &mut o.accent,
                &mut o.text,
                &mut o.dim,
                &mut o.line,
                &mut o.term_bg,
                &mut o.term_fg,
                &mut o.cursor,
                &mut o.red,
                &mut o.green,
                &mut o.yellow,
                &mut o.blue,
                &mut o.magenta,
                &mut o.cyan,
                &mut o.grey,
            ] {
                *f = Some(String::new());
            }
        });
        assert_eq!(empty, a);
    }

    #[test]
    fn a_picked_background_replaces_the_base_before_the_chrome_is_measured() {
        let a = with(|o| o.background = Some("#f4f1ea".into()));
        assert_eq!(a.chrome.mode, Mode::Light);
        assert_eq!(v(&a.chrome, "--p-bg-solid"), "#f4f1ea");
        assert!(a.light);
        assert!(contrast_ratio(v(&a.chrome, "--p-text"), "#f4f1ea") >= 4.5);
        let picks = fixture("chrome_picks.json");
        let row = picks
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["accent"].is_null()
                    && r["secondary"].is_null()
                    && r["alpha"].as_f64() == Some(1.0)
                    && r["bg"].as_str() == Some("#f4f1ea")
            })
            .expect("fixture row");
        assert_eq!(vars_of(&a.chrome), want_of(&row["vars"]));
    }

    #[test]
    fn the_grid_theme_is_floored_on_the_picked_ground() {
        let a = with(|o| o.background = Some("#f4f1ea".into()));
        assert_eq!(a.term.background, "#f4f1ea");
        assert!(contrast_ratio(&a.term.foreground, "#f4f1ea") >= 4.5);
        assert!(contrast_ratio(&a.term.cursor, "#f4f1ea") >= 3.0);
        for k in 0..16 {
            let c = a.term.ansi_at(k).expect("sixteen");
            assert!(contrast_ratio(c, "#f4f1ea") >= 3.0, "ansi {k} {c}");
        }
    }

    #[test]
    fn a_picked_accent_and_secondary_reach_the_chrome() {
        let a = with(|o| {
            o.accent = Some("#e07a2f80".into());
            o.secondary = Some("#3a3a3a".into());
        });
        let picks = fixture("chrome_picks.json");
        let row = picks
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["accent"].as_str() == Some("#e07a2f80")
                    && r["secondary"].as_str() == Some("#3a3a3a")
                    && r["alpha"].as_f64() == Some(1.0)
                    && r["bg"].is_null()
            })
            .expect("fixture row");
        assert_eq!(vars_of(&a.chrome), want_of(&row["vars"]));
        assert_eq!(v(&a.chrome, "--p-secondary"), "#3a3a3a");

        // The accent alone, no alpha, against the four-variant preset fixture.
        let b = with(|o| o.accent = Some("#e07a2f".into()));
        let all = fixture("chrome_presets.json");
        assert_eq!(vars_of(&b.chrome), want_of(&all["pt-default"]["picked"]));
    }

    #[test]
    fn the_look_wears_an_opaque_ground() {
        for bg in [None, Some("#f4f1ea"), Some("#10203080")] {
            let a = with(|o| o.background = bg.map(str::to_string));
            assert_eq!(v(&a.chrome, "--p-bg").len(), 7, "{bg:?}");
            assert_eq!(v(&a.chrome, "--p-bg"), a.solid_ground, "{bg:?}");
        }
    }

    #[test]
    fn a_picked_text_is_worn_exactly_and_what_derives_from_it_follows() {
        let unset = apply_look(&input());
        // Hard to read on the ground on purpose: a pick is not lifted.
        let a = with(|o| o.text = Some("#333333".into()));
        assert_eq!(v(&a.chrome, "--p-text"), "#333333");
        assert!(contrast_ratio("#333333", v(&a.chrome, "--p-bg")) < 4.5);
        let moved = changed(&a.chrome, &unset.chrome);
        for k in ["--p-text", "--p-text-soft", "--p-dim", "--p-side-text"] {
            assert!(moved.contains(k), "{k} follows the text");
        }
        for k in [
            "--p-bg",
            "--p-secondary",
            "--p-hover",
            "--p-line",
            "--p-divider",
        ] {
            assert!(!moved.contains(k), "{k} does not");
        }
        assert_eq!(a.term, unset.term, "the terminal keeps its own text");
        // An alpha is dropped.
        let b = with(|o| o.text = Some("#33333380".into()));
        assert_eq!(b.chrome, a.chrome);
    }

    #[test]
    fn a_picked_dim_changes_exactly_the_dim_inks() {
        let unset = apply_look(&input());
        let a = with(|o| o.dim = Some("#2a2a2a".into()));
        assert_eq!(v(&a.chrome, "--p-dim"), "#2a2a2a", "worn as picked");
        assert_eq!(
            v(&a.chrome, "--p-icon"),
            "#2a2a2a",
            "the dark icon is the dim"
        );
        assert_eq!(
            changed(&a.chrome, &unset.chrome),
            BTreeSet::from(["--p-dim", "--p-dim2", "--p-icon", "--p-side-dim"])
        );
        assert_eq!(a.term, unset.term);
        // On a light ground the icon keeps its own formula.
        let light = with(|o| o.background = Some("#f4f1ea".into()));
        let b = with(|o| {
            o.background = Some("#f4f1ea".into());
            o.dim = Some("#c0c0c0".into());
        });
        assert_eq!(v(&b.chrome, "--p-dim"), "#c0c0c0");
        assert_eq!(
            changed(&b.chrome, &light.chrome),
            BTreeSet::from(["--p-dim", "--p-dim2", "--p-side-dim"])
        );
    }

    #[test]
    fn a_picked_line_changes_exactly_the_lines_and_keeps_the_edges_strength() {
        for edges in crate::edges::WINDOW_EDGES {
            let mut i = input();
            i.edges = edges;
            let unset = apply_look(&i);
            i.overrides.line = Some("#ff000080".into());
            let a = apply_look(&i);
            assert_eq!(
                changed(&a.chrome, &unset.chrome),
                BTreeSet::from(["--p-divider", "--p-line"]),
                "{edges:?}"
            );
            for k in ["--p-divider", "--p-line"] {
                let was = v(&unset.chrome, k);
                let now = v(&a.chrome, k);
                assert_eq!(
                    &now[..7],
                    "#ff0000",
                    "{k}: the picked ink, its alpha dropped"
                );
                assert_eq!(&now[7..], &was[7..], "{k}: the edges' alpha");
            }
            assert_eq!(a.term, unset.term);
        }
    }

    #[test]
    fn a_picked_surface_is_not_run_to_black_for_a_picked_text_or_dim() {
        // The picks read badly on the surface on purpose: the surface is not held for a pick.
        let surface = |f: &dyn Fn(&mut ColourOverrides)| {
            let a = with(|o| {
                o.surface = Some("#2a2a2a".into());
                f(o);
            });
            (
                a.chrome.extra["--f-surface"].clone(),
                v(&a.chrome, "--p-control").to_string(),
            )
        };
        let (plain, plain_control) = surface(&|_| {});
        for (name, (got, control)) in [
            ("text", surface(&|o| o.text = Some("#777777".into()))),
            ("dim", surface(&|o| o.dim = Some("#555555".into()))),
        ] {
            // Held, if at all, only for the inks derived from a pick: a step or two, never toward black.
            assert!(
                contrast_ratio(&got, &plain) < 1.1,
                "{name}: the surface {got} stays near {plain}"
            );
            assert!(
                contrast_ratio(&control, &plain_control) < 1.1,
                "{name}: the control {control} stays near {plain_control}"
            );
            if name == "dim" {
                assert_eq!(
                    got, plain,
                    "dim: the dim inks alone do not move the surface"
                );
            }
        }
    }

    #[test]
    fn terminal_picks_never_move_the_chrome() {
        let unset = apply_look(&input());
        let a = with(|o| {
            o.term_bg = Some("#000040".into());
            o.term_fg = Some("#00ff00".into());
            o.cursor = Some("#ff00aa".into());
            o.red = Some("#880000".into());
            o.green = Some("#008800".into());
            o.yellow = Some("#888800".into());
            o.blue = Some("#000088".into());
            o.magenta = Some("#880088".into());
            o.cyan = Some("#008888".into());
            o.grey = Some("#444444".into());
        });
        assert_eq!(a.chrome, unset.chrome);
        assert_eq!(a.solid_ground, unset.solid_ground);
    }

    /// One colour field of the overrides.
    type Field = fn(&mut ColourOverrides) -> &mut Option<String>;

    #[test]
    fn each_terminal_colour_changes_exactly_its_slots_as_picked() {
        let unset = apply_look(&input());
        // Dark on the dark ground on purpose: a pick is not lifted.
        let pick = "#1c1c1c";
        let hues: [(usize, Field); 6] = [
            (idx::RED, |o| &mut o.red),
            (idx::GREEN, |o| &mut o.green),
            (idx::YELLOW, |o| &mut o.yellow),
            (idx::BLUE, |o| &mut o.blue),
            (idx::MAGENTA, |o| &mut o.magenta),
            (idx::CYAN, |o| &mut o.cyan),
        ];
        for (i, field) in hues {
            let a = with(|o| *field(o) = Some(pick.into()));
            assert_eq!(
                slots_changed(&a.term, &unset.term),
                vec![i, i + 8],
                "slot {i}"
            );
            assert_eq!(a.term.ansi_at(i), Some(pick));
            assert_eq!(a.term.ansi_at(i + 8), Some(bright_of(pick).as_str()));
            assert_eq!(
                (&a.term.background, &a.term.foreground, &a.term.cursor),
                (
                    &unset.term.background,
                    &unset.term.foreground,
                    &unset.term.cursor
                )
            );
        }
        let g = with(|o| o.grey = Some(pick.into()));
        assert_eq!(slots_changed(&g.term, &unset.term), vec![idx::BRIGHT_BLACK]);
        assert_eq!(g.term.ansi_at(idx::BRIGHT_BLACK), Some(pick));

        let f = with(|o| o.term_fg = Some("#202020".into()));
        assert_eq!(f.term.foreground, "#202020");
        assert_eq!(slots_changed(&f.term, &unset.term), Vec::<usize>::new());
        assert_eq!(f.term.cursor, unset.term.cursor);
        assert_eq!(f.term.background, unset.term.background);

        // Black, white and bright white stay Flare's whatever is picked.
        let all = with(|o| {
            for (_, field) in hues {
                *field(o) = Some(pick.into());
            }
        });
        for k in [idx::BLACK, idx::WHITE, idx::BRIGHT_WHITE] {
            assert_eq!(all.term.ansi_at(k), unset.term.ansi_at(k), "slot {k}");
        }
    }

    #[test]
    fn an_unpicked_hue_keeps_flares_curated_bright() {
        let a = with(|o| o.red = Some("#aa0000".into()));
        let base = resolve_preset(base_preset());
        assert_eq!(
            a.term.ansi_at(idx::BRIGHT_GREEN),
            base.ansi_at(idx::BRIGHT_GREEN)
        );
        assert_eq!(a.term.ansi_at(idx::BRIGHT_GREEN), Some("#ddf88f"));
    }

    #[test]
    fn the_terminal_ground_is_its_pick_else_the_window_background_else_flares() {
        assert_eq!(apply_look(&input()).term.background, "#171717");
        let w = with(|o| o.background = Some("#102030".into()));
        assert_eq!(w.term.background, "#102030");
        let t = with(|o| o.term_bg = Some("#203040".into()));
        assert_eq!(t.term.background, "#203040");
        assert_eq!(
            v(&t.chrome, "--p-bg"),
            "#171717",
            "the window keeps its ground"
        );
        let both = with(|o| {
            o.background = Some("#102030".into());
            o.term_bg = Some("#203040".into());
        });
        assert_eq!(both.term.background, "#203040");
        assert_eq!(v(&both.chrome, "--p-bg"), "#102030");
        // The unpicked terminal colours are floored on the terminal ground, a picked one is not.
        let light = with(|o| {
            o.term_bg = Some("#f4f1ea".into());
            o.green = Some("#f0f0e0".into());
        });
        assert!(contrast_ratio(&light.term.foreground, "#f4f1ea") >= 4.5);
        assert!(contrast_ratio(light.term.red().expect("red"), "#f4f1ea") >= 3.0);
        assert_eq!(light.term.green(), Some("#f0f0e0"));
    }

    #[test]
    fn the_caret_wears_the_accent_by_default() {
        for bg in [None, Some("#f4f1ea"), Some("#2a3550")] {
            let a = with(|o| o.background = bg.map(str::to_string));
            let solid = v(&a.chrome, "--p-accent-solid");
            assert_eq!(
                a.caret.fill,
                ensure_contrast(&normalize_color(solid, "#000000"), &a.term.background, 3.0),
                "{bg:?}"
            );
            assert!(
                contrast_ratio(&a.caret.fill, &a.term.background) >= 2.98,
                "{bg:?}: the caret shows on the ground"
            );
        }
        // Flare's grey cursor is not worn: its orange accent is.
        let a = apply_look(&input());
        assert_eq!(a.caret.fill, "#fe8f34");
        assert_ne!(a.caret.fill, a.term.cursor);
    }

    #[test]
    fn a_picked_accent_is_the_carets_colour() {
        let a = with(|o| o.accent = Some("#e07a2f".into()));
        assert_eq!(a.caret.fill, "#e07a2f");
    }

    #[test]
    fn a_picked_cursor_wins_over_the_accent_exactly() {
        let a = with(|o| o.cursor = Some("#ff00aa".into()));
        assert_eq!(a.caret.fill, "#ff00aa");
        assert_eq!(a.term.cursor, "#ff00aa");
        // Not lifted, even where it hardly shows.
        let b = with(|o| o.cursor = Some("#1a1a1a".into()));
        assert_eq!(b.caret.fill, "#1a1a1a");
    }

    #[test]
    fn the_selection_follows_a_picked_cursor_as_far_as_it_shows() {
        let unset = apply_look(&input());
        let a = with(|o| o.cursor = Some("#ff00aa".into()));
        assert_eq!(a.term.selection_background, "#ff00aa55");
        assert_eq!(slots_changed(&a.term, &unset.term), Vec::<usize>::new());
        // A cursor that hardly shows is worn as picked, but the selection keeps the floor every derived one has.
        for (bg, cursor) in [(None, "#1a1a1a"), (Some("#f4f1ea"), "#f0f0e0")] {
            let b = with(|o| {
                o.term_bg = bg.map(str::to_string);
                o.cursor = Some(cursor.into());
            });
            assert_eq!(b.term.cursor, cursor);
            let (ink, alpha) = b.term.selection_background.split_at(7);
            assert_eq!(alpha, "55");
            assert!(contrast_ratio(ink, &b.term.background) >= 2.98, "{bg:?}");
        }
    }

    #[test]
    fn a_picked_text_is_worn_exactly_on_every_fill_it_is_drawn_on() {
        // Hard to read on each fill on purpose, on a dark and on a light window.
        for (bg, pick) in [(None, "#333333"), (Some("#f4f1ea"), "#d0ccc4")] {
            let a = with(|o| {
                o.background = bg.map(str::to_string);
                o.text = Some(pick.into());
            });
            assert_eq!(v(&a.chrome, "--p-side-text"), pick, "{bg:?}");
            assert_eq!(a.chrome.extra["--f-secondary-text"], pick, "{bg:?}");
            assert_eq!(a.chrome.extra["--f-hover-ink"], pick, "{bg:?}");
            if bg.is_none() {
                // On a light window the chosen segment wears the ground's colour, not the text's.
                assert_eq!(a.chrome.extra["--f-pressed-ink"], pick);
                // A picked Surface draws the segment anew, with the same text.
                let b = with(|o| {
                    o.surface = Some("#2b1745".into());
                    o.text = Some(pick.into());
                });
                assert!(b.chrome.surface_picked);
                assert_eq!(b.chrome.extra["--f-pressed-ink"], pick);
            }
        }
    }

    #[test]
    fn a_picked_dim_is_worn_exactly_in_the_sidebar_too() {
        for (bg, pick) in [(None, "#2a2a2a"), (Some("#f4f1ea"), "#d8d4cc")] {
            let a = with(|o| {
                o.background = bg.map(str::to_string);
                o.dim = Some(pick.into());
            });
            assert_eq!(v(&a.chrome, "--p-side-dim"), pick, "{bg:?}");
        }
    }

    #[test]
    fn the_glyph_under_a_block_caret_takes_the_ink_that_stands_out_more() {
        let looks = [
            apply_look(&input()),
            with(|o| o.background = Some("#f4f1ea".into())),
            with(|o| o.cursor = Some("#ffee00".into())),
            with(|o| o.accent = Some("#2050ff".into())),
        ];
        for (n, a) in looks.iter().enumerate() {
            let on = normalize_color(v(&a.chrome, "--p-on-accent"), "#ffffff");
            let ground = normalize_color(&a.term.background, "#000000");
            assert!(a.caret.ink == on || a.caret.ink == ground, "{n}");
            let best =
                contrast_ratio(&on, &a.caret.fill).max(contrast_ratio(&ground, &a.caret.fill));
            assert_eq!(contrast_ratio(&a.caret.ink, &a.caret.fill), best, "{n}");
        }
    }

    #[test]
    fn card_ansi_falls_back_per_colour() {
        let mut ansi = PartialAnsi::default();
        ansi[idx::RED] = Some("#aa0000".into());
        let t = TermTheme {
            background: "#000000".into(),
            foreground: "#ffffff".into(),
            cursor: "#ffffff".into(),
            selection_background: "#ffffff55".into(),
            ansi,
        };
        let c = card_ansi(&t);
        assert_eq!(c.red, "#aa0000");
        assert_eq!(c.green, "#8cc265");
        assert_eq!(c.yellow, "#d1a54b");
        assert_eq!(c.blue, "#4aa5f0");
        assert_eq!(c.cyan, "#42b3c2");
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn applying_a_look_is_fast_enough_to_do_on_a_click() {
        let t = std::time::Instant::now();
        for n in 0..39u32 {
            let bg = format!("#{:02x}2030", n * 6);
            std::hint::black_box(with(|o| {
                o.background = Some(bg.clone());
                o.red = Some("#aa0000".into());
                o.text = Some("#e0e0e0".into());
            }));
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("39 apply_look calls: {ms:.2} ms");
        assert!(ms < 100.0, "{ms} ms");
    }
}
