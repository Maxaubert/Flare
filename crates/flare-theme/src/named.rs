//! Rule 1490: each hue slot of the sixteen reads as its name, whatever theme is worn (Max, 2026-12-06: "if py asks
//! for green or ps asks for blue it should be green and blue"). The one place the hue families live: a
//! red, yellow, green, cyan, blue or magenta slot sits in its HSL hue family with enough chroma to read as
//! a colour, and a green reads apart from an accent that is a colour and not itself a green. Black and
//! white are left as each preset drew them. Presets are held to it (tests below); a Custom palette a person
//! made is left as it is. `tools/oracle/fit_named.mjs` mirrors these numbers when it fits the presets.

use crate::ansi::idx;
use crate::colour::{parse_colour, rgb_to_hsl};
use crate::oklab::to_lab;

/// The name a slot carries: the low eight and the bright eight share them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
}

impl Named {
    /// The name of slot `i` (0 to 15).
    pub fn of_slot(i: usize) -> Named {
        [
            Named::Black,
            Named::Red,
            Named::Green,
            Named::Yellow,
            Named::Blue,
            Named::Magenta,
            Named::Cyan,
            Named::White,
        ][i % 8]
    }

    /// The HSL hues the name covers, `[from, to)` in degrees (red wraps through 0). `None` for black and
    /// white, which have no hue to hold (each preset keeps its own). The families do not overlap: one hue, at most one name. The
    /// gaps (orange 20 to 33, chartreuse 70 to 75) read as no name. The red and yellow edges sit in the
    /// empty stretches between the presets' own hues (no preset slot falls between 332.7 and 338.4, or
    /// between 20.2 and 35.0), so a curated pink-red or gold is not moved for a degree or two.
    pub fn hues(self) -> Option<(f64, f64)> {
        match self {
            Named::Red => Some((336.0, 20.0)),
            Named::Yellow => Some((33.0, 70.0)),
            Named::Green => Some((75.0, 165.0)),
            Named::Cyan => Some((165.0, 199.0)),
            Named::Blue => Some((199.0, 245.0)),
            Named::Magenta => Some((245.0, 336.0)),
            Named::Black | Named::White => None,
        }
    }
}

/// The OKLCH chroma a hue slot keeps on its own ground: below it a slot reads as grey (Solarized's old
/// bright green `#93a1a1` is 0.016). Soft themes keep their softness above it (Nord's softest is 0.043).
pub const MIN_CHROMA: f64 = 0.04;

/// Degrees of hue between a green and the accent for the two to read apart (PT `marksApart`'s turn).
pub const ACCENT_APART: f64 = 20.0;

/// An accent below this HSL saturation (0 to 1) is a grey and never reads as a colour.
const GREY_ACCENT: f64 = 0.25;

/// HSL hue of a colour, 0 to 360 (0 for an unparseable one).
pub fn hue(hex: &str) -> f64 {
    parse_colour(hex).map_or(0.0, |c| rgb_to_hsl(&c).h)
}

/// OKLCH chroma of a colour.
pub fn chroma(hex: &str) -> f64 {
    let [_, a, b] = to_lab(hex);
    a.hypot(b)
}

fn in_hues(h: f64, (from, to): (f64, f64)) -> bool {
    if from < to {
        h >= from && h < to
    } else {
        h >= from || h < to
    }
}

/// Slot `i` coloured `hex` sits in its name's hue family (black and white always do: they have no hue family).
pub fn in_family(i: usize, hex: &str) -> bool {
    Named::of_slot(i)
        .hues()
        .is_none_or(|range| in_hues(hue(hex), range))
}

/// Slot `i` coloured `hex` reads as its name: in its family, with chroma enough to be a colour.
pub fn reads_as_named(i: usize, hex: &str) -> bool {
    in_family(i, hex) && (Named::of_slot(i).hues().is_none() || chroma(hex) >= MIN_CHROMA)
}

/// An accent the greens must read apart from: a colour (not a grey) that is not itself a green (a theme
/// whose accent is green, such as Moss or Monokai, chose to match its greens).
pub fn accent_counts(accent: &str) -> bool {
    parse_colour(accent).is_some_and(|c| {
        let hsl = rgb_to_hsl(&c);
        hsl.s / 100.0 >= GREY_ACCENT
            && !in_hues(hsl.h, Named::Green.hues().expect("green has hues"))
    })
}

/// A green reads apart from the accent: their hues are `ACCENT_APART` degrees apart or more.
pub fn green_apart_from_accent(green: &str, accent: &str) -> bool {
    let turn = (hue(green) - hue(accent)).abs();
    turn.min(360.0 - turn) >= ACCENT_APART
}

/// What in a palette on its own ground does not read as its name: each slot out of its family or too
/// grey, a green that reads as the accent. Empty when the palette holds rule 1490.
pub fn misnamed(slots: &[&str; 16], accent: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = (0..16)
        .filter(|&i| !reads_as_named(i, slots[i]))
        .map(|i| {
            format!(
                "slot {i} {:?} {} (hue {:.1}, chroma {:.3})",
                Named::of_slot(i),
                slots[i],
                hue(slots[i]),
                chroma(slots[i])
            )
        })
        .collect();
    if let Some(a) = accent.filter(|a| accent_counts(a)) {
        for i in [idx::GREEN, idx::BRIGHT_GREEN] {
            if !green_apart_from_accent(slots[i], a) {
                out.push(format!(
                    "slot {i} green {} reads as the accent {a}",
                    slots[i]
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::presets;
    use crate::resolve::{on_ground, resolve_preset, TermTheme};

    fn sixteen(t: &TermTheme) -> [&str; 16] {
        std::array::from_fn(|i| t.ansi_at(i).expect("sixteen"))
    }

    /// Grounds a person can pick: dark, light, a blue, the extremes, a mid grey and a violet (the two
    /// where the floor walk turns a slot most).
    const PICKED: [&str; 8] = [
        "#171717", "#f4f1ea", "#203040", "#1d3fbf", "#000000", "#ffffff", "#a6a6a6", "#7575f0",
    ];

    /// Degrees a slot may drift past its family's edge on a picked ground. The floor walk mixes a slot
    /// toward white or black in sRGB, which can turn its HSL hue by about a degree; a preset hue that
    /// sits a degree inside an edge (the derived bright blue at 199.9) can then cross it. Three degrees
    /// holds every preset on 213 swept grounds (2026-12-06); no one can see a turn that small.
    const GROUND_SLACK: f64 = 3.0;

    /// Slot `i` coloured `hex` sits in its family or within `GROUND_SLACK` of it.
    fn near_family(i: usize, hex: &str) -> bool {
        Named::of_slot(i).hues().is_none_or(|(from, to)| {
            let wide = (
                (from - GROUND_SLACK).rem_euclid(360.0),
                (to + GROUND_SLACK).rem_euclid(360.0),
            );
            in_hues(hue(hex), wide)
        })
    }

    #[test]
    fn every_preset_reads_as_its_names_on_its_own_ground() {
        let bad: Vec<String> = presets()
            .iter()
            .flat_map(|p| {
                let t = resolve_preset(p);
                misnamed(&sixteen(&t), p.accent)
                    .into_iter()
                    .map(move |m| format!("{}: {m}", p.id))
            })
            .collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// On a picked ground the floor walk moves a slot toward white or black, which keeps its hue to
    /// within `GROUND_SLACK`; a slot it bleaches to a grey has no hue left to judge, so only a slot that
    /// is still a colour is held.
    #[test]
    fn every_preset_keeps_its_hues_on_a_picked_ground() {
        let mut bad = Vec::new();
        for p in presets() {
            for g in PICKED {
                let t = on_ground(&resolve_preset(p), Some(g));
                for (i, c) in sixteen(&t).iter().enumerate() {
                    if chroma(c) >= MIN_CHROMA && !near_family(i, c) {
                        bad.push(format!("{} on {g}: slot {i} {c} hue {:.1}", p.id, hue(c)));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn the_hue_families_do_not_overlap() {
        let names = [
            Named::Red,
            Named::Yellow,
            Named::Green,
            Named::Cyan,
            Named::Blue,
            Named::Magenta,
        ];
        for tenth in 0..3600 {
            let h = f64::from(tenth) / 10.0;
            let n = names
                .iter()
                .filter(|n| in_hues(h, n.hues().expect("a hue name")))
                .count();
            assert!(n <= 1, "hue {h} is in {n} families");
        }
    }

    #[test]
    fn the_cases_behind_the_rule_do_not_read_as_their_names() {
        // Volt's old greens, two degrees from its lime accent.
        assert!(!reads_as_named(idx::GREEN, "#c6f41f"));
        assert!(!reads_as_named(idx::BRIGHT_GREEN, "#e2ff5c"));
        assert!(!green_apart_from_accent("#c6f41f", "#d8ff26"));
        // An olive green beside a yellow (Gruvbox, Solarized), a grey bright green, a purple blue, an
        // orange magenta, a teal blue.
        assert!(!reads_as_named(idx::GREEN, "#98971a"));
        assert!(!reads_as_named(idx::BRIGHT_GREEN, "#93a1a1"));
        assert!(!reads_as_named(idx::BLUE, "#bd93f9"));
        assert!(!reads_as_named(idx::MAGENTA, "#ff9d00"));
        assert!(!reads_as_named(idx::BLUE, "#458588"));
        // And the colours a program expects do.
        for (i, c) in [
            (idx::RED, "#ff0000"),
            (idx::GREEN, "#00c000"),
            (idx::YELLOW, "#e0c000"),
            (idx::BLUE, "#2060ff"),
            (idx::MAGENTA, "#d040d0"),
            (idx::CYAN, "#00c0c0"),
        ] {
            assert!(reads_as_named(i, c), "{c}");
            assert!(reads_as_named(i + 8, c), "{c}");
        }
    }

    #[test]
    fn a_grey_or_green_accent_does_not_count() {
        assert!(!accent_counts("#9a9a9a"));
        assert!(!accent_counts("#3fcf5a"));
        assert!(accent_counts("#d8ff26"));
        assert!(accent_counts("#fe8f34"));
    }

    #[test]
    fn the_edges_sit_between_the_curated_hues() {
        // Monokai's pink-red (hue 338.4) is a red; the golds at hue 35 (Tokyo Night, Monokai, Latte) are
        // yellows; Horizon's peach (hue 20.2) is an orange, not a yellow.
        assert!(reads_as_named(idx::RED, "#f92672"));
        assert!(reads_as_named(idx::YELLOW, "#e0af68"));
        assert!(reads_as_named(idx::YELLOW, "#f4bf75"));
        assert!(reads_as_named(idx::YELLOW, "#df8e1d"));
        assert!(!reads_as_named(idx::YELLOW, "#fab795"));
        // Gruvbox's magenta (hue 332.7) stays a magenta.
        assert!(reads_as_named(idx::MAGENTA, "#b16286"));
    }

    #[test]
    fn the_ground_slack_lets_a_degree_of_drift_through_and_no_more() {
        // Derived bright blue (hue 199.9) on #7575f0 lands at hue 198.9, a degree into cyan.
        assert!(!in_family(idx::BRIGHT_BLUE, "#193e4f"));
        assert!(near_family(idx::BRIGHT_BLUE, "#193e4f"));
        // A cyan is not a blue, slack or not.
        assert!(!near_family(idx::BLUE, "#00c0c0"));
    }
}
