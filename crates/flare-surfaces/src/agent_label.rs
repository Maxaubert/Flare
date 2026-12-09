//! The agent pointer's label: a dark tooltip bubble with a hairline of the glow's first colour (Max, 2026-12-08:
//! "match Flare Browser's look exactly"). Ported from Flare Browser's `fb_win::tip_look` (the bubble of `tip.slint`:
//! radius 6, a hairline border, a drop shadow 6 px down, 18 px soft, `#0000008c`) with its tests. The text is drawn
//! by the system (`flare_win::agent_cursor::label_bubble`); this is the pure framing around it.

/// The bubble's fill, ink and hairline (Flare Browser's pointer label).
pub const FILL: Rgb = [0x24, 0x1d, 0x33];
pub const INK: Rgb = [0xf7, 0xf0, 0xff];
pub const HAIRLINE: Rgba = [0xbc, 0x82, 0xf3, 0xff];

/// The bubble's corner radius, in logical pixels (`tip.slint`).
pub const RADIUS: f32 = 6.0;
/// The shadow's drop and softness (`drop-shadow-offset-y`, `drop-shadow-blur`), logical pixels, and its alpha.
const SHADOW_DROP: f32 = 6.0;
const SHADOW_BLUR: f32 = 18.0;
const SHADOW_ALPHA: f32 = 140.0 / 255.0;
/// How far the picture reaches past the bubble for its shadow, in logical pixels (the blur's reach below the drop).
pub const MARGIN: f32 = 30.0;
/// The text's padding inside the bubble (`tip.slint`: 8 across, 4 down), logical pixels.
pub const PAD_X: f32 = 8.0;
pub const PAD_Y: f32 = 4.0;
/// The text's size, logical pixels of character height (Slint's `font-size: 12px`).
pub const FONT_PX: f32 = 12.0;
/// A name longer than this is cut (the label stays a label).
pub const LABEL_CHARS: usize = 24;

/// A colour, RGB.
pub type Rgb = [u8; 3];
/// A colour with its alpha, RGBA (not premultiplied).
pub type Rgba = [u8; 4];

/// The label's words: the agent's name, trimmed and cut to [`LABEL_CHARS`].
pub fn label_text(label: &str) -> String {
    label.trim().chars().take(LABEL_CHARS).collect()
}

/// The hairline border: `divider` over the bubble's fill.
pub fn border_over(fill: Rgb, divider: Rgba) -> Rgb {
    let a = u32::from(divider[3]);
    let mut out = fill;
    for (k, c) in out.iter_mut().enumerate() {
        let (f, d) = (u32::from(fill[k]), u32::from(divider[k]));
        *c = u8::try_from((f * (255 - a) + d * a + 127) / 255).unwrap_or(255);
    }
    out
}

fn scale_of(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// The margin around the bubble in device pixels at `scale`.
pub fn margin(scale: f32) -> i32 {
    (MARGIN * scale_of(scale)).ceil() as i32
}

/// The hairline's width in device pixels (`Px.hair()`: max(1, floor(scale))).
fn hair(scale: f32) -> f32 {
    scale_of(scale).floor().max(1.0)
}

/// Signed distance from `(px, py)` to a rounded box `(0, 0, w, h)` of radius `r`: below 0 inside.
pub fn rounded_distance(px: f32, py: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let r = r.min(hw).min(hh).max(0.0);
    let qx = (px - hw).abs() - (hw - r);
    let qy = (py - hh).abs() - (hh - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// erf, to 1.5e-7 (Abramowitz and Stegun 7.1.26).
fn erf(x: f32) -> f32 {
    let s = x.signum();
    let x = f64::from(x.abs());
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    s * y as f32
}

/// The shadow's alpha at a signed distance `d` from its (dropped) box: a box blurred by a Gaussian of `sigma`.
fn shadow_at(d: f32, sigma: f32) -> f32 {
    SHADOW_ALPHA * 0.5 * (1.0 - erf(d / (sigma * std::f32::consts::SQRT_2)))
}

/// The bubble's pixels: premultiplied BGRA rows top down, `(w + 2m)` by `(h + 2m)` (`m` from [`margin`]). `inner` is
/// the bubble's box `w` by `h` as drawn (BGRA, its fill and its text; its alpha is ignored), `border` the hairline's
/// colour ([`border_over`]). The rounded bubble is opaque, its border a hairline inside its edge, the shadow below and
/// around it. None when `inner` is not `w * h * 4` long or the box is empty.
pub fn pixels(
    w: i32,
    h: i32,
    scale: f32,
    inner: &[u8],
    border: Rgb,
) -> Option<(i32, i32, Vec<u8>)> {
    let (uw, uh) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?);
    if uw == 0 || uh == 0 || inner.len() != uw * uh * 4 {
        return None;
    }
    let s = scale_of(scale);
    let m = margin(scale);
    let (fw, fh) = (w + 2 * m, h + 2 * m);
    let mut out = vec![0u8; usize::try_from(fw).ok()? * usize::try_from(fh).ok()? * 4];
    let (bw, bh, r) = (w as f32, h as f32, RADIUS * s);
    let (drop, sigma, line) = (SHADOW_DROP * s, SHADOW_BLUR * s / 2.0, hair(scale));
    for y in 0..fh {
        for x in 0..fw {
            let (px, py) = (x as f32 + 0.5 - m as f32, y as f32 + 0.5 - m as f32);
            let d = rounded_distance(px, py, bw, bh, r);
            // The bubble's cover of this pixel, smoothed over one device pixel at its edge.
            let c = (0.5 - d).clamp(0.0, 1.0);
            let shadow = if c < 1.0 {
                shadow_at(rounded_distance(px, py - drop, bw, bh, r), sigma)
            } else {
                0.0
            };
            let a = c + shadow * (1.0 - c);
            if a <= 0.0 {
                continue;
            }
            let o = usize::try_from((y * fw + x) * 4).ok()?;
            if c > 0.0 {
                let (ix, iy) = (
                    (x - m).clamp(0, w - 1) as usize,
                    (y - m).clamp(0, h - 1) as usize,
                );
                let i = (iy * uw + ix) * 4;
                // The border: `line` device pixels just inside the edge.
                let b = (line + 0.5 + d).clamp(0.0, 1.0);
                for k in 0..3 {
                    let ink = f32::from(inner[i + k]) * (1.0 - b) + f32::from(border[2 - k]) * b;
                    out[o + k] = (ink * c).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[o + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some((fw, fh, out))
}

/// The bubble's box drawn from a text coverage mask (`text_w` by `text_h`, 0..255, as a system without text on a
/// fill draws it): the fill, the ink over it by the mask, padded [`PAD_X`] across and [`PAD_Y`] down at `scale`.
/// Gives the box's size and its BGRA pixels, as [`pixels`] takes them.
pub fn inner_from_mask(text_w: u32, text_h: u32, mask: &[u8], scale: f32) -> (i32, i32, Vec<u8>) {
    let s = scale_of(scale);
    let (px, py) = ((PAD_X * s).round() as i32, (PAD_Y * s).round() as i32);
    let (tw, th) = (text_w as i32, text_h as i32);
    let (w, h) = (tw + 2 * px, th + 2 * py);
    let mut out = Vec::with_capacity((w * h * 4).max(0) as usize);
    for y in 0..h {
        for x in 0..w {
            let (tx, ty) = (x - px, y - py);
            let k = if tx >= 0 && ty >= 0 && tx < tw && ty < th {
                mask.get((ty * tw + tx) as usize)
                    .map_or(0.0, |v| f32::from(*v) / 255.0)
            } else {
                0.0
            };
            for c in [2, 1, 0] {
                let v = f32::from(FILL[c]) * (1.0 - k) + f32::from(INK[c]) * k;
                out.push(v.round() as u8);
            }
            out.push(255);
        }
    }
    (w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: Rgb = [0x1f, 0x1f, 0x1e];
    const DIVIDER: Rgba = [0xff, 0xff, 0xff, 0x12];

    fn at(px: &[u8], fw: i32, x: i32, y: i32) -> [u8; 4] {
        let i = usize::try_from((y * fw + x) * 4).unwrap();
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    fn inner(w: i32, h: i32) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..w * h {
            v.extend_from_slice(&[DARK[2], DARK[1], DARK[0], 0]);
        }
        v
    }

    #[test]
    fn the_bubble_is_opaque_with_a_border_and_a_shadow_below() {
        let (w, h) = (80, 24);
        let b = border_over(DARK, DIVIDER);
        let (fw, fh, px) = pixels(w, h, 1.0, &inner(w, h), b).expect("pixels");
        let m = margin(1.0);
        assert_eq!((fw, fh), (w + 2 * m, h + 2 * m));
        // Inside: the fill, opaque (GDI's zero alpha is not kept).
        assert_eq!(
            at(&px, fw, m + 40, m + 12),
            [DARK[2], DARK[1], DARK[0], 255]
        );
        // The border: the first row inside the top edge is the hairline's colour.
        assert_eq!(at(&px, fw, m + 40, m), [b[2], b[1], b[0], 255]);
        // The shadow: darker below than above, nothing at the window's edge.
        let below = at(&px, fw, m + 40, m + h + 6)[3];
        let above = at(&px, fw, m + 40, m - 6)[3];
        assert!(below > above && below > 40, "{below} {above}");
        assert!(at(&px, fw, m + 40, fh - 1)[3] < 6);
        assert!(at(&px, fw, 0, 0)[3] < 4);
        // Premultiplied: no colour above the alpha anywhere.
        for p in px.as_chunks::<4>().0 {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        }
        // The rounded corner: the box's own corner pixel is not fully covered.
        assert!(at(&px, fw, m, m)[3] < 255);
    }

    #[test]
    fn a_wrong_inner_size_or_an_empty_box_gives_nothing() {
        assert!(pixels(10, 10, 1.0, &[0; 12], DARK).is_none());
        assert!(pixels(0, 10, 1.0, &[], DARK).is_none());
    }

    #[test]
    fn the_border_is_the_divider_over_the_fill() {
        assert_eq!(border_over([0, 0, 0], DIVIDER), [18, 18, 18]);
        assert_eq!(
            border_over([255, 255, 255], [0, 0, 0, 0x12]),
            [237, 237, 237]
        );
        assert_eq!(border_over(DARK, [255, 0, 0, 0]), DARK);
        assert_eq!(border_over(DARK, [9, 8, 7, 255]), [9, 8, 7]);
        // The pointer's hairline is fully the glow's first colour.
        assert_eq!(border_over(FILL, HAIRLINE), [0xbc, 0x82, 0xf3]);
    }

    #[test]
    fn the_margin_and_the_hairline_follow_the_scale() {
        assert_eq!(margin(1.0), 30);
        assert_eq!(margin(2.25), 68);
        assert_eq!(margin(f32::NAN), 30);
        assert!((hair(2.25) - 2.0).abs() < f32::EPSILON);
        assert!((hair(1.5) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn erf_is_close() {
        assert!(erf(0.0).abs() < 1e-6);
        assert!((erf(1.0) - 0.842_700_8).abs() < 1e-5);
        assert!((erf(-1.0) + 0.842_700_8).abs() < 1e-5);
    }

    #[test]
    fn a_long_name_is_cut_and_trimmed() {
        assert_eq!(label_text("  Claude "), "Claude");
        assert_eq!(label_text(&"x".repeat(100)).len(), LABEL_CHARS);
    }

    #[test]
    fn a_mask_is_inked_on_the_fill_inside_the_padding() {
        let mask = vec![255u8; 10 * 4];
        let (w, h, px) = inner_from_mask(10, 4, &mask, 1.0);
        assert_eq!((w, h), (10 + 16, 4 + 8));
        assert_eq!(px.len(), (w * h * 4) as usize);
        // The padding is the fill, the text the ink.
        assert_eq!(&px[0..4], &[FILL[2], FILL[1], FILL[0], 255]);
        let i = ((4 * w + 8) * 4) as usize;
        assert_eq!(&px[i..i + 4], &[INK[2], INK[1], INK[0], 255]);
    }
}
