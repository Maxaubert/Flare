//! The software painter: paints a [`Scene`] into an RGBA byte buffer on the CPU.

use crate::blend::{blend_mask, blend_premul};
use crate::color::Rgba;
use crate::glyph::{GlyphKind, GlyphSource};
use crate::scene::{RectFill, Scene};

/// A row-major RGBA image with no row padding.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, RGBA per pixel.
    pub data: Vec<u8>,
}

impl RgbaImage {
    /// A transparent black image of `width` x `height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; width as usize * height as usize * 4],
        }
    }

    /// The pixel at (`x`, `y`) as RGBA bytes. Panics when outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
}

/// Paints `scene` into `out` (resized to scene.width x scene.height if different). Clips to the image.
pub fn paint_scene(scene: &Scene, glyphs: &mut dyn GlyphSource, out: &mut RgbaImage) {
    if out.width != scene.width || out.height != scene.height {
        *out = RgbaImage::new(scene.width, scene.height);
    }
    fill_all(out, scene.clear);
    for rect in &scene.rects {
        fill_rect(out, rect);
    }
    for draw in &scene.glyphs {
        let Some(bitmap) = glyphs.glyph(&draw.key) else {
            continue;
        };
        blit(out, bitmap, draw.pen_x, draw.baseline_y, draw.color);
    }
    for overlay in &scene.overlays {
        fill_rect(out, overlay);
    }
}

/// Draws one glyph bitmap with its pen at (`pen_x`, `baseline_y`), clipped to the image once and
/// walked by row slices (perf 2026-12-23). A mask pixel of coverage 0 leaves the image as it is and
/// one of 255 is the colour itself, exactly what `blend_mask` gives for them, so those skip the blend.
fn blit(
    out: &mut RgbaImage,
    bitmap: &crate::glyph::GlyphBitmap,
    pen_x: i32,
    baseline_y: i32,
    color: Rgba,
) {
    let w = bitmap.width as usize;
    let h = bitmap.height as usize;
    let origin_x = i64::from(pen_x) + i64::from(bitmap.left);
    let origin_y = i64::from(baseline_y) - i64::from(bitmap.top);
    let (ow, oh) = (i64::from(out.width), i64::from(out.height));
    // The bitmap's columns and rows that land inside the image.
    let i0 = (-origin_x).clamp(0, w as i64) as usize;
    let i1 = (ow - origin_x).clamp(0, w as i64) as usize;
    let j0 = (-origin_y).clamp(0, h as i64) as usize;
    let j1 = (oh - origin_y).clamp(0, h as i64) as usize;
    if i0 >= i1 || j0 >= j1 {
        return;
    }
    let stride = out.width as usize * 4;
    let solid = [color.r, color.g, color.b, 255];
    for j in j0..j1 {
        let y = (origin_y + j as i64) as usize;
        let x = (origin_x + i0 as i64) as usize;
        let row = &mut out.data[y * stride + x * 4..y * stride + (x + i1 - i0) * 4];
        let dst = row.as_chunks_mut::<4>().0;
        match bitmap.kind {
            GlyphKind::Mask => {
                let src = &bitmap.data[j * w + i0..j * w + i1];
                for (d, &cov) in dst.iter_mut().zip(src) {
                    match cov {
                        0 => {}
                        255 => *d = solid,
                        _ => *d = blend_mask(*d, color, cov),
                    }
                }
            }
            GlyphKind::Color => {
                let src = &bitmap.data[(j * w + i0) * 4..(j * w + i1) * 4];
                for (d, s) in dst.iter_mut().zip(src.as_chunks::<4>().0) {
                    *d = blend_premul(*d, *s);
                }
            }
        }
    }
}

fn fill_all(out: &mut RgbaImage, color: Rgba) {
    let px = [color.r, color.g, color.b, color.a];
    for chunk in out.data.as_chunks_mut::<4>().0 {
        *chunk = px;
    }
}

/// Writes a solid rectangle, clipped to the image.
fn fill_rect(out: &mut RgbaImage, rect: &RectFill) {
    let px = [rect.color.r, rect.color.g, rect.color.b, rect.color.a];
    let x0 = i64::from(rect.x).max(0);
    let y0 = i64::from(rect.y).max(0);
    let x1 = (i64::from(rect.x) + i64::from(rect.w)).min(i64::from(out.width));
    let y1 = (i64::from(rect.y) + i64::from(rect.h)).min(i64::from(out.height));
    if x0 >= x1 {
        return;
    }
    let stride = out.width as usize * 4;
    for y in y0..y1 {
        let start = y as usize * stride;
        let row = &mut out.data[start + x0 as usize * 4..start + x1 as usize * 4];
        for chunk in row.as_chunks_mut::<4>().0 {
            *chunk = px;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Palette;
    use crate::glyph::{FakeGlyphs, GlyphKey};
    use crate::scene::GlyphDraw;

    const WHITE: Rgba = Rgba::rgb(255, 255, 255);
    const RED: Rgba = Rgba::rgb(255, 0, 0);

    fn empty_scene(w: u32, h: u32, clear: Rgba) -> Scene {
        Scene {
            width: w,
            height: h,
            clear,
            rects: vec![],
            glyphs: vec![],
            overlays: vec![],
        }
    }

    fn glyph(text: &str, pen_x: i32, baseline_y: i32, color: Rgba) -> GlyphDraw {
        GlyphDraw {
            key: GlyphKey {
                text: text.to_string(),
                bold: false,
                italic: false,
            },
            pen_x,
            baseline_y,
            color,
        }
    }

    fn rect(x: i32, y: i32, w: u32, h: u32, color: Rgba) -> RectFill {
        RectFill { x, y, w, h, color }
    }

    #[test]
    fn clear_fills_everything() {
        let p = Palette::pt_default();
        let scene = empty_scene(10, 10, p.bg);
        let mut out = RgbaImage::new(0, 0);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.width, 10);
        assert_eq!(out.height, 10);
        for y in 0..10 {
            for x in 0..10 {
                assert_eq!(out.pixel(x, y), [0x17, 0x17, 0x17, 255]);
            }
        }
    }

    #[test]
    fn rect_is_exact() {
        let p = Palette::pt_default();
        let mut scene = empty_scene(10, 10, p.bg);
        scene.rects.push(rect(2, 3, 4, 5, RED));
        let mut out = RgbaImage::new(10, 10);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.pixel(2, 3), [255, 0, 0, 255]);
        assert_eq!(out.pixel(5, 7), [255, 0, 0, 255]);
        assert_eq!(out.pixel(6, 7), [0x17, 0x17, 0x17, 255]);
        assert_eq!(out.pixel(1, 3), [0x17, 0x17, 0x17, 255]);
    }

    #[test]
    fn mask_glyph_lands_at_pen_minus_top() {
        let p = Palette::pt_default();
        let mut scene = empty_scene(20, 20, p.bg);
        scene.glyphs.push(glyph("A", 4, 16, WHITE));
        let mut out = RgbaImage::new(20, 20);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.pixel(4, 10), [255, 255, 255, 255]);
        assert_eq!(out.pixel(4, 9), [0x17, 0x17, 0x17, 255]);
        assert_eq!(out.pixel(8, 10), [0x17, 0x17, 0x17, 255]);
    }

    #[test]
    fn color_glyph_blends_premultiplied() {
        let p = Palette::pt_default();
        let mut scene = empty_scene(10, 10, p.bg);
        scene.glyphs.push(glyph("😀", 0, 2, WHITE));
        let mut out = RgbaImage::new(10, 10);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        let expected = crate::blend::blend_premul([0x17, 0x17, 0x17, 255], [128, 0, 0, 128]);
        assert_eq!(out.pixel(0, 0), expected);
    }

    #[test]
    fn clips_negative_and_overflow() {
        let p = Palette::pt_default();
        let mut scene = empty_scene(10, 10, p.bg);
        scene.glyphs.push(glyph("A", -2, -2, WHITE));
        scene.glyphs.push(glyph("A", 9, 9, WHITE));
        scene.rects.push(rect(8, 8, 10, 10, RED));
        scene.rects.push(rect(-5, -5, 7, 7, RED));
        let mut out = RgbaImage::new(10, 10);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.pixel(9, 9), [255, 0, 0, 255]);
        assert_eq!(out.pixel(1, 1), [255, 0, 0, 255]);
    }

    #[test]
    fn overlay_after_glyph() {
        let p = Palette::pt_default();
        let mut scene = empty_scene(10, 10, p.bg);
        scene.glyphs.push(glyph("A", 0, 6, WHITE));
        scene.overlays.push(rect(0, 0, 4, 6, RED));
        let mut out = RgbaImage::new(10, 10);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.pixel(0, 0), [255, 0, 0, 255]);
    }

    /// Half-coverage mask glyphs, to see how text lands on a transparent ground.
    struct HalfGlyphs {
        inner: FakeGlyphs,
        last: Option<crate::glyph::GlyphBitmap>,
    }

    impl GlyphSource for HalfGlyphs {
        fn glyph(&mut self, key: &GlyphKey) -> Option<&crate::glyph::GlyphBitmap> {
            let mut g = self.inner.glyph(key)?.clone();
            g.data.iter_mut().for_each(|c| *c = 128);
            self.last = Some(g);
            self.last.as_ref()
        }
        fn font_units(&self) -> crate::metrics::FontUnits {
            self.inner.font_units()
        }
        fn set_scale(&mut self, scale: f32) {
            self.inner.set_scale(scale);
        }
    }

    fn transparent_scene(w: u32, h: u32) -> Scene {
        let clear = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        empty_scene(w, h, clear)
    }

    #[test]
    fn text_over_a_transparent_ground_is_premultiplied() {
        let mut scene = transparent_scene(20, 20);
        scene.glyphs.push(glyph("A", 4, 16, WHITE));
        let mut half = HalfGlyphs {
            inner: FakeGlyphs::new(4, 6),
            last: None,
        };
        let mut out = RgbaImage::new(20, 20);
        paint_scene(&scene, &mut half, &mut out);
        let expected = blend_mask([0, 0, 0, 0], WHITE, 128);
        assert_eq!(expected, [128, 128, 128, 128]);
        assert_eq!(out.pixel(4, 10), expected);

        // Coloured text: the colour is fg scaled by coverage, the alpha is the coverage.
        let mut scene = transparent_scene(20, 20);
        scene.glyphs.push(glyph("A", 4, 16, RED));
        paint_scene(&scene, &mut half, &mut out);
        assert_eq!(out.pixel(4, 10), blend_mask([0, 0, 0, 0], RED, 128));
        assert_eq!(out.pixel(4, 10)[3], 128);
    }

    #[test]
    fn a_default_cell_stays_alpha_zero() {
        let mut scene = transparent_scene(10, 10);
        scene.glyphs.push(glyph("A", 0, 6, WHITE));
        let mut out = RgbaImage::new(10, 10);
        paint_scene(&scene, &mut FakeGlyphs::new(4, 6), &mut out);
        assert_eq!(out.pixel(9, 9), [0, 0, 0, 0]);
        assert_eq!(out.pixel(0, 9), [0, 0, 0, 0]);
    }
}
