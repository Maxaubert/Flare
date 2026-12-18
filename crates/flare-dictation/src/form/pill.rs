//! The Living pill (round 4, variant 10).

use super::*;

// ---------------------------------------------------------------------------------------------------------------------
// The Living pill
// ---------------------------------------------------------------------------------------------------------------------

/// The pill's geometry for one frame (the mockup's `drawPill`).
pub struct Pill {
    /// The base radius, half width and half height in css px.
    pub r: f32,
    pub hw: f32,
    pub hh: f32,
    /// The skin's ripple, in css px.
    pub amp: f32,
}

/// What a column of the pill needs (everything that hangs on x alone).
struct PillCol {
    /// x with the shake taken off.
    x: f32,
    grad: [f32; 3],
    /// On the straight part: the rippled top and bottom; else the end cap's centre.
    band: bool,
    top: f32,
    bot: f32,
    cap_x: f32,
    /// The aura's capsule: on its straight part, or its cap's centre.
    aura_band: bool,
    aura_x: f32,
    /// The two ribbons: their y and the slope's correction to a perpendicular distance.
    rib: Option<[(f32, f32); 2]>,
}

impl Pill {
    pub fn of(b: &BlobLook) -> Pill {
        let r = base_r(ChipLook::Pill, b.lv);
        let e = ease(f64::from(b.lv)) as f32;
        let work = b.face == ChipFace::Working;
        let hw = r * (1.0 + 0.1 * e);
        let hh = r * (1.0 - 0.5 * e) * if work { 0.95 } else { 1.0 };
        let amp = match b.face {
            ChipFace::Listening => hh * 0.32 * b.lv,
            ChipFace::Working => hh * 0.08,
            _ => 0.0,
        };
        Pill { r, hw, hh, amp }
    }

    pub(super) fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
        let t = b.t as f32;
        let p: [[f32; 3]; 6] = b.palette.map(rgb);
        let (hw, hh, amp) = (self.hw, self.hh, self.amp);
        let listen = b.face == ChipFace::Listening;
        let work = b.face == ChipFace::Working;
        // The flowing rainbow: two runs of the palette along x, sliding right.
        let span = (hw * 2.4).max(90.0);
        let sh = (t * 0.35).rem_euclid(1.0) * span;
        let gx0 = -hw - sh;
        let blur = (self.r * 0.03).max(0.9);
        let bw = (2.0 * blur).max(0.6 / scale);
        let (ahw, ahh) = (hw * 1.02, hh * 1.05);
        let aura_blur = (hh * 0.4).max(4.0);
        let aura_a = if light { 0.55 } else { 0.75 };
        let shadow = Shadow::new((hw * 1.1).min(hh * 2.2), p[0], light);
        let glint = Glint {
            x: -hw * 0.35,
            y: -hh * 0.55,
            rx: (hw * 0.32).max(6.0),
            ry: (hh * 0.14).max(2.0),
            blur: (hh * 0.1).max(1.0),
            col: mixf(p[1], [255.0; 3], 0.45),
            a: 0.55,
        };
        let lw = (hh * 0.12).max(1.5);
        let rib_w = (2.0 * (hh * 0.08).max(1.0)).max(0.5 / scale);
        let glyph = glyph_of(b);
        let gs = (hh * 1.5).min(40.0);
        let ga = glyph_alpha(b);
        let mic_a = if listen {
            0.78 * (1.0 - ease(f64::from(b.voice) * 1.6) as f32)
        } else {
            0.0
        };
        let ms = hh * 1.15;
        let x1 = (hw - hh).max(0.0);
        let ax1 = (ahw - ahh).max(0.0);
        let hx = (ahw + 2.0 * aura_blur).max(shadow.r) + b.dx.abs() + 2.0;
        let hy = (ahh + amp + 2.0 * aura_blur).max(shadow.r * 1.12) + 2.0;
        let prep = |xr: f32| {
            let x = xr - b.dx;
            let u = ((x - gx0) / span * 6.0).clamp(0.0, 11.999);
            let i = u.floor() as usize;
            let grad = mixf(p[i % 6], p[(i + 1) % 6], u - i as f32);
            let band = x1 > 0.0 && x.abs() <= x1;
            let (top, bot) = if band && amp > 0.0 {
                let edge = (PI * (x + x1) / (2.0 * x1)).sin();
                let wav =
                    |u: f32, s: f32| amp * (u * 0.11 + t * s).sin() * (u * 0.037 - t * 2.3).sin();
                (-hh - wav(x, 9.1) * edge, hh + wav(x + 40.0, 7.7) * edge)
            } else {
                (-hh, hh)
            };
            let rib = ((listen || work) && x.abs() <= hw).then(|| {
                let k = 40.0 / (2.0 * hw);
                let i = (x + hw) * k;
                let u = i / 40.0 - 0.5;
                let env = (u * PI).cos();
                std::array::from_fn(|j| {
                    let fj = j as f32;
                    let off = if j == 1 { hh * 0.18 } else { -hh * 0.12 };
                    let (py, slope) = if work {
                        let ph = i * 0.5 - t * 4.0 + 2.0 * fj;
                        (ph.sin() * hh * 0.12 + off, ph.cos() * 0.5 * hh * 0.12 * k)
                    } else {
                        let ph = i * 0.55 + t * (8.0 + 3.0 * fj) + 1.7 * fj;
                        let a = hh * 0.55 * b.lv;
                        let dpy = ph.cos() * 0.55 * env - ph.sin() * (u * PI).sin() * PI / 40.0;
                        (ph.sin() * a * env + off, dpy * a * k)
                    };
                    (py, 1.0 / (1.0 + slope * slope).sqrt())
                })
            });
            PillCol {
                x,
                grad,
                band,
                top,
                bot,
                cap_x: if x < 0.0 { -x1 } else { x1 },
                aura_band: ax1 > 0.0 && x.abs() <= ax1,
                aura_x: if x < 0.0 { -ax1 } else { ax1 },
                rib,
            }
        };
        raster(scale, cap, (hx, hy), prep, |col, y| {
            let x = col.x;
            let mut out = [0.0f32; 4];
            over(&mut out, shadow.col, shadow.alpha(x, y));
            let ad = if col.aura_band {
                ahh - y.abs()
            } else {
                ahh - ((x - col.aura_x).powi(2) + y * y).sqrt()
            };
            if ad > -2.0 * aura_blur {
                over(&mut out, col.grad, aura_a * soft(ad, 2.0 * aura_blur));
            }
            let d = if col.band {
                (y - col.top).min(col.bot - y)
            } else {
                hh - ((x - col.cap_x).powi(2) + y * y).sqrt()
            };
            let a = soft(d, bw) * b.fade;
            if a > 0.0 {
                let mut c = col.grad;
                // Depth: a tinted top light, a deep bottom.
                let f = ((y + hh) / (2.0 * hh)).clamp(0.0, 1.0);
                if f < 0.4 {
                    blend(&mut c, [255.0, 225.0, 245.0], 0.3 * (1.0 - f / 0.4));
                } else {
                    blend(&mut c, [28.0, 4.0, 56.0], 0.5 * (f - 0.4) / 0.6);
                }
                // The voice ribbons inside the skin: a pale one, a deep one.
                if let Some(rib) = col.rib {
                    for (j, (py, inv)) in rib.iter().enumerate() {
                        let dp = (y - py).abs() * inv;
                        let (ink, ra) = if j == 1 {
                            ([42.0, 10.0, 85.0], 0.32)
                        } else {
                            ([255.0, 255.0, 255.0], 0.16)
                        };
                        blend(&mut c, ink, ra * soft(lw / 2.0 - dp, rib_w));
                    }
                }
                blend(&mut c, glint.col, glint.alpha(x, y));
                over(&mut out, c, a);
            }
            if let Some(g) = glyph {
                over(
                    &mut out,
                    [22.0, 4.0, 40.0],
                    0.78 * ga * b.fade * g.cover(x, y, gs, scale),
                );
            } else if mic_a > 0.0 {
                over(
                    &mut out,
                    [29.0, 6.0, 54.0],
                    mic_a * b.fade * Glyph::Mic.cover(x, y, ms, scale),
                );
            }
            out
        })
    }
}
