//! Perf 2026-12-23: scene build and software paint of a full, dense screen, printed and not gated.
//!
//! `cargo test --release -p flare-render --test perf_numbers -- --ignored --nocapture`

use std::time::Instant;

use flare_render::color::{Color, Palette};
use flare_render::cpu::{RgbaImage, paint_scene};
use flare_render::glyph::GlyphSource;
use flare_render::grid::{CellFlags, Grid};
use flare_render::metrics::{cell_metrics, grid_dims};
use flare_render::raster::{DEFAULT_FAMILIES, Rasterizer};
use flare_render::scene::build_scene;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn dense(cols: usize, rows: usize) -> Grid {
    let mut g = Grid::new(cols, rows);
    let line = "fn main() { let x = vec![1, 2, 3]; println!(\"{x:?}\"); } // the quick brown fox jumps over the lazy dog 0123456789 ";
    for r in 0..g.rows() {
        let text: String = line.chars().cycle().skip(r * 7).take(g.cols()).collect();
        let fg = Color::Indexed((r % 8) as u8 + 1);
        g.put_str(0, r, &text, fg, Color::DefaultBg, CellFlags::empty());
    }
    g
}

#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_scene_and_cpu_paint() {
    let scale = 2.0f32;
    let mut glyphs = Rasterizer::new(DEFAULT_FAMILIES, 1.0);
    glyphs.set_scale(scale);
    let m = cell_metrics(&glyphs.font_units(), scale);
    let (w, h) = (2400u32, 1500u32);
    let (cols, rows) = grid_dims(w, h, &m);
    let grid = dense(cols, rows);
    let palette = Palette::pt_default();
    let scene = build_scene(&grid, &palette, &m, w, h);
    let mut img = RgbaImage::new(w, h);
    paint_scene(&scene, &mut glyphs, &mut img);
    let hash = img.data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    });

    let runs = std::env::var("PERF_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    let build = median(
        (0..runs)
            .map(|_| {
                let t = Instant::now();
                for _ in 0..50 {
                    std::hint::black_box(build_scene(&grid, &palette, &m, w, h));
                }
                t.elapsed().as_secs_f64() * 1000.0 / 50.0
            })
            .collect(),
    );
    let paint = median(
        (0..runs)
            .map(|_| {
                let t = Instant::now();
                for _ in 0..10 {
                    paint_scene(&scene, &mut glyphs, &mut img);
                }
                t.elapsed().as_secs_f64() * 1000.0 / 10.0
            })
            .collect(),
    );
    println!(
        "perf render {cols}x{rows} at {w}x{h} scale {scale}: {} glyphs, build_scene {build:.3} ms, \
         paint_scene {paint:.3} ms, image hash {hash:016x}",
        scene.glyphs.len()
    );
}
