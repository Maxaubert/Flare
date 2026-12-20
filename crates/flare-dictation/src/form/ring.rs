//! The Breathing ring (round 5, variant 10, Max's pick of 2026-12-18), ported from the page's `vRing`: silent it is a
//! small ring of turning colour (a conic gradient) that breathes slowly; as the voice starts the hole closes and the
//! ring stretches into a wide pill whose skin ripples like the Living pill's. Working, done, error and kept are the
//! closed pill with the state's glyph.

use super::*;

/// The ring's turning colours while listening, working or kept (the conic gradient's seven stops).
pub const RING: [[u8; 3]; 7] = [
    hex(0xa855ff),
    hex(0xff3dc8),
    hex(0xff4d6d),
    hex(0xff8a3d),
    hex(0xff3dc8),
    hex(0x7a4dff),
    hex(0xa855ff),
];

/// atan2 to about 0.005 rad, enough for a colour wheel and far cheaper than the library's.
#[inline]
fn fast_atan2(y: f32, x: f32) -> f32 {
    let (ax, ay) = (x.abs(), y.abs());
    let mx = ax.max(ay);
    if mx <= 0.0 {
        return 0.0;
    }
    let a = ax.min(ay) / mx;
    let s = a * a;
    let mut r = ((-0.046_496_47 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    if ay > ax {
        r = PI / 2.0 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 {
        -r
    } else {
        r
    }
}

/// The ring's geometry for one frame.
pub struct Ring {
    /// The base radius, half width and half height (the pill's; the drawn height breathes a little while open).
    pub r: f32,
    pub hw: f32,
    pub hh: f32,
    /// The drawn half height and the skin's ripple.
    pub hd: f32,
    pub amp: f32,
    /// The hole's radius (0: closed) and its straight half length.
    pub hole: f32,
    pub hs: f32,
}

impl Ring {
    pub fn of(b: &BlobLook) -> Ring {
        let r = base_r(ChipLook::Ring, b.lv);
        let t = b.t as f32;
        let e = ease(f64::from(b.lv)) as f32;
        let listen = b.face == ChipFace::Listening;
        let work = b.face == ChipFace::Working;
        let hw = r * (1.0 + 0.02 * e);
        let hh = r * (1.0 - 0.5 * e);
        let close = if listen {
            let s = ((b.lv - 0.04) / 0.36).clamp(0.0, 1.0);
            s * s * (3.0 - 2.0 * s)
        } else {
            1.0
        };
        let breathe = 0.5 + 0.5 * (t * if work { 3.0 } else { 1.6 }).sin();
        let hole = hh * (0.42 + 0.12 * breathe) * (1.0 - close);
        Ring {
            r,
            hw,
            hh,
            hd: hh * (1.0 + 0.04 * breathe * (1.0 - close)),
            amp: if listen { hh * 0.3 * b.lv } else { 0.0 },
            hole: if hole > 0.6 { hole } else { 0.0 },
            hs: (hw - hh).max(0.0),
        }
    }

    pub(super) fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
        let t = b.t as f32;
        let (hw, hh, hd, amp, hole) = (self.hw, self.hh, self.hd, self.amp, self.hole);
        let work = b.face == ChipFace::Working;
        let stops: Vec<[f32; 3]> = match b.face {
            ChipFace::Done | ChipFace::Error => {
                let p = palette(b.face);
                p.iter().chain(&p[..1]).copied().map(rgb).collect()
            }
            _ => RING.iter().copied().map(rgb).collect(),
        };
        let segs = (stops.len() - 1) as f32;
        let start = t * if work { 2.0 } else { 0.6 };
        let colour = |x: f32, y: f32| {
            let u = ((fast_atan2(y, x) - start) / TAU).rem_euclid(1.0) * segs;
            let i = (u as usize).min(stops.len() - 2);
            mixf(stops[i], stops[i + 1], u - i as f32)
        };
        let bw = 2.0 * (self.r * 0.02).max(0.8);
        let aura_blur = (self.r * 0.16).max(4.0);
        let aura_a = if light { 0.55 } else { 0.8 } * 0.8;
        let shadow = Shadow::new(self.r * 1.3, rgb(palette(b.face)[0]), light);
        let glint = Glint {
            x: -hw * 0.35,
            y: -hh * 0.62,
            rx: (hw * 0.28).max(5.0),
            ry: (hh * 0.12).max(2.0),
            blur: (hh * 0.1).max(1.0),
            col: mixf(rgb(hex(0xff6fd0)), [255.0; 3], 0.45),
            a: 0.5,
        };
        // The soft inner shadow round the hole: a blurred stroke just outside it.
        let (ring_r, ring_w, ring_b) = (hole + hh * 0.05, hh * 0.16, 2.0 * (hh * 0.12).max(1.0));
        let glyph = glyph_of(b);
        let gs = (hh * 1.5).min(40.0);
        let ga = glyph_alpha(b);
        let x1 = (hw - hd).max(0.0);
        let hx = (hw + 2.0 * aura_blur).max(shadow.r) + b.dx.abs() + 2.0;
        let hy = (hd + amp + 2.0 * aura_blur).max(shadow.r * 1.12) + 2.0;
        let hs = self.hs;
        let wav = |u: f32, s: f32| amp * (u * 0.11 + t * s).sin() * (u * 0.037 - t * 2.3).sin();
        // Each node: what lies under the body (the shadow, then the aura: the body blurred), premultiplied; the body's
        // colour (the turning gradient, its depth, the hole's inner shadow, the glint); the signed distance into the
        // body (into the skin and out of the hole), cut per pixel so the edge stays sharp.
        let node = |x: f32, y: f32| {
            let x = x - b.dx;
            let mut base = [0.0f32; 4];
            over(&mut base, shadow.col, shadow.alpha(x, y));
            let d_out = if x1 > 0.0 && x.abs() <= x1 {
                let (top, bot) = if amp > 0.0 {
                    let edge = (PI * (x + x1) / (2.0 * x1)).sin();
                    (-hd - wav(x, 9.1) * edge, hd + wav(x + 40.0, 7.7) * edge)
                } else {
                    (-hd, hd)
                };
                (y - top).min(bot - y)
            } else {
                let cx = if x < 0.0 { -x1 } else { x1 };
                hd - ((x - cx).powi(2) + y * y).sqrt()
            };
            let d_hole = if hole > 0.0 {
                hole - ((x - x.clamp(-hs, hs)).powi(2) + y * y).sqrt()
            } else {
                -1e3
            };
            let d = d_out.min(-d_hole);
            if d <= -2.0 * aura_blur {
                return [base[0], base[1], base[2], base[3], 0.0, 0.0, 0.0, d];
            }
            let mut c = colour(x, y);
            over(&mut base, c, aura_a * soft(d, 2.0 * aura_blur));
            let f = ((y + hh) / (2.0 * hh)).clamp(0.0, 1.0);
            if f < 0.45 {
                blend(&mut c, [255.0, 225.0, 245.0], 0.22 * (1.0 - f / 0.45));
            } else {
                blend(&mut c, [28.0, 4.0, 56.0], 0.5 * (f - 0.45) / 0.55);
            }
            if hole > 0.0 {
                let dr = ((x * x + y * y).sqrt() - ring_r).abs();
                blend(
                    &mut c,
                    [28.0, 4.0, 56.0],
                    0.45 * soft(ring_w / 2.0 - dr, ring_b),
                );
            }
            blend(&mut c, glint.col, glint.alpha(x, y));
            [base[0], base[1], base[2], base[3], c[0], c[1], c[2], d]
        };
        grid_raster(scale, cap, (hx, hy), node, |v, x, y| {
            let x = x - b.dx;
            let mut out = [v[0], v[1], v[2], v[3]];
            let a = soft(v[7], bw) * b.fade;
            if a > 0.0 {
                over(&mut out, [v[4], v[5], v[6]], a);
            }
            if let Some(g) = glyph {
                over(
                    &mut out,
                    [22.0, 4.0, 40.0],
                    0.78 * ga * b.fade * g.cover(x, y, gs, scale),
                );
            }
            out
        })
    }
}
