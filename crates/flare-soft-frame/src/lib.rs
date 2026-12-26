//! Software frames for Flare's headless scenes and its UI test harness.
//!
//! Slint's software renderer is generic over the pixel type, so a call to it is compiled into the crate that makes
//! it. Made from flare, that is a 263k-line crate the dev and test profile builds at opt-level 0, and the render,
//! the unpremultiply after it and the per-pixel queries of the tests took most of each scene test's time. Here they
//! are compiled once, optimised (root Cargo.toml, `[profile.dev.package.flare-soft-frame]`), behind functions that
//! are not generic. The output is byte for byte what the code in flare made (docs/perf/2026-12-23-tests-build.md).

use std::path::Path;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// RGBA8 bytes (`w * h * 4`) as a Slint pixel buffer, for the grid image a scene sets before it draws.
pub fn rgba8_buffer(data: &[u8], w: u32, h: u32) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(data, w, h)
}

/// A cleared premultiplied buffer of `len` pixels.
pub fn blank(len: usize) -> Vec<PremultipliedRgbaColor> {
    vec![PremultipliedRgbaColor::default(); len]
}

/// Draws `win` into `pixels` (rows of `stride` pixels) if it needs a redraw; true when it drew.
pub fn draw(
    win: &MinimalSoftwareWindow,
    pixels: &mut [PremultipliedRgbaColor],
    stride: usize,
) -> bool {
    win.draw_if_needed(|r| {
        r.render(pixels, stride);
    })
}

/// A premultiplied frame as straight RGBA bytes: each colour `c * 255 / a` (clamped to 255), black where `a` is 0.
pub fn unpremultiply(pixels: &[PremultipliedRgbaColor]) -> Vec<u8> {
    let mut out: Vec<u8> = bytemuck::cast_slice(pixels).to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            *c = (u32::from(*c) * 255)
                .checked_div(a)
                .map_or(0, |v| v.min(255) as u8);
        }
    }
    out
}

/// A rendered frame as straight RGBA8.
///
/// The queries take a closure; each is a thin generic shell over a loop here that calls it through `&dyn Fn`, so
/// the loop, the bounds and the pixel reads run optimised whatever crate the test is in.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        let p = &self.rgba[i..i + 4];
        [p[0], p[1], p[2], p[3]]
    }

    /// Counts matching pixels in the half-open box.
    pub fn count_where(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        f: impl Fn([u8; 4]) -> bool,
    ) -> usize {
        self.count_dyn(x0, y0, x1, y1, &f)
    }

    fn count_dyn(&self, x0: u32, y0: u32, x1: u32, y1: u32, f: &dyn Fn([u8; 4]) -> bool) -> usize {
        let mut n = 0;
        for y in y0..y1.min(self.h) {
            for x in x0..x1.min(self.w) {
                if f(self.px(x, y)) {
                    n += 1;
                }
            }
        }
        n
    }

    /// Consecutive matching pixels along row `y` from `x_from`.
    pub fn run_len_h(&self, y: u32, x_from: u32, f: impl Fn([u8; 4]) -> bool) -> u32 {
        self.run_h_dyn(y, x_from, &f)
    }

    fn run_h_dyn(&self, y: u32, x_from: u32, f: &dyn Fn([u8; 4]) -> bool) -> u32 {
        let mut n = 0;
        let mut x = x_from;
        while x < self.w && f(self.px(x, y)) {
            n += 1;
            x += 1;
        }
        n
    }

    /// Consecutive matching pixels along column `x` from `y_from`.
    pub fn run_len_v(&self, x: u32, y_from: u32, f: impl Fn([u8; 4]) -> bool) -> u32 {
        self.run_v_dyn(x, y_from, &f)
    }

    fn run_v_dyn(&self, x: u32, y_from: u32, f: &dyn Fn([u8; 4]) -> bool) -> u32 {
        let mut n = 0;
        let mut y = y_from;
        while y < self.h && f(self.px(x, y)) {
            n += 1;
            y += 1;
        }
        n
    }

    /// Min x, min y, max x, max y of the matching pixels in the half-open box.
    pub fn bbox_where(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        f: impl Fn([u8; 4]) -> bool,
    ) -> Option<(u32, u32, u32, u32)> {
        self.bbox_dyn(x0, y0, x1, y1, &f)
    }

    fn bbox_dyn(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        f: &dyn Fn([u8; 4]) -> bool,
    ) -> Option<(u32, u32, u32, u32)> {
        let mut out: Option<(u32, u32, u32, u32)> = None;
        for y in y0..y1.min(self.h) {
            for x in x0..x1.min(self.w) {
                if f(self.px(x, y)) {
                    out = Some(match out {
                        None => (x, y, x, y),
                        Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
                    });
                }
            }
        }
        out
    }

    /// Every channel within `tol`.
    pub fn near(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
        a.iter().zip(b.iter()).all(|(p, q)| p.abs_diff(*q) <= tol)
    }

    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        let file = std::fs::File::create(path) // sync-ok: test and screenshot tooling
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), self.w, self.h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&self.rgba)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn premul(r: u8, g: u8, b: u8, a: u8) -> PremultipliedRgbaColor {
        PremultipliedRgbaColor {
            red: r,
            green: g,
            blue: b,
            alpha: a,
        }
    }

    #[test]
    fn unpremultiply_matches_the_per_pixel_formula() {
        let mut pixels = Vec::new();
        for a in 0..=255u8 {
            for c in [0u8, 1, 37, 128, 200, 255] {
                pixels.push(premul(c.min(a), c, (c / 2).min(a), a));
            }
        }
        let want: Vec<u8> = pixels
            .iter()
            .flat_map(|p| {
                let un = |c: u8| {
                    if p.alpha == 0 {
                        0
                    } else {
                        (u32::from(c) * 255 / u32::from(p.alpha)).min(255) as u8
                    }
                };
                [un(p.red), un(p.green), un(p.blue), p.alpha]
            })
            .collect();
        assert_eq!(unpremultiply(&pixels), want);
        assert!(unpremultiply(&[]).is_empty());
    }

    #[test]
    fn a_blank_buffer_is_clear() {
        let b = blank(7);
        assert_eq!(b.len(), 7);
        assert!(
            b.iter()
                .all(|p| p.red == 0 && p.green == 0 && p.blue == 0 && p.alpha == 0)
        );
    }

    #[test]
    fn frame_helpers_measure_runs_and_boxes() {
        let (w, h) = (30u32, 20u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 4..9 {
            for x in 10..13 {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[9, 9, 9, 255]);
            }
        }
        let f = Frame { w, h, rgba };
        let is = |p: [u8; 4]| p[3] == 255;
        assert_eq!(f.px(11, 5), [9, 9, 9, 255]);
        assert_eq!(f.run_len_h(5, 10, is), 3);
        assert_eq!(f.run_len_v(11, 4, is), 5);
        assert_eq!(f.bbox_where(0, 0, w, h, is), Some((10, 4, 12, 8)));
        assert_eq!(f.count_where(0, 0, w, h, is), 15);
        assert_eq!(f.bbox_where(0, 10, w, h, is), None);
        assert!(Frame::near([10, 20, 30, 255], [12, 18, 30, 254], 2));
        assert!(!Frame::near([10, 20, 30, 255], [13, 20, 30, 255], 2));
    }
}
