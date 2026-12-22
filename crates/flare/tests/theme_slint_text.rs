//! Task 22: the theme tokens are settable (`in` properties), each holding its Prism Terminal pt-default
//! value. These read the .slint text and the flare-theme fixtures, so they need no Slint build.

use flare_theme::ansi::contrast_ratio;
use flare_theme::chrome::{FLARE_EXTRA_TOKENS, chrome_tokens as tokens_of};
use flare_theme::edges::DEFAULT_WINDOW_EDGES;
use flare_theme::marks::Mode;
use flare_theme::preset::{HOST_DEFAULT_THEME, presets};
use flare_theme::resolve::resolve_preset;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

/// One `in` / `out` / `in-out` property declared in theme.slint.
#[derive(Debug)]
struct Decl {
    qualifier: String,
    ty: String,
    name: String,
    value: String,
}

fn theme_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("ui")
        .join("theme.slint");
    fs::read_to_string(path).expect("read theme.slint")
}

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("flare-theme")
        .join("tests")
        .join("fixtures")
        .join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {name}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

/// Every property line in theme.slint, e.g. `in property <color> ground: #171717;`.
fn declarations(theme: &str) -> Vec<Decl> {
    theme
        .lines()
        .filter_map(|line| {
            let t = line.trim();
            let (qualifier, rest) = if let Some(r) = t.strip_prefix("in property ") {
                ("in", r)
            } else if let Some(r) = t.strip_prefix("out property ") {
                ("out", r)
            } else {
                ("in-out", t.strip_prefix("in-out property ")?)
            };
            let rest = rest.strip_prefix('<')?;
            let (ty, rest) = rest.split_once('>')?;
            let (name, value) = rest.split_once(':')?;
            let value = value.split(';').next()?.trim();
            Some(Decl {
                qualifier: qualifier.to_string(),
                ty: ty.trim().to_string(),
                name: name.trim().to_string(),
                value: value.to_string(),
            })
        })
        .collect()
}

fn decl<'a>(decls: &'a [Decl], name: &str) -> Option<&'a Decl> {
    decls.iter().find(|d| d.name == name)
}

/// The Slint property for a Prism Terminal chrome token: strip `--p-`, except `--p-bg` (`ground`)
/// and `--p-bg-solid` (`ground-solid`).
fn slint_name(token: &str) -> String {
    match token {
        "--p-bg" => "ground".to_string(),
        "--p-bg-solid" => "ground-solid".to_string(),
        other => other.trim_start_matches("--p-").to_string(),
    }
}

/// The 31 chrome token names, in Prism Terminal's order.
fn chrome_tokens() -> Vec<String> {
    fixture("chrome_token_names.json")
        .as_array()
        .expect("chrome_token_names.json is an array")
        .iter()
        .map(|v| v.as_str().expect("token name is a string").to_string())
        .collect()
}

/// Flare's own inks in theme.slint as (token, property): `in property <color> warn: #f0a934; // --f-warn (...)`.
fn flare_inks(theme: &str) -> Vec<(String, String)> {
    theme
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("in property <color> ")?;
            let (name, _) = rest.split_once(':')?;
            let (_, comment) = rest.split_once("// ")?;
            let token = comment.split_whitespace().next()?;
            token
                .starts_with("--f-")
                .then(|| (token.to_string(), name.to_string()))
        })
        .collect()
}

#[test]
fn every_chrome_token_is_an_in_property_with_its_pt_default() {
    let decls = declarations(&theme_text());
    let tokens = chrome_tokens();
    assert_eq!(tokens.len(), 31, "PT has 31 chrome colour tokens");
    let pt = fixture("chrome_presets.json");
    let defaults = &pt["pt-default"]["theme"];
    for token in &tokens {
        let name = slint_name(token);
        let d = decl(&decls, &name)
            .unwrap_or_else(|| panic!("theme.slint lacks `property <color> {name}`"));
        assert_eq!(d.qualifier, "in", "Theme.{name} must be settable (in)");
        assert_eq!(d.ty, "color", "Theme.{name} is a color");
        let want = defaults[token]
            .as_str()
            .unwrap_or_else(|| panic!("pt-default has no {token}"));
        assert_eq!(
            d.value.to_ascii_lowercase(),
            want.to_ascii_lowercase(),
            "Theme.{name} must hold PT's pt-default {token}"
        );
    }
}

#[test]
fn the_token_names_are_the_chrome_tokens_minus_the_prefix() {
    let decls = declarations(&theme_text());
    let mapped: BTreeSet<String> = chrome_tokens().iter().map(|t| slint_name(t)).collect();
    assert_eq!(mapped.len(), 31, "the 31 Slint names are distinct");
    let in_colours: BTreeSet<String> = decls
        .iter()
        .filter(|d| d.qualifier == "in" && d.ty == "color")
        .map(|d| d.name.clone())
        .collect();
    let mut expected = mapped;
    // Task 25: the window edge, drawn by Slint because the DWM border does not show (docs/material.md E4).
    expected.insert("edge".to_string());
    // Rule 1807: the terminal's ground (the grid palette's background), worn by the page behind the grid.
    expected.insert("term-ground".to_string());
    // Flare's own inks beside PT's 31: each names its token in its comment, and the tokens are
    // FLARE_EXTRA_TOKENS, so a new ink needs no second list here.
    let inks = flare_inks(&theme_text());
    let tokens: BTreeSet<&str> = inks.iter().map(|(token, _)| token.as_str()).collect();
    assert_eq!(
        tokens,
        FLARE_EXTRA_TOKENS.into_iter().collect(),
        "theme.slint holds every token of FLARE_EXTRA_TOKENS and no other `--f-` one"
    );
    assert_eq!(inks.len(), tokens.len(), "one property for each token");
    expected.extend(inks.into_iter().map(|(_, name)| name));
    assert_eq!(
        in_colours, expected,
        "the settable colours are the 31 chrome tokens plus the edge and Flare's own inks"
    );
}

#[test]
fn light_exists_and_no_window_transparency_property_is_left() {
    let decls = declarations(&theme_text());
    // The see-through window was removed on 2026-11-28: the window's clear colour is the solid ground.
    for gone in ["window-clear", "glyph-stroke-floor"] {
        assert!(decl(&decls, gone).is_none(), "{gone} is gone");
    }
    let light = decl(&decls, "light").expect("in property <bool> light");
    assert_eq!(light.qualifier, "in");
    assert_eq!(light.ty, "bool");
    assert_eq!(light.value, "false");
}

#[test]
fn lengths_and_fixed_colours_stay_out() {
    let decls = declarations(&theme_text());
    for name in [
        "bar-height",
        "radius-button",
        "term-padding",
        "close-hover",
        "danger-fill",
        "scrim",
        "font-ui",
    ] {
        let d = decl(&decls, name).unwrap_or_else(|| panic!("Theme.{name} is declared"));
        assert_eq!(d.qualifier, "out", "Theme.{name} stays out");
    }
}

#[test]
fn there_is_no_segment_property() {
    let decls = declarations(&theme_text());
    let seg: Vec<&str> = decls
        .iter()
        .map(|d| d.name.as_str())
        .filter(|n| n.starts_with("seg"))
        .collect();
    assert!(seg.is_empty(), "no segment property: {seg:?}");
}

/// Rule 1591: the tooltip's one fill holds its words well, and is told from the window and the sidebar of the default
/// theme and of every light preset. The dark presets with a ground close to the fill are the ones the rule names.
#[test]
fn the_tooltip_reads_and_stands_off_the_default_theme_and_every_light_one() {
    let theme = theme_text();
    let at = theme.find("export global TipInk").expect("TipInk");
    let decls = declarations(&theme[at..]);
    let value = |name: &str| decl(&decls, name).expect("a TipInk colour").value.clone();
    let (fill, words) = (value("fill"), value("text"));
    let held = contrast_ratio(&words, &fill);
    assert!(held >= 7.0, "{words} on {fill} is {held:.2}");
    let mut faint = Vec::new();
    for p in presets() {
        let c = tokens_of(
            &resolve_preset(p),
            p.accent,
            DEFAULT_WINDOW_EDGES,
            None,
            None,
        );
        let floor = match c.mode {
            Mode::Light => 3.0,
            Mode::Dark if p.id == HOST_DEFAULT_THEME => 1.25,
            Mode::Dark => 1.0,
        };
        for token in ["--p-bg-solid", "--p-secondary"] {
            let step = contrast_ratio(&fill, &c.vars[token]);
            assert!(step >= floor, "{} {token}: {step:.2}", p.id);
            if step <= 1.15 && faint.last() != Some(&p.id) {
                faint.push(p.id);
            }
        }
    }
    let named = [
        "cinder",
        "umber",
        "marine",
        "retro",
        "ocean",
        "solarized-dark",
        "gruvbox-dark",
        "monokai",
        "cobalt",
        "synthwave",
        "nord",
    ];
    assert_eq!(faint, named, "the faint ones are those rule 1591 names");
}

/// Rule 1705: the chosen tab card is the accent tint, not the Surface, so its icon band stays the text over that tint;
/// only the other cards' bands take the Surface band (sidebar and its Tab layout preview).
#[test]
fn the_chosen_tab_cards_band_keeps_the_text_over_the_accent_tint() {
    let ui = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
    for (file, line) in [
        (
            "sidebar.slint",
            "background: root.tab.active ? Theme.text.with-alpha(0.05) : SurfaceInk.band;",
        ),
        (
            "tabmark.slint",
            "background: i == 0 ? Theme.text.with-alpha(0.05) : SurfaceInk.band;",
        ),
    ] {
        let text = fs::read_to_string(ui.join(file)).expect("read the .slint");
        assert!(text.contains(line), "{file}: {line}");
        assert!(
            !text.contains("background: SurfaceInk.band;"),
            "{file}: no band paints the Surface on the chosen card"
        );
    }
}
