//! Rule 1490: a colour a program asks for is drawn as that colour, whatever the accent. Every green form
//! (SGR 32/92, bold, dim, 42/102, 38;5;n, 48;5;n, 38;2, 48;2) goes through the real emulator, the look's
//! grid palette and the scene the painters draw, under several accents. Nothing in the cell path may
//! follow the accent: a slot is the theme's own colour, a cube index is xterm's, a truecolour is itself.
//! (2026-12-06: green "drawn yellow" under a yellow accent was the theme's own bright green,
//! `ddf88f` from Prism Terminal, which SGR 92, bold 32 and 38;5;10 all draw; no path read the accent.)

use crate::chrome_apply::{apply_to_host, grid_palette};
use crate::host::{GridHost, GridPainter, GridSource};
use flare_render::color::{Palette, Rgba, indexed};
use flare_render::grid::Grid;
use flare_render::metrics::{FontUnits, cell_metrics, cell_origin};
use flare_render::scene::build_scene;
use flare_term::emulator::Emulator;
use flare_theme::ansi::idx;
use flare_theme::edges::DEFAULT_WINDOW_EDGES;
use flare_theme::look::{AppliedLook, LookInput, apply_look};
use flare_theme::preset::presets;
use flare_theme::resolve::CustomPalette;

/// What the program asked for, as the expected colour on a palette.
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

/// The accents the look is tried under: the theme's own (None), yellows, orange, green, blue, magenta.
/// Colours here are written without their `#` (the colour literal scan reads this file); `hash` adds it.
const ACCENTS: &[Option<&str>] = &[
    None,
    Some("facc15"),
    Some("f5c518"),
    Some("fe8f34"),
    Some("22c55e"),
    Some("3b82f6"),
    Some("d946ef"),
];

/// Max's saved Custom theme (read 2026-12-06 from his settings): Prism Terminal's sixteen on `121212`,
/// worn on the `171717` window background, its own accent `fe8f34`.
fn max_custom() -> CustomPalette {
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
        edges: DEFAULT_WINDOW_EDGES,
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

fn want_on(p: &Palette, w: Want) -> Rgba {
    match w {
        Want::Slot(i) => p.ansi[i],
        Want::Cube(i) => indexed(p, i),
        Want::Rgb(r, g, b) => Rgba::rgb(r, g, b),
        Want::Free => unreachable!("a free form has no fixed colour"),
    }
}

/// What the scene draws for each form: the glyph colour of a foreground form (its second cell holds the
/// label's first letter), the cell fill of a background form.
fn drawn(grid: &Grid, p: &Palette) -> Vec<Rgba> {
    let units = FontUnits {
        units_per_em: 2048.0,
        ascent: 1900.0,
        descent: -480.0,
        leading: 0.0,
        advance: 1200.0,
    };
    let m = cell_metrics(&units, 1.0);
    let (w, h) = (
        2 * m.padding + grid.cols() as u32 * m.cell_w,
        2 * m.padding + grid.rows() as u32 * m.cell_h,
    );
    let scene = build_scene(grid, p, &m, w, h);
    FORMS
        .iter()
        .enumerate()
        .map(|(row, (label, _, bg, _))| {
            let (x, y) = cell_origin(1, row, &m);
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

fn assert_true_and_accent_free(name: &str, theme_id: &str, custom: Option<&CustomPalette>) {
    let grid = grid_of(30, FORMS.len() + 1, &[]);
    for background in [None, Some("171717")] {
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
                    want_on(&p, *want),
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
fn every_green_form_is_drawn_as_asked_under_every_accent_on_maxs_theme() {
    let custom = max_custom();
    assert_true_and_accent_free("custom", "custom", Some(&custom));
    // His saved greens are drawn exactly, on the ground he wears, whatever the accent.
    let grid = grid_of(30, FORMS.len() + 1, &[]);
    for accent in ACCENTS {
        let p = grid_palette(&look("custom", Some(&custom), Some("171717"), *accent));
        let got = drawn(&grid, &p);
        let green = Rgba::rgb(0xb1, 0xe9, 0x69);
        let bright = Rgba::rgb(0xdd, 0xf8, 0x8f);
        for ((label, _, _, want), c) in FORMS.iter().zip(&got) {
            match want {
                Want::Slot(idx::GREEN) => assert_eq!(*c, green, "{label} under {accent:?}"),
                Want::Slot(idx::BRIGHT_GREEN) => {
                    assert_eq!(*c, bright, "{label} under {accent:?}")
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

/// A live source: the emulator's grid after the script.
struct Fed(Grid);

impl GridSource for Fed {
    fn resize(&mut self, _: usize, _: usize) {}
    fn grid(&mut self) -> Grid {
        self.0.clone()
    }
}

/// `FLARE_GREEN_SHOT=<dir>`: the real painter, the real font, Max's theme under a yellow accent and under
/// his own, drawn to `<dir>/term-green-<accent>.png`. Off by default (CI has no shot folder).
#[test]
fn shot_of_every_green_form_under_a_yellow_accent() {
    let Ok(dir) = std::env::var("FLARE_GREEN_SHOT") else {
        return;
    };
    let custom = max_custom();
    for (name, accent) in [("yellow", Some("facc15")), ("own", None)] {
        let l = look("custom", Some(&custom), Some("171717"), accent);
        let mut host = GridHost::new(
            Box::new(flare_render::raster::Rasterizer::new(
                flare_render::raster::DEFAULT_FAMILIES,
                1.5,
            )),
            GridPainter::Cpu,
        );
        apply_to_host(&mut host, &l);
        // Beside the greens, for comparison: the theme's yellows and the two accents as truecolour.
        let extra = [
            ("ref yellow 33", "33"),
            ("ref yellow 93", "93"),
            ("ref accent facc15", "38;2;250;204;21"),
            ("ref accent fe8f34", "38;2;254;143;52"),
        ];
        let height = 40 + 30 * (FORMS.len() + extra.len()) as u32;
        host.resize(520, height, 1.5);
        let m = host.metrics();
        let (cols, rows) = flare_render::metrics::grid_dims(520, height, &m);
        host.set_source(Box::new(Fed(grid_of(cols, rows, &extra))));
        let img = host.render_rgba().expect("a frame");
        let path = std::path::Path::new(&dir).join(format!("term-green-{name}.png"));
        let file = std::fs::File::create(&path).expect("the shot file");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width, img.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .expect("png header")
            .write_image_data(&img.data)
            .expect("png data");
        println!("shot: {}", path.display());
    }
}
