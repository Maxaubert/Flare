//! Named colour choices for the Appearance page's colour menus (theme menus, rule 1750).
//! Source: the picked variant 9 of docs/mockups/2026-12-18-theme-picker (its `OPTS`, `bgOf` and `resolve`).
//!
//! Each window colour row offers a few named colours. A name is worked out against the theme in force, so a
//! Background tint stays dark on a dark theme and light on a light one. The pick is stored as the colour it
//! resolves to, so painting, Custom and Reset need nothing new.

use crate::ansi::{luminance, mix_hex};
use crate::colour::{hsl_to_rgb, opaque, rgb_to_hsl, to_stored, Hsla, Rgba};
use crate::ground::{DEFAULT_GROUND, LIGHT_GROUND};

/// The window colour a named choice is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Background,
    Secondary,
    Accent,
    Surface,
}

/// One named choice: its stable id and the name the menu shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named {
    pub id: &'static str,
    pub name: &'static str,
}

const fn n(id: &'static str, name: &'static str) -> Named {
    Named { id, name }
}

/// The accents: fixed colours, the same on every theme.
const ACCENTS: [(Named, &str); 10] = [
    (n("ember", "Ember"), "#fe8f34"),
    (n("amber", "Amber"), "#f0b03c"),
    (n("red", "Red"), "#e2475c"),
    (n("rose", "Rose"), "#e4719a"),
    (n("plum", "Plum"), "#b07ce0"),
    (n("indigo", "Indigo"), "#7c7cf0"),
    (n("blue", "Blue"), "#4a9ff5"),
    (n("teal", "Teal"), "#3fb8c8"),
    (n("green", "Green"), "#6fbf73"),
    (n("grey", "Grey"), "#a0a0a0"),
];

/// The Background tints and their hues. A tint keeps the theme's lightness.
const TINTS: [(Named, f64); 6] = [
    (n("warm", "Warm"), 30.0),
    (n("rose", "Rose"), 340.0),
    (n("plum", "Plum"), 275.0),
    (n("navy", "Navy"), 222.0),
    (n("teal", "Teal"), 190.0),
    (n("moss", "Moss"), 135.0),
];

const BACKGROUNDS: [Named; 9] = [
    n("neutral", "Neutral"),
    n("deeper", "Deeper"),
    n("lighter", "Lighter"),
    TINTS[0].0,
    TINTS[1].0,
    TINTS[2].0,
    TINTS[3].0,
    TINTS[4].0,
    TINTS[5].0,
];

const SECONDARIES: [Named; 4] = [
    n("same", "Same as background"),
    n("deeper", "Deeper"),
    n("lighter", "Lighter"),
    n("accent-tint", "Accent tint"),
];

const SURFACES: [Named; 5] = [
    n("flat", "Flat"),
    n("soft", "Soft"),
    n("raised", "Raised"),
    n("strong", "Strong"),
    n("accent-tint", "Accent tint"),
];

static ACCENT_NAMES: [Named; 10] = {
    let mut out = [n("", ""); 10];
    let mut i = 0;
    while i < ACCENTS.len() {
        out[i] = ACCENTS[i].0;
        i += 1;
    }
    out
};

/// The named choices of a slot, in menu order. "Theme" and "Custom" are the menu's own, not listed here.
pub fn choices(slot: Slot) -> &'static [Named] {
    match slot {
        Slot::Background => &BACKGROUNDS,
        Slot::Secondary => &SECONDARIES,
        Slot::Accent => &ACCENT_NAMES,
        Slot::Surface => &SURFACES,
    }
}

/// What a name is worked out against: the theme's own background, then the background, text and accent in force
/// (a picked one, else the theme's). Any colour form parses; alpha is dropped.
#[derive(Clone, Copy, Debug)]
pub struct Ground<'a> {
    pub theme_bg: &'a str,
    pub bg: &'a str,
    pub text: &'a str,
    pub accent: &'a str,
}

/// A light ground, measured (rule 15).
pub fn is_light(bg: &str) -> bool {
    luminance(&opaque(bg, DEFAULT_GROUND)) > LIGHT_GROUND
}

fn hsl(h: f64, s: f64, l: f64) -> String {
    to_stored(&Rgba {
        a: 1.0,
        ..hsl_to_rgb(&Hsla {
            h,
            s: s * 100.0,
            l: l * 100.0,
            a: 1.0,
        })
    })
}

fn lightness(c: &str) -> f64 {
    let p = crate::colour::parse_colour(c).unwrap_or(Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    });
    rgb_to_hsl(&p).l / 100.0
}

fn background(id: &str, theme_bg: &str) -> Option<String> {
    let light = is_light(theme_bg);
    let l = lightness(theme_bg);
    let out = match id {
        "neutral" => hsl(0.0, 0.0, l),
        "deeper" if light => mix_hex(theme_bg, "#ffffff", 0.6),
        "deeper" => mix_hex(theme_bg, "#000000", 0.5),
        "lighter" if light => mix_hex(theme_bg, "#000000", 0.05),
        "lighter" => mix_hex(theme_bg, "#ffffff", 0.06),
        _ => {
            let (_, hue) = TINTS.iter().find(|(t, _)| t.id == id)?;
            if light {
                hsl(*hue, 0.42, l.min(0.93))
            } else {
                hsl(*hue, 0.24, l.max(0.085))
            }
        }
    };
    Some(out)
}

fn secondary(id: &str, bg: &str, text: &str, accent: &str) -> Option<String> {
    let light = is_light(bg);
    Some(match id {
        "same" => bg.to_string(),
        "deeper" if light => mix_hex(bg, "#000000", 0.08),
        "deeper" => mix_hex(bg, "#000000", 0.45),
        "lighter" => mix_hex(bg, text, 0.06),
        "accent-tint" => mix_hex(bg, accent, 0.12),
        _ => return None,
    })
}

fn surface(id: &str, bg: &str, text: &str, accent: &str) -> Option<String> {
    let toward = match id {
        "flat" => 0.0,
        "soft" => 0.06,
        "raised" => 0.10,
        "strong" => 0.15,
        "accent-tint" => return Some(mix_hex(bg, accent, 0.16)),
        _ => return None,
    };
    Some(mix_hex(bg, text, toward))
}

/// The colour a named choice paints on this ground, as `#rrggbb`; None for an id the slot does not offer.
pub fn named_colour(slot: Slot, id: &str, g: &Ground) -> Option<String> {
    let six = |c: &str| opaque(c, "#000000");
    let (theme_bg, bg, text, accent) = (six(g.theme_bg), six(g.bg), six(g.text), six(g.accent));
    match slot {
        Slot::Accent => ACCENTS
            .iter()
            .find(|(a, _)| a.id == id)
            .map(|(_, hex)| (*hex).to_string()),
        Slot::Background => background(id, &theme_bg),
        Slot::Secondary => secondary(id, &bg, &text, &accent),
        Slot::Surface => surface(id, &bg, &text, &accent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLARE: Ground = Ground {
        theme_bg: "#171717",
        bg: "#171717",
        text: "#dedacf",
        accent: "#fe8f34",
    };
    const PAPER: Ground = Ground {
        theme_bg: "#f6f4ee",
        bg: "#f6f4ee",
        text: "#2a2620",
        accent: "#3f8ccb",
    };

    #[test]
    fn every_choice_resolves_to_a_colour_on_dark_and_light() {
        for slot in [
            Slot::Background,
            Slot::Secondary,
            Slot::Accent,
            Slot::Surface,
        ] {
            for c in choices(slot) {
                for g in [&FLARE, &PAPER] {
                    let v = named_colour(slot, c.id, g)
                        .unwrap_or_else(|| panic!("{slot:?} {} resolves", c.id));
                    assert_eq!(v.len(), 7, "{slot:?} {} is #rrggbb: {v}", c.id);
                }
            }
            assert!(named_colour(slot, "nope", &FLARE).is_none());
        }
    }

    #[test]
    fn the_lists_are_the_mockups() {
        let names = |s| choices(s).iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(
            names(Slot::Accent),
            ["Ember", "Amber", "Red", "Rose", "Plum", "Indigo", "Blue", "Teal", "Green", "Grey"]
        );
        assert_eq!(
            names(Slot::Background),
            ["Neutral", "Deeper", "Lighter", "Warm", "Rose", "Plum", "Navy", "Teal", "Moss"]
        );
        assert_eq!(
            names(Slot::Surface),
            ["Flat", "Soft", "Raised", "Strong", "Accent tint"]
        );
        assert_eq!(
            names(Slot::Secondary),
            ["Same as background", "Deeper", "Lighter", "Accent tint"]
        );
    }

    /// A tint follows the theme's lightness: dark on a dark theme, light on a light one.
    #[test]
    fn background_tints_follow_the_themes_lightness() {
        for (n, _) in TINTS {
            let dark = named_colour(Slot::Background, n.id, &FLARE).expect("a tint");
            let light = named_colour(Slot::Background, n.id, &PAPER).expect("a tint");
            assert!(!is_light(&dark), "{} on Flare stays dark: {dark}", n.id);
            assert!(is_light(&light), "{} on Paper stays light: {light}", n.id);
        }
        assert_eq!(
            named_colour(Slot::Background, "neutral", &FLARE).as_deref(),
            Some("#171717")
        );
    }

    #[test]
    fn surface_and_secondary_are_measured_on_the_ground_in_force() {
        let picked = Ground {
            bg: "#303030",
            ..FLARE
        };
        assert_eq!(
            named_colour(Slot::Surface, "flat", &picked).as_deref(),
            Some("#303030")
        );
        assert_eq!(
            named_colour(Slot::Secondary, "same", &picked).as_deref(),
            Some("#303030")
        );
        assert_ne!(
            named_colour(Slot::Surface, "raised", &picked),
            named_colour(Slot::Surface, "raised", &FLARE)
        );
    }
}
