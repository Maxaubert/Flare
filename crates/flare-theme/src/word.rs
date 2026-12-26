//! The colours of the start screen's word, FLARE built from blocks: they follow the app icon, and the theme only keeps
//! them readable. The letters wear the icon's background, their feet its two flame colours.
//!
//! One pure function, [`word_ink`]: an icon's three colours and the theme's ground and text in, the word's colours out.
//! - Black, white or grey that would not show becomes the theme's text colour.
//! - A black flame on a bright icon is white hot on a dark theme and stays black on a light one.
//! - Another colour is made lighter on a dark theme and darker on a light one until it reads at [`FLOOR`].
//! - Yellow on a light theme cannot be both yellow and readable: it stays yellow and its blocks get a thin edge in the
//!   text colour ([`WordInk::edged`]).

use crate::ansi::{contrast_ratio, ensure_contrast, mix_hex};
use crate::oklab::{ok_lightness, strongest, to_lab, Lab};

/// The three colours of an app icon the word reads: its background and the lower and upper tone of its flame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconParts {
    pub plate: &'static str,
    pub low: &'static str,
    pub high: &'static str,
}

/// Each icon of the picker (its stored word) and its parts, read off the artwork in `assets/icon`.
pub const ICON_PARTS: [(&str, IconParts); 12] = [
    ("original", parts("#302f2b", "#ff4800", "#ffc500")),
    ("liquid-glass", parts("#181818", "#e49a04", "#ffe48b")),
    ("high-voltage", parts("#090909", "#f2ff00", "#ffff00")),
    ("daybreak", parts("#fff0f5", "#f45bb5", "#49baff")),
    ("hazard-reverse", parts("#f4ff00", "#222222", "#555555")),
    ("safety-orange", parts("#ff5915", "#363335", "#696165")),
    ("blue-enamel", parts("#e5eaf4", "#388aff", "#98efff")),
    ("raspberry-lacquer", parts("#222022", "#e42b65", "#ffbed9")),
    ("lemon-ink", parts("#181818", "#ff9300", "#fff57d")),
    ("jade-glass", parts("#0e3b32", "#168765", "#72ffd1")),
    ("citrus-punch", parts("#f35530", "#ffc200", "#ffff93")),
    ("cobalt-electric", parts("#233eca", "#4aa1ff", "#abfcff")),
];

const fn parts(plate: &'static str, low: &'static str, high: &'static str) -> IconParts {
    IconParts { plate, low, high }
}

/// The parts of an icon; the original's for a word that is not one.
pub fn icon_parts(id: &str) -> IconParts {
    ICON_PARTS
        .iter()
        .find(|(have, _)| *have == id)
        .map_or(ICON_PARTS[0].1, |(_, p)| *p)
}

/// What the theme gives the word: the solid ground, the text colour, and whether the ground is a light one.
#[derive(Clone, Copy, Debug)]
pub struct Ground<'a> {
    pub ground: &'a str,
    pub text: &'a str,
    pub light: bool,
}

/// The contrast every part of the word has with the ground, or its edge has (WCAG for large shapes: 3 to 1).
pub const FLOOR: f64 = 3.0;
/// What a colour is moved to: a little over the floor, so a rounded channel cannot fall under it.
const AIM: f64 = 3.05;
/// How far apart (OKLab) the two tones of the feet stay.
const APART: f64 = 0.11;

/// The word's colours on one theme, each a `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordInk {
    /// The letters.
    pub body: String,
    /// The lower and the upper flame tone of their feet.
    pub low: String,
    pub high: String,
    /// The thin edge around a block that is too pale for a light ground: the text colour.
    pub edge: String,
    ground: String,
    light: bool,
}

impl WordInk {
    /// Whether a block of this colour needs its edge: a pale one on a light ground.
    pub fn edged(&self, colour: &str) -> bool {
        self.light && contrast_ratio(colour, &self.ground) < FLOOR
    }

    /// The colour of a block at `heat`: the letters' own while it is cold, the lower flame tone from about 0.4 and the
    /// upper one from 0.9.
    pub fn heated(&self, heat: f64) -> String {
        if heat <= 0.25 {
            self.body.clone()
        } else if heat < 0.7 {
            mix_hex(&self.body, &self.low, ease(0.31, 0.41, heat))
        } else {
            mix_hex(&self.low, &self.high, ease(0.7, 0.9, heat))
        }
    }
}

/// 0 up to `a`, 1 from `b`, smooth between them.
pub fn ease(a: f64, b: f64, x: f64) -> f64 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn chroma(c: &str) -> f64 {
    let [_, a, b] = to_lab(c);
    a.hypot(b)
}

fn hue(c: &str) -> f64 {
    let [_, a, b] = to_lab(c);
    b.atan2(a)
}

/// How different two colours look (the distance in OKLab).
fn apart(p: &str, q: &str) -> f64 {
    let ([l, a, b], [m, c, d]): (Lab, Lab) = (to_lab(p), to_lab(q));
    ((l - m).powi(2) + (a - c).powi(2) + (b - d).powi(2)).sqrt()
}

/// Black, white and the greys between them.
fn grey(c: &str) -> bool {
    chroma(c) < 0.06
}

fn yellow(c: &str) -> bool {
    let deg = hue(c).to_degrees();
    chroma(c) > 0.07 && deg > 74.0 && deg < 125.0
}

/// A colour moved by lightness until it reads: up on a dark ground, down on a light one. Orange stays orange on the way
/// down (it would turn olive), and yellow on a light ground does not move: it gets its edge.
fn lift(c: &str, g: Ground) -> String {
    if contrast_ratio(c, g.ground) >= AIM || (g.light && yellow(c)) {
        return c.to_string();
    }
    let (l0, strength, deg) = (ok_lightness(c), chroma(c), hue(c).to_degrees());
    for i in 1..=100 {
        let k = f64::from(i) / 100.0;
        let (l, h) = if g.light {
            let warm = deg > 55.0 && deg < 125.0;
            let h = if warm {
                deg + (55.0 - deg) * (k * 4.0).min(1.0)
            } else {
                deg
            };
            (l0 * (1.0 - k), h)
        } else {
            (l0 + (1.0 - l0) * k, deg)
        };
        let n = strongest(l, strength, h.to_radians());
        if contrast_ratio(&n, g.ground) >= AIM {
            return n;
        }
    }
    g.text.to_string()
}

/// One part of the icon as the word wears it on this theme.
fn fit(c: &str, g: Ground) -> String {
    let lost = || contrast_ratio(c, g.ground) < 4.5 || (!g.light && ok_lightness(c) < 0.6);
    if grey(c) && lost() {
        g.text.to_string()
    } else {
        lift(c, g)
    }
}

/// Two tones that must not melt together: the lower one steps away from the upper one, else the upper one gets paler.
/// Neither goes under the floor.
fn part(low: String, high: String, g: Ground) -> (String, String) {
    if apart(&low, &high) >= APART {
        return (low, high);
    }
    let (is_grey, is_yellow) = (grey(&low), yellow(&low));
    let (l, strength, h) = (ok_lightness(&low), chroma(&low), hue(&low));
    for i in 1..60 {
        let k = f64::from(i);
        let n = if is_grey {
            mix_hex(&low, g.ground, k / 60.0)
        } else {
            // A yellow goes toward amber, never toward olive.
            let h = if is_yellow {
                h + (1.36 - h) * (k / 12.0).min(1.0)
            } else {
                h
            };
            strongest(l - k * 0.01, strength, h)
        };
        if contrast_ratio(&n, g.ground) < AIM && !yellow(&n) {
            break;
        }
        if apart(&n, &high) >= APART {
            return (n, high);
        }
    }
    let (l, strength, h) = (ok_lightness(&high), chroma(&high), hue(&high));
    for i in 1..60 {
        let k = f64::from(i);
        let n = if is_grey {
            mix_hex(&high, "#ffffff", k / 60.0)
        } else {
            strongest((l + k * 0.01).min(1.0), strength, h)
        };
        if contrast_ratio(&n, g.ground) < AIM {
            break;
        }
        if apart(&low, &n) >= APART {
            return (low, n);
        }
    }
    (low, high)
}

/// The word's colours for an icon on a theme (see the module's words).
pub fn word_ink(icon: IconParts, theme: Ground) -> WordInk {
    // A person can pick a text colour that does not read on their own ground; the word still does.
    let text = ensure_contrast(theme.text, theme.ground, FLOOR);
    let g = Ground {
        text: &text,
        ..theme
    };
    let mut body = fit(icon.plate, g);
    let (mut low, mut high);
    let cut = grey(icon.low) && grey(icon.high) && !grey(icon.plate);
    if cut && !g.light {
        // A black flame cut out of a bright icon: white hot on a dark ground.
        low = mix_hex(&body, "#ffffff", 0.56);
        high = mix_hex(&body, "#ffffff", 0.94);
    } else {
        low = fit(icon.low, g);
        high = fit(icon.high, g);
    }
    if !cut {
        (low, high) = part(low, high, g);
    }
    if apart(&body, &low).min(apart(&body, &high)) < 0.09 && !grey(icon.low) {
        body.clone_from(&text);
    }
    let mut ink = WordInk {
        body,
        low,
        high,
        edge: text.clone(),
        ground: g.ground.to_string(),
        light: g.light,
    };
    // A middle grey ground can leave a tone no room: the text colour then.
    let lost = |c: &str| contrast_ratio(c, &ink.ground) < FLOOR && !ink.edged(c);
    let (b, l, h) = (lost(&ink.body), lost(&ink.low), lost(&ink.high));
    for (gone, c) in [(b, &mut ink.body), (l, &mut ink.low), (h, &mut ink.high)] {
        if gone {
            c.clone_from(&text);
        }
    }
    ink
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{apply_look, ColourOverrides, LookInput};
    use crate::preset::{find_preset, presets};

    /// The ground, the text and the mode of a look with these picks, as the window wears them.
    fn look(bg: Option<&str>, fg: Option<&str>) -> (String, String, bool) {
        let look = apply_look(&LookInput {
            overrides: ColourOverrides {
                background: bg.map(str::to_string),
                text: fg.map(str::to_string),
                ..ColourOverrides::default()
            },
            ..LookInput::default()
        });
        let var = |k: &str| look.chrome.vars.get(k).cloned().expect("a chrome token");
        (var("--p-bg-solid"), var("--p-text"), look.light)
    }

    fn theme(id: &str) -> (String, String, bool) {
        let p = find_preset(id).expect("a preset");
        look(Some(p.bg), Some(p.fg))
    }

    fn ink(icon: &str, (ground, text, light): &(String, String, bool)) -> WordInk {
        let light = *light;
        word_ink(
            icon_parts(icon),
            Ground {
                ground,
                text,
                light,
            },
        )
    }

    /// Every part reads: 3 to 1 with the ground, or its edge does.
    fn assert_reads(what: &str, w: &WordInk) {
        for (name, c) in [("letters", &w.body), ("low", &w.low), ("high", &w.high)] {
            let seen = if w.edged(c) { &w.edge } else { c };
            let r = contrast_ratio(seen, &w.ground);
            assert!(r >= FLOOR, "{what}: the {name} {c} read at {r:.2} to 1");
        }
    }

    #[test]
    fn every_part_reads_with_every_icon_on_every_theme() {
        let mut themes: Vec<(String, (String, String, bool))> = presets()
            .iter()
            .map(|p| (p.id.to_string(), look(Some(p.bg), Some(p.fg))))
            .collect();
        themes.push(("the default look".into(), look(None, None)));
        for (name, t) in &themes {
            for (icon, _) in ICON_PARTS {
                assert_reads(&format!("{icon} on {name}"), &ink(icon, t));
            }
        }
    }

    /// The background and the text are free picks since themes went: greys and strong colours read too, and a text
    /// that does not read on its own ground does not take the word with it.
    #[test]
    fn every_part_reads_on_any_picked_ground() {
        let mut grounds: Vec<String> = (0..=16)
            .map(|i| {
                let v = (i * 16).min(255);
                format!("#{v:02x}{v:02x}{v:02x}")
            })
            .collect();
        for c in [
            "#ff0000", "#00ff00", "#0000ff", "#ffff00", "#ff8800", "#884400",
        ] {
            grounds.push(c.to_string());
        }
        for bg in &grounds {
            for fg in [None, Some("#808080"), Some(bg.as_str())] {
                let t = look(Some(bg), fg);
                for (icon, _) in ICON_PARTS {
                    assert_reads(&format!("{icon} on {bg} with text {fg:?}"), &ink(icon, &t));
                }
            }
        }
    }

    #[test]
    fn only_a_pale_colour_on_a_light_ground_has_an_edge() {
        for p in presets() {
            let t = look(Some(p.bg), Some(p.fg));
            for (icon, _) in ICON_PARTS {
                let w = ink(icon, &t);
                for c in [&w.body, &w.low, &w.high] {
                    if w.edged(c) {
                        assert!(t.2, "{icon} on {}: an edge on a dark ground", p.id);
                        assert!(yellow(c), "{icon} on {}: {c} is no yellow", p.id);
                    }
                }
            }
        }
    }

    #[test]
    fn the_original_keeps_its_flame_and_the_letters_take_the_text() {
        let t = theme("pt-default");
        let w = ink("original", &t);
        assert_eq!((w.low.as_str(), w.high.as_str()), ("#ff4800", "#ffc500"));
        assert_eq!(w.body, t.1);
        // An unknown word is the original.
        assert_eq!(ink("no-such-icon", &t), w);
    }

    #[test]
    fn a_bright_icon_colours_the_letters() {
        let w = ink("cobalt-electric", &theme("paper"));
        assert_eq!(w.body, "#233eca");
        let w = ink("safety-orange", &theme("pt-default"));
        assert_eq!(w.body, "#ff5915");
    }

    #[test]
    fn a_black_flame_is_white_hot_on_dark_and_black_on_light() {
        let w = ink("hazard-reverse", &theme("pt-default"));
        assert_eq!(w.body, "#f4ff00");
        assert!(
            ok_lightness(&w.high) > 0.97 && ok_lightness(&w.low) > 0.9,
            "{w:?}"
        );
        let w = ink("hazard-reverse", &theme("paper"));
        assert_eq!((w.low.as_str(), w.high.as_str()), ("#222222", "#555555"));
        assert!(w.edged(&w.body), "the yellow letters have their edge");
    }

    #[test]
    fn yellow_stays_yellow_on_a_light_theme_with_an_edge() {
        let t = theme("paper");
        let w = ink("high-voltage", &t);
        assert_eq!(w.high, "#ffff00");
        assert!(w.edged(&w.high) && w.edged(&w.low));
        assert_eq!(w.edge, t.1);
        assert_eq!(w.body, "#090909", "black shows on paper and stays");
        // The two tones do not melt together.
        assert!(apart(&w.low, &w.high) >= APART);
    }

    /// The heat of the fall ends in the three colours of the word at rest.
    #[test]
    fn heat_goes_from_the_letters_over_the_low_tone_to_the_high_one() {
        let w = ink("original", &theme("pt-default"));
        assert_eq!(w.heated(0.0), w.body);
        assert_eq!(w.heated(0.25), w.body);
        assert_eq!(w.heated(0.57), w.low);
        assert_eq!(w.heated(1.0), w.high);
    }
}
