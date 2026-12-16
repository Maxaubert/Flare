//! A plugin's tint of Flare's top bar (`chrome.tint`, 2026-12-16, rule 1680) and the newest-wins picks it and the
//! tabs' limits share (`limits.set`, rule 1682).
//!
//! - **Colours by name.** A plugin names one of [`TintColour`]: the theme's accent, Flare's warning amber or its danger
//!   red. Never a hex: every fill here is one Flare has measured the inks for.
//! - **Inks.** On the fill, the words and icons take the theme's text if it reads at 4.5:1, else its on-accent ink,
//!   else white or black, whichever reads better (the mockup's `inkOn`). An inactive tab's title is that ink pulled
//!   toward the fill but never under 4.5:1 (`softOn`); the active tab has a 12 percent wash of the ink, and its own
//!   ink is picked again on the wash. [`tint_look`] is pure; [`repaint`] writes the `BarTint` global from the theme the
//!   window wears now, on a tint change and on every theme change (`chrome_apply::apply_chrome`).
//! - **Who wins.** [`Newest`]: one pick per plugin, the newest wins; a plugin that clears, stops or is removed takes its
//!   pick with it, and an older one shows again.

use flare_theme::ansi::{contrast_ratio, luminance, mix_hex};
use flare_theme::colour_contrast::composite;
use slint::{Color, Global};

use crate::{AppWindow, BarTint, Theme};

/// The colours a plugin may tint the top bar with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TintColour {
    /// The theme's accent (`--p-accent`): orange in the stock theme.
    Accent,
    /// Flare's warning amber, the dark or the light one by the theme.
    Warn,
    /// Flare's danger red (the dialogs' danger fill).
    Danger,
}

impl TintColour {
    pub const ALL: [TintColour; 3] = [TintColour::Accent, TintColour::Warn, TintColour::Danger];

    pub fn name(self) -> &'static str {
        match self {
            TintColour::Accent => "accent",
            TintColour::Warn => "warn",
            TintColour::Danger => "danger",
        }
    }

    pub fn parse(s: &str) -> Option<TintColour> {
        TintColour::ALL.into_iter().find(|c| c.name() == s)
    }

    /// The names, for an error message.
    pub fn names() -> String {
        TintColour::ALL.map(TintColour::name).join(", ")
    }

    /// `BarTint.kind`: 0 is none.
    fn kind(self) -> i32 {
        match self {
            TintColour::Accent => 1,
            TintColour::Warn => 2,
            TintColour::Danger => 3,
        }
    }

    fn from_kind(k: i32) -> Option<TintColour> {
        TintColour::ALL.into_iter().find(|c| c.kind() == k)
    }
}

/// Flare's warning amber on a dark and on a light theme (`SettingsFixed.warn-dark`, `warn-light`).
pub const WARN_DARK: &str = "#e0a84b";
pub const WARN_LIGHT: &str = "#a46400";
/// Flare's danger red (`Theme.danger-fill`).
pub const DANGER: &str = "#b4353f";

/// What the theme gives the tint.
#[derive(Clone, Debug)]
pub struct ThemeInks {
    /// `--p-accent`, `--p-text`, `--p-on-accent`, `--p-tabs`: any may carry alpha.
    pub accent: String,
    pub text: String,
    pub on_accent: String,
    /// What the bar lies on, for a colour with alpha.
    pub ground: String,
    pub light: bool,
}

/// The tinted bar's colours, opaque `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TintLook {
    pub fill: String,
    /// Words, icons and window buttons on the fill.
    pub ink: String,
    /// An inactive tab's title.
    pub soft: String,
    /// The active tab's title and close, on the 12 percent wash of [`TintLook::ink`].
    pub active: String,
    /// Under a hovered tab or button: the fill moved 14 percent away from the ink (toward black under a light ink,
    /// toward white under a dark one), so the ink reads better on it than on the fill, never worse.
    pub hover: String,
}

/// The wash the active tab wears, as a share of the ink.
pub const WASH: f64 = 0.12;
/// How far a hovered tab or button's ground (`BarTint.hover`) moves from the fill, away from the ink.
pub const HOVER: f64 = 0.14;

fn ink_on(bg: &str, t: &ThemeInks) -> String {
    let text = composite(&t.text, bg);
    if contrast_ratio(&text, bg) >= 4.5 {
        return text;
    }
    let on = composite(&t.on_accent, bg);
    if contrast_ratio(&on, bg) >= 4.5 {
        return on;
    }
    if contrast_ratio("#ffffff", bg) >= contrast_ratio("#000000", bg) {
        "#ffffff".into()
    } else {
        "#000000".into()
    }
}

fn soft_on(ink: &str, bg: &str) -> String {
    let mut t = 0.3;
    while t > 0.0 && contrast_ratio(&mix_hex(ink, bg, t), bg) < 4.5 {
        t -= 0.05;
    }
    mix_hex(ink, bg, f64::max(t, 0.0))
}

/// The tinted bar for `colour` on the theme `t`.
pub fn tint_look(colour: TintColour, t: &ThemeInks) -> TintLook {
    let ground = composite(&t.ground, "#000000");
    let fill = match colour {
        TintColour::Accent => composite(&t.accent, &ground),
        TintColour::Warn if t.light => WARN_LIGHT.to_string(),
        TintColour::Warn => WARN_DARK.to_string(),
        TintColour::Danger => DANGER.to_string(),
    };
    let ink = ink_on(&fill, t);
    let soft = soft_on(&ink, &fill);
    let wash = mix_hex(&fill, &ink, WASH);
    let active = ink_on(&wash, t);
    let away = if luminance(&ink) > luminance(&fill) {
        "#000000"
    } else {
        "#ffffff"
    };
    let hover = mix_hex(&fill, away, HOVER);
    TintLook {
        fill,
        ink,
        soft,
        active,
        hover,
    }
}

fn hex(c: Color) -> String {
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        c.red(),
        c.green(),
        c.blue(),
        c.alpha()
    )
}

/// Paints the top bar in `colour`, or plain for None, from the theme the window wears now.
pub fn paint(app: &AppWindow, colour: Option<TintColour>) {
    let bar = BarTint::get(app);
    bar.set_kind(colour.map_or(0, TintColour::kind));
    let Some(colour) = colour else {
        bar.set_on(false);
        return;
    };
    let th = Theme::get(app);
    let t = ThemeInks {
        accent: hex(th.get_accent()),
        text: hex(th.get_text()),
        on_accent: hex(th.get_on_accent()),
        ground: hex(th.get_tabs()),
        light: th.get_light(),
    };
    let look = tint_look(colour, &t);
    let c = crate::chrome_apply::colour;
    bar.set_fill(c(&look.fill));
    bar.set_ink(c(&look.ink));
    bar.set_soft(c(&look.soft));
    bar.set_active_ink(c(&look.active));
    bar.set_hover(c(&look.hover));
    bar.set_on(true);
}

/// The theme changed: the tint in force is painted again with the new theme's colours.
pub fn repaint(app: &AppWindow) {
    let now = TintColour::from_kind(BarTint::get(app).get_kind());
    if now.is_some() {
        paint(app, now);
    }
}

/// One pick per plugin, oldest first: the newest wins.
#[derive(Clone, Debug)]
pub struct Newest<T> {
    picks: Vec<(String, T)>,
}

impl<T> Default for Newest<T> {
    fn default() -> Self {
        Newest { picks: Vec::new() }
    }
}

impl<T: Copy + PartialEq> Newest<T> {
    /// The plugin's pick, now the newest. True when what is in force changed.
    pub fn set(&mut self, plugin: &str, v: T) -> bool {
        let before = self.now();
        self.picks.retain(|(p, _)| p != plugin);
        self.picks.push((plugin.to_string(), v));
        before != self.now()
    }

    /// The plugin's pick goes. `(had one, what is in force changed)`.
    pub fn clear(&mut self, plugin: &str) -> (bool, bool) {
        let before = self.now();
        let n = self.picks.len();
        self.picks.retain(|(p, _)| p != plugin);
        (self.picks.len() != n, before != self.now())
    }

    /// What is in force: the newest pick.
    pub fn now(&self) -> Option<T> {
        self.picks.last().map(|(_, v)| *v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets() -> Vec<(String, ThemeInks)> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../flare-theme/tests/fixtures/chrome_presets.json"
        );
        let all: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).unwrap();
        let mut out = Vec::new();
        for (name, v) in all.as_object().unwrap() {
            for look in ["theme", "glass"] {
                let Some(th) = v.get(look) else { continue };
                let get = |k: &str| th[k].as_str().unwrap().to_string();
                let ground = composite(&get("--p-bg-solid"), "#000000");
                let light = flare_theme::ansi::luminance(&ground) > 0.4;
                for bar in ["--p-tabs", "--p-secondary"] {
                    out.push((
                        format!("{name} {look} {bar}"),
                        ThemeInks {
                            accent: get("--p-accent"),
                            text: get("--p-text"),
                            on_accent: get("--p-on-accent"),
                            ground: composite(&get(bar), &ground),
                            light,
                        },
                    ));
                }
            }
        }
        assert!(out.len() > 20, "the presets are read");
        out
    }

    /// Rule 1680: on every preset, in both bars and for every colour, the words read at 4.5:1 on the fill, an inactive
    /// tab's title too, and the active tab's on its wash.
    #[test]
    fn every_tint_reads_on_every_theme() {
        for (name, t) in presets() {
            for c in TintColour::ALL {
                let l = tint_look(c, &t);
                let wash = mix_hex(&l.fill, &l.ink, WASH);
                for (what, ink, bg) in [
                    ("ink", &l.ink, &l.fill),
                    ("soft", &l.soft, &l.fill),
                    ("active", &l.active, &wash),
                ] {
                    let r = contrast_ratio(ink, bg);
                    assert!(
                        r >= 4.5,
                        "{name} {}: {what} {ink} on {bg} is {r:.2}",
                        c.name()
                    );
                }
            }
        }
    }

    /// Rule 1680: a hovered tab or button on the tint shows the ink on `BarTint.hover`: it still reads at 4.5:1 on
    /// every preset (a wash of the ink itself fell to 3.7:1 on Paper's warn).
    #[test]
    fn the_ink_reads_on_the_hover_wash_on_every_theme() {
        let mut bad = Vec::new();
        for (name, t) in presets() {
            for c in TintColour::ALL {
                let l = tint_look(c, &t);
                let hover = &l.hover;
                let r = contrast_ratio(&l.ink, hover);
                if r < 4.5 {
                    bad.push(format!(
                        "{name} {}: {} on {hover} is {r:.2}",
                        c.name(),
                        l.ink
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The stock theme's accent is the fill, its on-accent ink the words (the mockup's tint 1).
    #[test]
    fn the_stock_accent_tint_is_the_mockups() {
        let t = ThemeInks {
            accent: "#fe8f34".into(),
            text: "#dedacf".into(),
            on_accent: "#0b0b0f".into(),
            ground: "#171717".into(),
            light: false,
        };
        let l = tint_look(TintColour::Accent, &t);
        assert_eq!(l.fill, "#fe8f34");
        assert_eq!(l.ink, "#0b0b0f");
        assert_ne!(l.soft, l.ink, "an inactive title is softer");
        assert_eq!(TintColour::parse("accent"), Some(TintColour::Accent));
        assert_eq!(TintColour::parse("#ff0000"), None);
        assert_eq!(TintColour::names(), "accent, warn, danger");
    }

    #[test]
    fn the_newest_pick_wins_and_a_cleared_one_gives_way() {
        let mut n: Newest<u8> = Newest::default();
        assert!(n.set("a", 1));
        assert!(n.set("b", 2));
        assert_eq!(n.now(), Some(2));
        assert!(!n.set("b", 2), "the same pick changes nothing");
        assert_eq!(n.clear("b"), (true, true));
        assert_eq!(n.now(), Some(1));
        assert_eq!(n.clear("b"), (false, false));
        assert!(n.set("a", 3));
        assert_eq!(n.clear("a"), (true, true));
        assert_eq!(n.now(), None);
    }
}
