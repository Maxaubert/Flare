//! Rule 1490: a colour a program asks for is drawn as that colour, whatever the accent. Every green form
//! (SGR 32/92, bold, dim, 42/102, 38;5;n, 48;5;n, 38;2, 48;2) goes through the real emulator, the look's
//! grid palette and the scene the painters draw, under several accents. Nothing in the cell path may
//! follow the accent: a slot is the theme's own colour, a cube index is xterm's, a truecolour is itself.
//! Link cells take the link ink (from the ground and text, never the accent).
//! (2026-12-06: green "drawn yellow like my accent" matched the Volt preset, whose own green `c6f41f` and
//! bright green `e2ff5c` sat about two degrees of hue from its accent `d8ff26`; no path read the accent.
//! Max then asked that each of the sixteen read as its name on every theme: Volt's greens are now
//! `94fe63` and `abff87`, `flare_theme::named` holds every preset, and
//! `a_preset_green_reads_apart_from_its_accent` holds the accent class with no exceptions.)

use crate::chrome_apply::{apply_to_host, grid_palette};
use crate::host::{GridHost, GridPainter, GridSource};
use flare_render::color::{Palette, Rgba, indexed};
use flare_render::decor::{Decor, RowSpan, build_scene_decor};
use flare_render::grid::Grid;
use flare_render::metrics::{CellMetrics, FontUnits, cell_metrics, cell_origin};
use flare_render::scene::{Scene, build_scene};
use flare_term::emulator::Emulator;
use flare_theme::ansi::idx;
use flare_theme::edges::DEFAULT_WINDOW_EDGES;
use flare_theme::look::{AppliedLook, LookInput, apply_look};
use flare_theme::named::{accent_counts, green_apart_from_accent, reads_as_named};
use flare_theme::preset::presets;
use flare_theme::resolve::{CustomPalette, on_ground, resolve_saved_theme};

/// What the program asked for, as the expected colour.
#[derive(Clone, Copy)]
enum Want {
    /// One of the theme's sixteen.
    Slot(usize),
    /// An xterm 256-colour index past the sixteen (fixed by xterm, not by the theme).
    Cube(u8),
    Rgb(u8, u8, u8),
    /// Derived from the slot by the painter (dim): held only to not move with the accent.
    Free,
}

/// Each form: its label, the SGR that sets it, whether it is a background, and what must be drawn.
const FORMS: &[(&str, &str, bool, Want)] = &[
    ("fg 32", "32", false, Want::Slot(idx::GREEN)),
    ("fg 92", "92", false, Want::Slot(idx::BRIGHT_GREEN)),
    // Bold brightens the low eight (xterm drawBoldTextInBrightColors), so bold green is bright green.
    ("fg 1;32", "1;32", false, Want::Slot(idx::BRIGHT_GREEN)),
    ("fg 1;92", "1;92", false, Want::Slot(idx::BRIGHT_GREEN)),
    ("fg 2;32", "2;32", false, Want::Free),
    // Inverse: the green becomes the cell's fill.
    ("inv 7;32", "7;32", true, Want::Slot(idx::GREEN)),
    ("fg 38;5;2", "38;5;2", false, Want::Slot(idx::GREEN)),
    (
        "fg 38;5;10",
        "38;5;10",
        false,
        Want::Slot(idx::BRIGHT_GREEN),
    ),
    ("fg 38;5;22", "38;5;22", false, Want::Cube(22)),
    ("fg 38;5;28", "38;5;28", false, Want::Cube(28)),
    ("fg 38;5;34", "38;5;34", false, Want::Cube(34)),
    ("fg 38;5;40", "38;5;40", false, Want::Cube(40)),
    ("fg 38;5;46", "38;5;46", false, Want::Cube(46)),
    ("fg 38;5;82", "38;5;82", false, Want::Cube(82)),
    (
        "fg 38;2;0;200;0",
        "38;2;0;200;0",
        false,
        Want::Rgb(0, 200, 0),
    ),
    (
        "fg 38;2;80;250;123",
        "38;2;80;250;123",
        false,
        Want::Rgb(80, 250, 123),
    ),
    ("bg 42", "42", true, Want::Slot(idx::GREEN)),
    ("bg 102", "102", true, Want::Slot(idx::BRIGHT_GREEN)),
    ("bg 48;5;2", "48;5;2", true, Want::Slot(idx::GREEN)),
    ("bg 48;5;10", "48;5;10", true, Want::Slot(idx::BRIGHT_GREEN)),
    ("bg 48;5;28", "48;5;28", true, Want::Cube(28)),
    ("bg 48;5;46", "48;5;46", true, Want::Cube(46)),
    (
        "bg 48;2;0;128;0",
        "48;2;0;128;0",
        true,
        Want::Rgb(0, 128, 0),
    ),
];

/// The accents the look is tried under: the theme's own (None), yellows (Volt's lime among them), orange,
/// green, blue, magenta. Colours here are written without their `#` (the colour literal scan reads this
/// file); `hash` adds it.
const ACCENTS: &[Option<&str>] = &[
    None,
    Some("facc15"),
    Some("f5c518"),
    Some("d8ff26"),
    Some("fe8f34"),
    Some("22c55e"),
    Some("3b82f6"),
    Some("d946ef"),
];

/// The grounds the look is tried on: the theme's own, and a picked dark one.
const GROUNDS: [Option<&str>; 2] = [None, Some("171717")];

/// A saved Custom palette as an import brings it: its own sixteen on `121212`, its own orange accent.
fn custom_palette() -> CustomPalette {
    let ansi = [
        "646464", "ff615a", "b1e969", "ebd99c", "5da9f6", "e86aff", "82fff7", "dedacf", "6b6b6b",
        "f58c80", "ddf88f", "eee5b2", "a5c7ff", "ddaaff", "b7fff9", "ffffff",
    ];
    CustomPalette {
        bg: hash("121212"),
        fg: hash("dedacf"),
        cursor: hash("bbbbbb"),
        selection: None,
        ansi: ansi.map(|c| Some(hash(c))),
        accent: Some(hash("fe8f34")),
    }
}

fn hash(hex: &str) -> String {
    format!("#{hex}")
}

fn rgb(hex: &str) -> Rgba {
    Rgba::from_hex(&hash(hex)).expect("a bare hex")
}

/// The look; `background` and `accent` are bare hex.
fn look(
    theme_id: &str,
    custom: Option<&CustomPalette>,
    background: Option<&str>,
    accent: Option<&str>,
) -> AppliedLook {
    let background = background.map(hash);
    let accent = accent.map(hash);
    apply_look(&LookInput {
        theme_id,
        custom,
        draft: None,
        background: background.as_deref(),
        accent: accent.as_deref(),
        secondary: None,
        surface: None,
        edges: DEFAULT_WINDOW_EDGES,
    })
}

/// The theme's own sixteen on a ground, read from the theme layer (not from the grid palette the scene
/// draws with): the colour a slot form must be drawn as.
fn theme_slots(theme_id: &str, custom: Option<&CustomPalette>, ground: Option<&str>) -> [Rgba; 16] {
    theme_hex(theme_id, custom, ground).map(|c| Rgba::from_hex(&c).expect("a slot colour"))
}

/// The same sixteen as the theme layer writes them (hex).
fn theme_hex(theme_id: &str, custom: Option<&CustomPalette>, ground: Option<&str>) -> [String; 16] {
    let ground = ground.map(hash);
    let t = on_ground(
        &resolve_saved_theme(theme_id, custom, ground.as_deref()),
        ground.as_deref(),
    );
    std::array::from_fn(|i| {
        t.ansi_at(i)
            .unwrap_or_else(|| panic!("{theme_id}: slot {i} missing"))
            .to_string()
    })
}

/// The bytes a script prints: one tagged line per form, the caret hidden, then `extra` lines.
fn script(extra: &[(&str, &str)]) -> Vec<u8> {
    let mut s = String::from("\x1b[?25l");
    let rows = FORMS
        .iter()
        .map(|(l, sgr, _, _)| (*l, *sgr))
        .chain(extra.iter().copied());
    for (label, sgr) in rows {
        s.push_str(&format!("\x1b[{sgr}m {label:<20}\x1b[0m\r\n"));
    }
    s.into_bytes()
}

fn grid_of(cols: usize, rows: usize, extra: &[(&str, &str)]) -> Grid {
    let mut e = Emulator::new(cols, rows);
    e.feed(&script(extra));
    e.snapshot()
}

fn want_on(slots: &[Rgba; 16], p: &Palette, w: Want) -> Rgba {
    match w {
        Want::Slot(i) => slots[i],
        Want::Cube(i) => indexed(p, i),
        Want::Rgb(r, g, b) => Rgba::rgb(r, g, b),
        Want::Free => unreachable!("a free form has no fixed colour"),
    }
}

fn metrics() -> CellMetrics {
    let units = FontUnits {
        units_per_em: 2048.0,
        ascent: 1900.0,
        descent: -480.0,
        leading: 0.0,
        advance: 1200.0,
    };
    cell_metrics(&units, 1.0)
}

fn size_of(grid: &Grid, m: &CellMetrics) -> (u32, u32) {
    (
        2 * m.padding + grid.cols() as u32 * m.cell_w,
        2 * m.padding + grid.rows() as u32 * m.cell_h,
    )
}

/// What a scene draws for each form: the glyph colour of a foreground form (its second cell holds the
/// label's first letter), the cell fill of a background form.
fn read_forms(scene: &Scene, m: &CellMetrics) -> Vec<Rgba> {
    FORMS
        .iter()
        .enumerate()
        .map(|(row, (label, _, bg, _))| {
            let (x, y) = cell_origin(1, row, m);
            if *bg {
                scene
                    .rects
                    .iter()
                    .find(|r| r.x == x && r.y == y)
                    .unwrap_or_else(|| panic!("{label}: no fill"))
                    .color
            } else {
                scene
                    .glyphs
                    .iter()
                    .find(|g| g.pen_x == x && g.baseline_y == y + m.baseline as i32)
                    .unwrap_or_else(|| panic!("{label}: no glyph"))
                    .color
            }
        })
        .collect()
}

fn drawn(grid: &Grid, p: &Palette) -> Vec<Rgba> {
    let m = metrics();
    let (w, h) = size_of(grid, &m);
    read_forms(&build_scene(grid, p, &m, w, h), &m)
}

fn assert_true_and_accent_free(name: &str, theme_id: &str, custom: Option<&CustomPalette>) {
    let grid = grid_of(30, FORMS.len() + 1, &[]);
    for background in GROUNDS {
        let slots = theme_slots(theme_id, custom, background);
        // One baseline per ground: nothing the program drew moves with the accent.
        let mut first: Option<Vec<Rgba>> = None;
        for accent in ACCENTS {
            let l = look(theme_id, custom, background, *accent);
            let p = grid_palette(&l);
            let got = drawn(&grid, &p);
            for ((label, _, _, want), c) in FORMS.iter().zip(&got) {
                if matches!(want, Want::Free) {
                    continue;
                }
                assert_eq!(
                    *c,
                    want_on(&slots, &p, *want),
                    "{name} {label} under accent {accent:?} on {background:?}"
                );
            }
            match &first {
                None => first = Some(got),
                Some(f) => assert_eq!(
                    f, &got,
                    "{name}: accent {accent:?} moved a green on {background:?}"
                ),
            }
        }
    }
}

#[test]
fn every_green_form_is_drawn_as_asked_under_every_accent_on_a_custom_palette() {
    let custom = custom_palette();
    assert_true_and_accent_free("custom", "custom", Some(&custom));
    // The palette's own greens are drawn exactly on a dark picked ground, whatever the accent.
    let grid = grid_of(30, FORMS.len() + 1, &[]);
    for accent in ACCENTS {
        let p = grid_palette(&look("custom", Some(&custom), Some("171717"), *accent));
        let got = drawn(&grid, &p);
        for ((label, _, _, want), c) in FORMS.iter().zip(&got) {
            match want {
                Want::Slot(idx::GREEN) => assert_eq!(*c, rgb("b1e969"), "{label} under {accent:?}"),
                Want::Slot(idx::BRIGHT_GREEN) => {
                    assert_eq!(*c, rgb("ddf88f"), "{label} under {accent:?}")
                }
                _ => {}
            }
        }
    }
}

#[test]
fn every_green_form_is_drawn_as_asked_under_every_accent_on_every_preset() {
    for p in presets() {
        assert_true_and_accent_free(p.id, p.id, None);
    }
}

/// The case behind rule 1490: Volt on the dark picked ground with its own lime accent. Its greens are now
/// green (Max, 2026-12-06), drawn as the preset's values on every green form, and they read apart from the
/// accent and from Volt's yellow.
#[test]
fn volt_draws_green_apart_from_its_lime_accent() {
    let grid = grid_of(30, FORMS.len() + 1, &[]);
    let l = look("volt", None, Some("171717"), None);
    let got = drawn(&grid, &grid_palette(&l));
    for ((label, _, _, want), c) in FORMS.iter().zip(&got) {
        match want {
            Want::Slot(idx::GREEN) => assert_eq!(*c, rgb("94fe63"), "{label}"),
            Want::Slot(idx::BRIGHT_GREEN) => assert_eq!(*c, rgb("abff87"), "{label}"),
            _ => {}
        }
    }
    let volt = presets().iter().find(|p| p.id == "volt").expect("volt");
    let accent = hash("d8ff26");
    assert_eq!(volt.accent, Some(accent.as_str()));
    let slots = theme_hex("volt", None, Some("171717"));
    for i in [idx::GREEN, idx::BRIGHT_GREEN] {
        let (green, yellow) = (&slots[i], &slots[i + 1]);
        assert!(green_apart_from_accent(green, &accent), "slot {i} {green}");
        assert!(reads_as_named(i, green), "slot {i} {green}");
        assert!(
            green_apart_from_accent(green, yellow),
            "{green} vs {yellow}"
        );
    }
}

/// A preset's greens must not read as its own accent, or a green a program prints looks like the accent
/// (rule 1490). Held for every preset whose accent is a colour and not itself a green (`named.rs`), on its
/// own ground and on the dark picked ground. No exceptions.
#[test]
fn a_preset_green_reads_apart_from_its_accent() {
    let mut close = Vec::new();
    for p in presets() {
        let Some(accent) = p.accent.filter(|a| accent_counts(a)) else {
            continue;
        };
        for ground in GROUNDS {
            let slots = theme_hex(p.id, None, ground);
            for i in [idx::GREEN, idx::BRIGHT_GREEN] {
                let green = &slots[i];
                if !green_apart_from_accent(green, accent) {
                    close.push(format!(
                        "{} slot {i} {green} vs {accent} on {ground:?}",
                        p.id
                    ));
                }
            }
        }
    }
    assert!(close.is_empty(), "{close:#?}");
}
/// A link span over a green cell: the decoration draws the link ink there (from the ground and the text,
/// never the accent), and every other green stays as the program asked.
#[test]
fn a_green_link_takes_the_link_ink_and_other_greens_stay_green_under_every_accent() {
    let base = grid_of(30, FORMS.len() + 1, &[]);
    let m = metrics();
    let (w, h) = size_of(&base, &m);
    let link_row = 1; // "fg 92"
    for background in GROUNDS {
        let slots = theme_slots("volt", None, background);
        let mut links: Option<Rgba> = None;
        for accent in ACCENTS {
            let l = look("volt", None, background, *accent);
            let p = grid_palette(&l);
            crate::term_ui::set_worn_link(&l.link_colour);
            crate::term_ui::set_worn_find(&l.find);
            let ink = crate::term_ui::effective_ink(None).expect("a worn ink");
            let decor = Decor {
                links: vec![RowSpan {
                    row: link_row,
                    col: 1,
                    width: 6,
                }],
                ink: Some(ink),
                ..Decor::default()
            };
            let mut grid = base.clone();
            let got = read_forms(&build_scene_decor(&mut grid, &p, &m, w, h, &decor, 1), &m);
            for (row, ((label, _, _, want), c)) in FORMS.iter().zip(&got).enumerate() {
                if row == link_row {
                    assert_eq!(*c, Rgba::rgb(ink.link.r, ink.link.g, ink.link.b), "{label}");
                } else if !matches!(want, Want::Free) {
                    assert_eq!(*c, want_on(&slots, &p, *want), "{label} under {accent:?}");
                }
            }
            match links {
                None => links = Some(ink.link),
                Some(first) => {
                    assert_eq!(first, ink.link, "the accent {accent:?} moved the link ink")
                }
            }
        }
    }
}

/// An OSC 4 palette change from a program is not applied: green is still drawn as the theme's slot.
#[test]
fn an_osc_4_green_change_is_not_drawn() {
    let mut e = Emulator::new(10, 2);
    e.feed(
        b"\x1b]4;2;rgb:ff/00/00\x07\x1b]4;10;rgb:ff/00/00\x1b\\\x1b[?25l\x1b[32mG\x1b[92mB\x1b[0m",
    );
    let grid = e.snapshot();
    let l = look("volt", None, Some("171717"), None);
    let p = grid_palette(&l);
    let m = metrics();
    let (w, h) = size_of(&grid, &m);
    let scene = build_scene(&grid, &p, &m, w, h);
    let slots = theme_slots("volt", None, Some("171717"));
    for (col, slot) in [(0, idx::GREEN), (1, idx::BRIGHT_GREEN)] {
        let (x, y) = cell_origin(col, 0, &m);
        let g = scene
            .glyphs
            .iter()
            .find(|g| g.pen_x == x && g.baseline_y == y + m.baseline as i32)
            .expect("a glyph");
        assert_eq!(g.color, slots[slot], "column {col}");
    }
}

/// The styled remote snapshot (rule 1213) re-encodes green as asked: 32 stays 32, 92 stays 92, and the
/// indexed 38;5;2 and 38;5;10 become the same colours as 32 and 92.
#[test]
fn the_styled_snapshot_keeps_each_green() {
    let mut e = Emulator::new(20, 2);
    e.feed(b"\x1b[32mA\x1b[92mB\x1b[38;5;2mC\x1b[38;5;10mD\x1b[1;32mE\x1b[0m");
    assert_eq!(
        e.row_styled(0),
        "\x1b[0;32mA\x1b[0;92mB\x1b[0;32mC\x1b[0;92mD\x1b[0;1;32mE\x1b[0m"
    );
}

/// A live source: the emulator's grid after the script.
struct Fed(Grid);

impl GridSource for Fed {
    fn resize(&mut self, _: usize, _: usize) {}
    fn grid(&mut self) -> Grid {
        self.0.clone()
    }
}

/// Draws `bytes` with the real painter and the real font in `l`, `width` by `height`, to `path`.
fn shoot(l: &AppliedLook, width: u32, height: u32, bytes: &[u8], path: &std::path::Path) {
    let mut host = GridHost::new(
        Box::new(flare_render::raster::Rasterizer::new(
            flare_render::raster::DEFAULT_FAMILIES,
            1.5,
        )),
        GridPainter::Cpu,
    );
    apply_to_host(&mut host, l);
    host.resize(width, height, 1.5);
    let m = host.metrics();
    let (cols, rows) = flare_render::metrics::grid_dims(width, height, &m);
    let mut e = Emulator::new(cols, rows);
    e.feed(bytes);
    host.set_source(Box::new(Fed(e.snapshot())));
    let img = host.render_rgba().expect("a frame");
    let file = std::fs::File::create(path).expect("the shot file");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .expect("png header")
        .write_image_data(&img.data)
        .expect("png data");
    println!("shot: {}", path.display());
}

/// `FLARE_GREEN_SHOT=<dir>`: the real painter, the real font, Volt on the dark picked ground under its own
/// lime accent and under a yellow one, drawn to `<dir>/term-green-<accent>.png`. Off by default (CI has no
/// shot folder).
#[test]
fn shot_of_every_green_form_on_volt() {
    let Ok(dir) = std::env::var("FLARE_GREEN_SHOT") else {
        return;
    };
    for (name, accent) in [("own", None), ("yellow", Some("facc15"))] {
        let l = look("volt", None, Some("171717"), accent);
        // Beside the greens, for comparison: the theme's yellows and the accents as truecolour.
        let extra = [
            ("ref yellow 33", "33"),
            ("ref yellow 93", "93"),
            ("ref accent d8ff26", "38;2;216;255;38"),
            ("ref accent facc15", "38;2;250;204;21"),
        ];
        let height = 40 + 30 * (FORMS.len() + extra.len()) as u32;
        let path = std::path::Path::new(&dir).join(format!("term-green-{name}.png"));
        shoot(&l, 520, height, &script(&extra), &path);
    }
}

/// `FLARE_GREEN_SHOT=<dir>`: every one of the sixteen as text (SGR 30-37, 90-97) and as fill (40-47,
/// 100-107), on Volt (the ground Max wears and its own) and on two other fixed presets, drawn to
/// `<dir>/term-slots-<preset>.png`.
#[test]
fn shot_of_every_slot_on_three_presets() {
    let Ok(dir) = std::env::var("FLARE_GREEN_SHOT") else {
        return;
    };
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let mut s = String::from("\x1b[?25l");
    for (bright, base) in [("", 30), ("bright ", 90)] {
        for (n, name) in NAMES.iter().enumerate() {
            let (fg, bg) = (base + n, base + 10 + n);
            let label = format!("{bright}{name}");
            s.push_str(&format!(
                " \x1b[{fg}m{fg:>3} {label:<15}\x1b[0m \x1b[{bg}m {bg:>3} {label:<15}\x1b[0m\r\n"
            ));
        }
    }
    for (id, ground) in [
        ("volt", Some("171717")),
        ("volt", None),
        ("gruvbox-dark", None),
        ("dracula", None),
    ] {
        let l = look(id, None, ground, None);
        let name = format!(
            "{id}{}",
            ground.map(|g| format!("-on-{g}")).unwrap_or_default()
        );
        let path = std::path::Path::new(&dir).join(format!("term-slots-{name}.png"));
        shoot(&l, 560, 40 + 30 * 17, s.as_bytes(), &path);
    }
}
