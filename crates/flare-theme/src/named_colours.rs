//! The named colours of the Appearance page's colour menus (2026-12-21: no themes).
//! Source: the approved mockup docs/mockups/2026-12-21-colours-builder/simple.html (its `W`, `T` and `shades`).
//!
//! Every row of the Colours section is a menu: Flare (the row's own colour in Flare's look), then a FIXED list of
//! named colours, then Custom. A name is never worked out from another pick, so no two names paint the same colour
//! and a pick paints the same on any ground. Background and Accent have their own lists (about 20 colours each), Text
//! and Lines have short lists of their own, and every other row offers 12 shades and tints of its Flare colour.
//!
//! Every list has one order (rule 2028): the greys from black to white, then the colours as in the rainbow, red first.

use std::sync::OnceLock;

use crate::look::{apply_look, AppliedLook, LookInput};

/// One row of the Colours section: the colour it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColourRow {
    Background,
    Secondary,
    Surface,
    Accent,
    Text,
    Dim,
    Line,
    TermBg,
    TermFg,
    Cursor,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Grey,
}

/// Every row, in the page's order.
pub const ALL_ROWS: [ColourRow; 17] = [
    ColourRow::Background,
    ColourRow::Secondary,
    ColourRow::Surface,
    ColourRow::Accent,
    ColourRow::Text,
    ColourRow::Dim,
    ColourRow::Line,
    ColourRow::TermBg,
    ColourRow::TermFg,
    ColourRow::Cursor,
    ColourRow::Red,
    ColourRow::Green,
    ColourRow::Yellow,
    ColourRow::Blue,
    ColourRow::Magenta,
    ColourRow::Cyan,
    ColourRow::Grey,
];

/// One named colour of a menu: its stable id, the name the menu shows and the colour (`#rrggbb`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedColour {
    pub id: &'static str,
    pub name: &'static str,
    pub hex: String,
}

/// The Background list (the mockup's, less Flare grey, which is the Flare item).
const BACKGROUNDS: [(&str, &str, &str); 23] = [
    ("black", "Black", "#000000"),
    ("jet", "Jet", "#050505"),
    ("coal", "Coal", "#0a0a0a"),
    ("soft-black", "Soft black", "#0f0f0f"),
    ("onyx", "Onyx", "#131313"),
    ("charcoal", "Charcoal", "#1f1f1f"),
    ("graphite", "Graphite", "#262626"),
    ("smoke", "Smoke", "#2e2e2e"),
    ("paper", "Paper (light)", "#f6f4ee"),
    ("white", "White", "#ffffff"),
    ("wine", "Wine", "#2a1318"),
    ("brown", "Brown", "#221c17"),
    ("olive", "Olive", "#1d1f12"),
    ("moss", "Moss", "#151d15"),
    ("pine", "Pine", "#0f1f18"),
    ("teal", "Teal", "#0f2224"),
    ("ocean", "Ocean", "#0d2230"),
    ("slate", "Slate", "#1c2129"),
    ("navy", "Navy", "#111827"),
    ("ink", "Ink", "#14161b"),
    ("indigo", "Indigo", "#17172a"),
    ("plum", "Plum", "#1e1626"),
    ("rose", "Rose", "#22171b"),
];

/// The Accent list (the mockup's, less Flare orange, which is the Flare item).
const ACCENTS: [(&str, &str, &str); 20] = [
    ("grey", "Grey", "#a0a0a0"),
    ("red", "Red", "#e2475c"),
    ("coral", "Coral", "#f07a5f"),
    ("tangerine", "Tangerine", "#ff7a1a"),
    ("sand", "Sand", "#d3b58c"),
    ("amber", "Amber", "#f0b03c"),
    ("gold", "Gold", "#d8b44a"),
    ("lime", "Lime", "#a8d14f"),
    ("green", "Green", "#6fbf73"),
    ("mint", "Mint", "#5fd3a6"),
    ("teal", "Teal", "#3fb8c8"),
    ("cyan", "Cyan", "#4fd0e6"),
    ("sky", "Sky", "#6cb6ff"),
    ("blue", "Blue", "#4a9ff5"),
    ("indigo", "Indigo", "#7c7cf0"),
    ("violet", "Violet", "#9b7cf0"),
    ("plum", "Plum", "#b07ce0"),
    ("magenta", "Magenta", "#d86cd8"),
    ("pink", "Pink", "#ee7fb8"),
    ("rose", "Rose", "#e4719a"),
];

/// The Text list (the mockup's, less Flare cream, which is the Flare item). Dark text is for a light Background.
const TEXTS: [(&str, &str, &str); 12] = [
    ("black", "Black (for light)", "#1a1a1a"),
    ("ink", "Ink (for light)", "#2a2620"),
    ("light-grey", "Light grey", "#c8c8c8"),
    ("warm-grey", "Warm grey", "#cfc8b8"),
    ("cool-grey", "Cool grey", "#c5cbd6"),
    ("soft-white", "Soft white", "#ececec"),
    ("white", "White", "#ffffff"),
    ("sand", "Sand", "#e3d5b8"),
    ("butter", "Butter", "#f2e8c8"),
    ("mint", "Mint", "#cfe8dc"),
    ("ice", "Ice", "#d6e6f5"),
    ("blush", "Blush", "#f0d8de"),
];

/// The Lines list. A Lines pick is the ink of the lines; the Edges setting keeps their strength, so these are full
/// colours, not shades of the faint line the window shows.
const LINES: [(&str, &str, &str); 12] = [
    ("black", "Black", "#000000"),
    ("grey", "Grey", "#9a9a9a"),
    ("red", "Red", "#e2475c"),
    ("orange", "Orange", "#fe8f34"),
    ("sand", "Sand", "#d3b58c"),
    ("amber", "Amber", "#f0b03c"),
    ("green", "Green", "#6fbf73"),
    ("teal", "Teal", "#3fb8c8"),
    ("blue", "Blue", "#4a9ff5"),
    ("indigo", "Indigo", "#7c7cf0"),
    ("violet", "Violet", "#b07ce0"),
    ("pink", "Pink", "#ee7fb8"),
];

/// The shades of a row's Flare colour (the mockup's `shades`): darker toward black, lighter toward white.
const SHADES: [(&str, &str, f64); 7] = [
    ("deepest", "Deepest", -0.5),
    ("deeper", "Deeper", -0.3),
    ("deep", "Deep", -0.15),
    ("light", "Light", 0.1),
    ("lighter", "Lighter", 0.2),
    ("lightest", "Lightest", 0.35),
    ("pale", "Pale", 0.55),
];

/// The tints of a row's Flare colour (the mockup's `tint`): 18 percent of each tint colour mixed in.
const TINTS: [(&str, &str, &str); 5] = [
    ("warm-tint", "Warm tint", "#e8a060"),
    ("green-tint", "Green tint", "#60c080"),
    ("cool-tint", "Cool tint", "#6090e0"),
    ("purple-tint", "Purple tint", "#a080e0"),
    ("pink-tint", "Pink tint", "#e070a0"),
];

fn rgb(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    let part = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    [part(0), part(2), part(4)]
}

fn hex_of(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn shade(base: &str, f: f64) -> String {
    let m = |c: u8| {
        let c = f64::from(c);
        let v = if f < 0.0 {
            c * (1.0 + f)
        } else {
            c + (255.0 - c) * f
        };
        v.round().clamp(0.0, 255.0) as u8
    };
    let [r, g, b] = rgb(base);
    hex_of([m(r), m(g), m(b)])
}

fn tint(base: &str, with: &str) -> String {
    let mx = |a: u8, c: u8| {
        (f64::from(a) * 0.82 + f64::from(c) * 0.18)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    let [r, g, b] = rgb(base);
    let [tr, tg, tb] = rgb(with);
    hex_of([mx(r, tr), mx(g, tg), mx(b, tb)])
}

/// Flare's own look: what every row's Flare item paints.
fn flare_look() -> &'static AppliedLook {
    static LOOK: OnceLock<AppliedLook> = OnceLock::new();
    LOOK.get_or_init(|| apply_look(&LookInput::default()))
}

/// The first seven characters of a colour (`#rrggbb`): a token's ink without its alpha.
fn ink(c: &str) -> String {
    c.chars().take(7).collect::<String>().to_ascii_lowercase()
}

/// A row's colour in Flare's own look, `#rrggbb`: the Flare item's swatch, and what the row paints while nothing is
/// picked. Terminal background is the window Background's (it follows it), Lines is the ink of the lines (the Edges
/// setting gives it its strength), and Cursor is the caret as it paints (the accent).
pub fn flare_colour(row: ColourRow) -> String {
    colour_in(row, flare_look())
}

/// A row's colour in a look, `#rrggbb`, read as `flare_colour` reads Flare's own look. With the row's own pick left
/// out of the look, it is what the row paints while nothing is picked: Cursor follows a picked Accent, the
/// Sidebar, Cards and texts follow a picked Background.
pub fn colour_in(row: ColourRow, look: &AppliedLook) -> String {
    use crate::ansi::idx;
    let var = |k: &str| ink(look.chrome.vars.get(k).map_or("", String::as_str));
    let ansi = |i: usize| ink(look.term.ansi_at(i).unwrap_or(""));
    match row {
        ColourRow::Background => var("--p-bg-solid"),
        ColourRow::Secondary => var("--p-secondary"),
        ColourRow::Surface => ink(look
            .chrome
            .extra
            .get("--f-surface")
            .map_or("", String::as_str)),
        ColourRow::Accent => var("--p-accent"),
        ColourRow::Text => var("--p-text"),
        ColourRow::Dim => var("--p-dim"),
        ColourRow::Line => var("--p-line"),
        ColourRow::TermBg => ink(&look.term.background),
        ColourRow::TermFg => ink(&look.term.foreground),
        ColourRow::Cursor => ink(&look.caret.fill),
        ColourRow::Red => ansi(idx::RED),
        ColourRow::Green => ansi(idx::GREEN),
        ColourRow::Yellow => ansi(idx::YELLOW),
        ColourRow::Blue => ansi(idx::BLUE),
        ColourRow::Magenta => ansi(idx::MAGENTA),
        ColourRow::Cyan => ansi(idx::CYAN),
        ColourRow::Grey => ansi(idx::BRIGHT_BLACK),
    }
}

fn fixed(list: &[(&'static str, &'static str, &'static str)]) -> Vec<NamedColour> {
    list.iter()
        .map(|(id, name, hex)| NamedColour {
            id,
            name,
            hex: (*hex).to_string(),
        })
        .collect()
}

/// The shades and tints of `base`, less any that paint `base` itself or a colour already listed.
fn shades_of(base: &str) -> Vec<NamedColour> {
    let mut out: Vec<NamedColour> = Vec::new();
    let all = SHADES
        .iter()
        .map(|(id, name, f)| (*id, *name, shade(base, *f)))
        .chain(
            TINTS
                .iter()
                .map(|(id, name, t)| (*id, *name, tint(base, t))),
        );
    for (id, name, hex) in all {
        if hex != base && out.iter().all(|n| n.hex != hex) {
            out.push(NamedColour { id, name, hex });
        }
    }
    out
}

/// The named colours of a row, in menu order. The Flare item and Custom are the menu's own, not listed here; no
/// entry paints the row's Flare colour, and no two entries paint the same colour.
pub fn named_list(row: ColourRow) -> Vec<NamedColour> {
    let flare = flare_colour(row);
    let list = match row {
        ColourRow::Background => fixed(&BACKGROUNDS),
        ColourRow::Accent => fixed(&ACCENTS),
        ColourRow::Text => fixed(&TEXTS),
        ColourRow::Line => fixed(&LINES),
        // Terminal background's shades are of the window Background it follows.
        ColourRow::TermBg => shades_of(&flare_colour(ColourRow::Background)),
        _ => shades_of(&flare),
    };
    list.into_iter().filter(|n| n.hex != flare).collect()
}

/// The colour a named id of a row paints, or None for an id the row does not list.
pub fn named_colour(row: ColourRow, id: &str) -> Option<String> {
    named_list(row)
        .into_iter()
        .find(|n| n.id == id)
        .map(|n| n.hex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_list_is_distinct_and_never_paints_the_flare_colour() {
        for row in ALL_ROWS {
            let list = named_list(row);
            let flare = flare_colour(row);
            let hexes: BTreeSet<&str> = list.iter().map(|n| n.hex.as_str()).collect();
            assert_eq!(hexes.len(), list.len(), "{row:?} paints one colour twice");
            let ids: BTreeSet<&str> = list.iter().map(|n| n.id).collect();
            assert_eq!(ids.len(), list.len(), "{row:?} has an id twice");
            let names: BTreeSet<&str> = list.iter().map(|n| n.name).collect();
            assert_eq!(names.len(), list.len(), "{row:?} has a name twice");
            assert!(
                !hexes.contains(flare.as_str()),
                "{row:?} lists its Flare colour"
            );
            assert!(!ids.contains("flare") && !ids.contains("custom") && !ids.contains("same"));
            for n in &list {
                assert!(
                    n.hex.len() == 7 && n.hex.starts_with('#'),
                    "{row:?} {n:?} is #rrggbb"
                );
            }
        }
    }

    #[test]
    fn background_and_accent_have_about_twenty_and_every_other_row_about_twelve() {
        for row in ALL_ROWS {
            let n = named_list(row).len();
            match row {
                ColourRow::Background => assert_eq!(n, 23, "{row:?}"),
                ColourRow::Accent => assert_eq!(n, 20, "{row:?}"),
                _ => assert!((10..=12).contains(&n), "{row:?} lists {n}"),
            }
        }
    }

    #[test]
    fn the_flare_colours_are_flares_own_look() {
        assert_eq!(flare_colour(ColourRow::Background), "#171717");
        assert_eq!(flare_colour(ColourRow::Accent), "#fe8f34");
        assert_eq!(flare_colour(ColourRow::Text), "#dedacf");
        assert_eq!(flare_colour(ColourRow::Line), "#ffffff");
        assert_eq!(flare_colour(ColourRow::TermBg), "#171717");
        for row in ALL_ROWS {
            let c = flare_colour(row);
            assert!(c.len() == 7 && c.starts_with('#'), "{row:?}: {c}");
        }
    }

    #[test]
    fn a_name_paints_the_same_whatever_else_is_picked() {
        // Fixed lists: nothing here reads a pick, so the same call twice is the same colour, and an id is found.
        assert_eq!(
            named_colour(ColourRow::Background, "navy").as_deref(),
            Some("#111827")
        );
        assert_eq!(
            named_colour(ColourRow::Accent, "blue").as_deref(),
            Some("#4a9ff5")
        );
        assert_eq!(
            named_colour(ColourRow::Red, "pale"),
            named_colour(ColourRow::Red, "pale")
        );
        assert_eq!(named_colour(ColourRow::Accent, "nope"), None);
    }

    fn luma(hex: &str) -> f64 {
        let [r, g, b] = rgb(hex).map(f64::from);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// The place in the rainbow, 0 to 360. The reds just under 360 (Wine, Red) come first, with the other reds.
    fn rainbow(hex: &str) -> f64 {
        let [r, g, b] = rgb(hex).map(f64::from);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        assert!(d > 0.0, "{hex} is a grey");
        let hue = if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        if hue > 346.0 {
            hue - 360.0
        } else {
            hue
        }
    }

    /// Rule 2028: every menu goes from black to white first and then through the rainbow. `greys` is how many of the
    /// list are the greys (for Text the warm and cool ones too).
    #[test]
    fn every_list_runs_from_black_to_white_and_then_through_the_rainbow() {
        for (row, greys) in [
            (ColourRow::Background, 10),
            (ColourRow::Accent, 1),
            (ColourRow::Text, 7),
            (ColourRow::Line, 2),
        ] {
            let list = named_list(row);
            let (grey, colour) = list.split_at(greys);
            for w in grey.windows(2) {
                assert!(
                    luma(&w[0].hex) < luma(&w[1].hex),
                    "{row:?}: {} is not darker than {}",
                    w[0].name,
                    w[1].name
                );
            }
            for w in colour.windows(2) {
                assert!(
                    rainbow(&w[0].hex) <= rainbow(&w[1].hex),
                    "{row:?}: {} comes before {}",
                    w[0].name,
                    w[1].name
                );
            }
        }
        // Every other row: the shades from dark to light, then the tints in the rainbow's order.
        assert!(SHADES.windows(2).all(|w| w[0].2 < w[1].2));
        assert!(
            TINTS.windows(2).all(|w| rainbow(w[0].2) <= rainbow(w[1].2)),
            "the tints"
        );
    }

    /// Rule 2028: there are at least five steps between black and Flare's own ground, Black among them.
    #[test]
    fn the_background_has_very_dark_greys_below_flares_own() {
        let flare = luma(&flare_colour(ColourRow::Background));
        let dark = named_list(ColourRow::Background)
            .iter()
            .take_while(|n| luma(&n.hex) < flare)
            .count();
        assert!(dark >= 5, "{dark} darker than Flare grey");
    }

    #[test]
    fn shades_run_dark_to_light_and_tints_mix_in_eighteen_percent() {
        assert_eq!(shade("#808080", -0.5), "#404040");
        assert_eq!(shade("#808080", 0.55), "#c6c6c6");
        assert_eq!(tint("#000000", "#ffffff"), "#2e2e2e");
    }
}
