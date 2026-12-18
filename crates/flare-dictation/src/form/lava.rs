//! Lava (round 4, variant 12).

use super::*;

// ---------------------------------------------------------------------------------------------------------------------
// Lava
// ---------------------------------------------------------------------------------------------------------------------

/// Lava's body for one frame (the mockup's `drawLava`): a centre disc and six coloured droplets, blurred, laid over
/// each other and cut at a threshold. The body's centre of mass is moved onto the anchor.
pub struct Lava {
    pub r: f32,
    /// x, y, radius; the colour's palette index.
    pub discs: [(f32, f32, f32, usize); 7],
    /// The droplets' blur (a Gaussian's sigma), css px.
    pub sigma: f32,
}

/// The field's threshold: the body is opaque from here up (the mockup's `(a - 0.34) / 0.26`).
const LAVA_CUT: f32 = 0.34;
const LAVA_SOFT: f32 = 0.26;

impl Lava {
    /// The droplets where the mockup puts them, their area-weighted centre on the anchor.
    pub(super) fn raw(b: &BlobLook) -> Lava {
        let r = base_r(ChipLook::Lava, b.lv);
        let t = b.t as f32;
        let lv = b.lv;
        let work = b.face == ChipFace::Working;
        let listen = b.face == ChipFace::Listening;
        let spread = if work { 0.28 } else { 0.12 + 0.42 * lv };
        let mut discs = [(0.0, 0.0, r * 0.74, 5usize); 7];
        for (i, d) in discs.iter_mut().enumerate().skip(1) {
            let k = (i - 1) as f32;
            let sp = if work { 1.6 } else { 0.55 } + 0.12 * k;
            let dir = if (i - 1) % 2 == 1 { 1.0 } else { -0.8 };
            let a = k / 6.0 * TAU + t * sp * dir;
            let dist = r * spread * (0.88 + 0.14 * (t * 1.3 + k * 2.1).sin()) + r * 0.18;
            let wob = if listen {
                0.1 * lv * (t * 8.0 + k).sin()
            } else {
                0.0
            };
            let rb = r * (0.48 + 0.08 * (t * 2.1 + k * 1.4).sin() + wob);
            *d = (a.cos() * dist, a.sin() * dist, rb, i - 1);
        }
        let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
        for d in &discs {
            let w = d.2 * d.2;
            sx += d.0 * w;
            sy += d.1 * w;
            sw += w;
        }
        let mut lava = Lava {
            r,
            discs,
            sigma: (r * 0.24).max(5.0),
        };
        lava.shift(sx / sw, sy / sw);
        lava
    }

    /// The body for a frame: the droplets, then moved again by the opaque body's own centre of mass (taken on a
    /// 3 px grid), since overlapping droplets do not weigh as their areas do.
    pub fn of(b: &BlobLook) -> Lava {
        let mut lava = Lava::raw(b);
        let reach = lava.reach_x() + 2.0 * lava.sigma;
        let n = (reach / 3.0).ceil() as i32;
        let (mut sx, mut sy, mut sw) = (0.0f32, 0.0f32, 0.0f32);
        for gy in -n..=n {
            for gx in -n..=n {
                let (x, y) = (gx as f32 * 3.0, gy as f32 * 3.0);
                let k = smooth01((lava.field(x, y).0 - LAVA_CUT) / LAVA_SOFT);
                if k > 0.78 {
                    sx += x;
                    sy += y;
                    sw += 1.0;
                }
            }
        }
        if sw > 0.0 {
            lava.shift(sx / sw, sy / sw);
        }
        lava
    }

    fn shift(&mut self, x: f32, y: f32) {
        for d in self.discs.iter_mut() {
            d.0 -= x;
            d.1 -= y;
        }
    }

    /// How far the droplets reach from the centre (for the chip's `r` and the painted box).
    pub fn reach_x(&self) -> f32 {
        self.discs
            .iter()
            .map(|d| d.0.abs().max(d.1.abs()) + d.2)
            .fold(0.0, f32::max)
    }

    /// The field at css (x, y): its alpha and its premultiplied colour's palette weights, each droplet blurred and
    /// laid over the ones before it.
    fn field(&self, x: f32, y: f32) -> (f32, [f32; 7]) {
        let w = 2.0 * self.sigma;
        let mut a = 0.0f32;
        let mut k = [0.0f32; 7];
        for (i, d) in self.discs.iter().enumerate() {
            let (dx, dy) = (x - d.0, y - d.1);
            let reach = d.2 + w;
            if dx.abs() > reach || dy.abs() > reach {
                continue;
            }
            let ai = soft(d.2 - (dx * dx + dy * dy).sqrt(), w);
            if ai > 0.0 {
                for v in k.iter_mut() {
                    *v *= 1.0 - ai;
                }
                k[i] += ai;
                a = ai + a * (1.0 - ai);
            }
        }
        (a, k)
    }

    pub(super) fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
        let p: [[f32; 3]; 6] = b.palette.map(rgb);
        let r = self.r;
        let aura_a = if light { 0.5 } else { 0.75 };
        let shadow = Shadow::new(r * 1.35, p[0], light);
        // The shade's two circles (the mockup's `shadeAtop` at 1.05 r): a lit spot up left, a deep rim.
        let rs = r * 1.05;
        let (fx, fy, r0, r1) = (-0.3 * rs, -0.35 * rs, 0.05 * rs, 1.05 * rs);
        let dr = r1 - r0;
        let (ex, ey) = (-fx, -fy);
        let qa = ex * ex + ey * ey - dr * dr;
        let glint = Glint {
            x: -r * 0.42,
            y: -r * 0.5,
            rx: r * 0.28,
            ry: r * 0.12,
            blur: (r * 0.06).max(1.0),
            col: mixf(p[1], [255.0; 3], 0.45),
            a: 0.55,
        };
        let glyph = glyph_of(b);
        let gs = r.min(44.0);
        let ga = glyph_alpha(b);
        let cols: [[f32; 3]; 7] = std::array::from_fn(|i| p[self.discs[i].3]);
        let reach = self.reach_x() + 2.0 * self.sigma;
        let hx = reach.max(shadow.r) + b.dx.abs() + 2.0;
        let hy = reach.max(shadow.r * 1.12) + 2.0;
        // The field is smooth (its blur is at least 5 css px): it is taken on a 2 css px grid and read between.
        const G: f32 = 2.0;
        let n = ((reach + 2.0) / G).ceil() as i32;
        let gw = (2 * n + 1) as usize;
        // Each node: the shaded body colour premultiplied by the field's alpha (so reading between a node in the body
        // and one outside it keeps the colour), then the alpha. The aura wears the same colour.
        let mut grid = vec![[0.0f32; 4]; gw * gw];
        for gy in -n..=n {
            for gx in -n..=n {
                let (x, y) = (gx as f32 * G, gy as f32 * G);
                let (a, k) = self.field(x, y);
                if a < 0.01 {
                    continue;
                }
                let mut c = [0.0f32; 3];
                for (kv, col) in k.iter().zip(cols.iter()) {
                    for j in 0..3 {
                        c[j] += col[j] * kv;
                    }
                }
                // Straight colour, saturated 1.45 about its grey (the mockup's pass).
                let mut sat = [c[0] / a, c[1] / a, c[2] / a];
                let m = (sat[0] + sat[1] + sat[2]) / 3.0;
                for v in sat.iter_mut() {
                    *v = (m + (*v - m) * 1.45).clamp(0.0, 255.0);
                }
                // The two-circle radial shade: solve for the circle this point lies on.
                let mut body = sat;
                let (qx, qy) = (x - fx, y - fy);
                let qb = -2.0 * (qx * ex + qy * ey + r0 * dr);
                let qc = qx * qx + qy * qy - r0 * r0;
                let disc = (qb * qb - 4.0 * qa * qc).max(0.0).sqrt();
                let st = if qa.abs() > 1e-6 {
                    (-qb - disc) / (2.0 * qa)
                } else {
                    -qc / qb.min(-1e-6)
                };
                if st < 0.5 {
                    blend(
                        &mut body,
                        [255.0, 230.0, 250.0],
                        0.1 * (1.0 - 2.0 * st.max(0.0)),
                    );
                } else {
                    blend(
                        &mut body,
                        [26.0, 4.0, 52.0],
                        0.42 * (2.0 * st - 1.0).min(1.0),
                    );
                }
                grid[(gy + n) as usize * gw + (gx + n) as usize] =
                    [body[0] * a, body[1] * a, body[2] * a, a];
            }
        }
        // Reads the grid between its nodes. The column's node and fraction are worked out once per column, and the
        // grid is first read between its rows once per pixel row (`band`), so a pixel only reads between two nodes.
        let last = (gw - 1) as f32;
        let mut band = vec![[0.0f32; 4]; gw];
        let mut band_y = f32::NAN;
        let mut band_on = false;
        raster(
            scale,
            cap,
            (hx, hy),
            |xr| {
                let x = xr - b.dx;
                let u = x / G + n as f32;
                let i = if u >= 0.0 && u < last {
                    u as usize
                } else {
                    usize::MAX
                };
                (x, i, u - i as f32)
            },
            |&(x, i, fu), y| {
                if y != band_y {
                    band_y = y;
                    let v = y / G + n as f32;
                    band_on = v >= 0.0 && v < last;
                    if band_on {
                        let j = v as usize;
                        let fv = v - j as f32;
                        let (top, bot) = (
                            &grid[j * gw..(j + 1) * gw],
                            &grid[(j + 1) * gw..(j + 2) * gw],
                        );
                        for ((o, t), d) in band.iter_mut().zip(top).zip(bot) {
                            for q in 0..4 {
                                o[q] = t[q] + (d[q] - t[q]) * fv;
                            }
                        }
                    }
                }
                let read = || -> Option<[f32; 4]> {
                    if !band_on || i == usize::MAX {
                        return None;
                    }
                    let (l, r) = (&band[i], &band[i + 1]);
                    let a = l[3] + (r[3] - l[3]) * fu;
                    if a < 0.02 {
                        return None;
                    }
                    Some([
                        l[0] + (r[0] - l[0]) * fu,
                        l[1] + (r[1] - l[1]) * fu,
                        l[2] + (r[2] - l[2]) * fu,
                        a,
                    ])
                };
                let mut out = [0.0f32; 4];
                over(&mut out, shadow.col, shadow.alpha(x, y));
                if let Some(f) = read() {
                    let a = f[3];
                    let inv = 1.0 / a;
                    let mut body = [f[0] * inv, f[1] * inv, f[2] * inv];
                    // The aura: the body blurred again behind itself.
                    over(&mut out, body, aura_a * smooth01((a - 0.04) / 0.46));
                    let k = smooth01((a - LAVA_CUT) / LAVA_SOFT) * b.fade;
                    if k > 0.0 {
                        blend(&mut body, glint.col, glint.alpha(x, y));
                        over(&mut out, body, k);
                    }
                }
                if let Some(g) = glyph {
                    over(
                        &mut out,
                        [20.0, 4.0, 38.0],
                        0.8 * ga * b.fade * g.cover(x, y, gs, scale),
                    );
                }
                out
            },
        )
    }
}
