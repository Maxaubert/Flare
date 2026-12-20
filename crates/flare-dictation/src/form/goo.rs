//! The round 5 gooey looks (Max's picks, 2026-12-18): Triad (1), Duotone (3), Obsidian (4), Halo (6) and Beads (7)
//! of `docs/mockups/2026-12-17-chip-round5/index.html`, ported from its `vTriad`, `vDuo`, `vObsidian`, `vHalo` and
//! `vBeads` with the page's shared `goo`, `finish` and `place`.
//!
//! Each body is a few coloured balls, each blurred and laid over the ones before it, then cut where the blurred
//! alpha crosses the page's goo filter (`24 a - 9`) with its colour saturated 1.35. The balls are moved so their
//! r²-weighted centre sits on the anchor (the page's `centre`) and then again by the cut body's own centre of mass,
//! so the body never drifts off its spot. The finish is Lava's: a two-circle shade, a tinted glint and the state's
//! glyph; behind it a colour aura (the body blurred again) and the tinted under-shadow.

use super::*;

/// Triad: molten pink, violet and orange.
pub const TRIAD: [[u8; 3]; 3] = [hex(0xff3d7a), hex(0xa63dff), hex(0xff7a2a)];
/// Duotone: hot pink and electric blue.
pub const DUO: [[u8; 3]; 2] = [hex(0xff2d8a), hex(0x3a5bff)];
/// Obsidian's rim and inner lights.
pub const OBS: [[u8; 3]; 4] = [hex(0xff2fa0), hex(0x7b4dff), hex(0xff6a3d), hex(0x2fd2ff)];
/// Halo's nine droplets.
pub const HALO: [[u8; 3]; 9] = [
    hex(0xa855ff),
    hex(0xff3dc8),
    hex(0xff4d6d),
    hex(0xff8a3d),
    hex(0xff4d6d),
    hex(0xff3dc8),
    hex(0xa855ff),
    hex(0x6a5cff),
    hex(0x7a4dff),
];
/// Beads: blue, violet, pink and orange.
pub const BEAD: [[u8; 3]; 5] = [
    hex(0x5b6cff),
    hex(0x9a45ff),
    hex(0xe03dff),
    hex(0xff3d8e),
    hex(0xff6a3d),
];
/// Obsidian's dark glass.
const GLASS: [f32; 3] = [23.0, 10.0, 40.0];
/// The page's goo filter: alpha `24 a - 9`, so the body is opaque from 0.417 up and clear under 0.375.
const GOO_GAIN: f32 = 24.0;
const GOO_CUT: f32 = 9.0;
/// The page's goo filter's saturation (`feColorMatrix type="saturate" values="1.35"`).
const GOO_SAT: f32 = 1.35;

/// The goo filter's alpha for a blurred alpha `a`.
#[inline]
fn cut(a: f32) -> f32 {
    (GOO_GAIN * a - GOO_CUT).clamp(0.0, 1.0)
}

/// `feColorMatrix type="saturate"` on a straight colour.
fn saturate([r, g, b]: [f32; 3], s: f32) -> [f32; 3] {
    [
        ((0.213 + 0.787 * s) * r + (0.715 - 0.715 * s) * g + (0.072 - 0.072 * s) * b)
            .clamp(0.0, 255.0),
        ((0.213 - 0.213 * s) * r + (0.715 + 0.285 * s) * g + (0.072 - 0.072 * s) * b)
            .clamp(0.0, 255.0),
        ((0.213 - 0.213 * s) * r + (0.715 - 0.715 * s) * g + (0.072 + 0.928 * s) * b)
            .clamp(0.0, 255.0),
    ]
}

/// One soft ball: its centre and radius in css px from the anchor, and its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub col: [f32; 3],
}

fn ball(x: f32, y: f32, r: f32, col: [f32; 3]) -> Ball {
    Ball { x, y, r, col }
}

/// A body's balls blurred by `sigma` and laid over each other in order: the alpha and the premultiplied colour at css
/// (x, y) (canvas blurs each fill on its own).
fn field(balls: &[Ball], sigma: f32, x: f32, y: f32) -> (f32, [f32; 3]) {
    let w = 2.0 * sigma;
    let mut a = 0.0f32;
    let mut c = [0.0f32; 3];
    for d in balls {
        let (dx, dy) = (x - d.x, y - d.y);
        let reach = d.r + w;
        if dx.abs() > reach || dy.abs() > reach {
            continue;
        }
        let ai = soft(d.r - (dx * dx + dy * dy).sqrt(), w);
        if ai > 0.0 {
            for (cj, dj) in c.iter_mut().zip(d.col) {
                *cj = dj * ai + *cj * (1.0 - ai);
            }
            a = ai + a * (1.0 - ai);
        }
    }
    (a, c)
}

/// The r²-weighted centre of `balls` (the page's `centre`).
fn mass(balls: &[Ball]) -> (f32, f32) {
    let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
    for b in balls {
        let w = b.r * b.r;
        sx += b.x * w;
        sy += b.y * w;
        sw += w;
    }
    if sw > 0.0 {
        (sx / sw, sy / sw)
    } else {
        (0.0, 0.0)
    }
}

/// A round 5 gooey body for one frame.
pub struct Goo {
    /// The base radius `R` (the page's `sizeR`).
    pub r: f32,
    pub balls: Vec<Ball>,
    /// The goo blur's sigma, css px.
    pub sigma: f32,
    /// Obsidian: the dark glass core (the same balls shrunk), cut like the body and laid on it.
    pub core: Vec<Ball>,
    /// Obsidian: the glowing lights inside the glass, blurred by `light_sigma`, at 0.85.
    pub lights: Vec<Ball>,
    pub light_sigma: f32,
    /// The glint's tint (mixed 45 % to white) and the glyph's ink and alpha.
    pub glint: [f32; 3],
    pub ink: [f32; 3],
    pub ink_a: f32,
    /// Beads: the dark mic's alpha while listening.
    pub mic: f32,
    /// The aura's strength (the page's `aura`: 1 for Obsidian, else 0.8).
    pub aura: f32,
}

/// The colours a round 5 look wears for a face: its own while listening, working or kept; mint when done, ember red on
/// an error.
pub fn colours(kind: ChipLook, face: ChipFace) -> Vec<[f32; 3]> {
    let own: &[[u8; 3]] = match kind {
        ChipLook::Triad => &TRIAD,
        ChipLook::Duotone => &DUO,
        ChipLook::Obsidian => &OBS,
        ChipLook::Halo => &HALO,
        ChipLook::Beads => &BEAD,
        ChipLook::Ring => &super::ring::RING,
        ChipLook::Blob | ChipLook::Lava | ChipLook::Pill => &SIRI_F,
    };
    match face {
        ChipFace::Done | ChipFace::Error => {
            let p = palette(face);
            // Duotone keeps two colours.
            let n = if kind == ChipLook::Duotone { 2 } else { 6 };
            p[..n].iter().copied().map(rgb).collect()
        }
        _ => own.iter().copied().map(rgb).collect(),
    }
}

impl Goo {
    /// The balls where the page puts them, their r²-weighted centre on the anchor.
    pub(super) fn raw(b: &BlobLook) -> Goo {
        let r = base_r(b.kind, b.lv);
        let t = b.t as f32;
        let l = b.lv;
        let e = ease(f64::from(l)) as f32;
        let work = b.face == ChipFace::Working;
        let listen = b.face == ChipFace::Listening;
        let p = colours(b.kind, b.face);
        let pc = |i: usize| p[i % p.len()];
        let dark = [20.0, 4.0, 38.0];
        let mut g = Goo {
            r,
            balls: Vec::new(),
            sigma: r * 0.2,
            core: Vec::new(),
            lights: Vec::new(),
            light_sigma: r * 0.16,
            glint: pc(1),
            ink: dark,
            ink_a: 0.8,
            mic: 0.0,
            aura: 0.8,
        };
        match b.kind {
            ChipLook::Triad => {
                let rot = t * if work { 1.6 } else { 0.35 };
                let (d, rr) = (r * (0.06 + 0.46 * e), r * (0.78 - 0.3 * e));
                g.balls
                    .push(ball(0.0, 0.0, r * (0.5 - 0.1 * e), mixf(pc(0), pc(1), 0.5)));
                for i in 0..3 {
                    let fi = i as f32;
                    let a = rot + fi * TAU / 3.0 + 0.12 * (t * 1.1 + fi * 2.0).sin();
                    let dd = d * (1.0 + 0.16 * l * (t * 8.3 + fi * 2.1).sin());
                    let rb = rr * (1.0 + 0.1 * l * (t * 6.1 + fi * 1.7).sin());
                    g.balls.push(ball(a.cos() * dd, a.sin() * dd, rb, pc(i)));
                }
            }
            ChipLook::Duotone => {
                let sp = if work { 1.5 } else { 0.45 };
                for i in 0..8 {
                    let fi = i as f32;
                    let dir = if i % 2 == 1 { 1.0 } else { -1.0 };
                    let a = fi / 8.0 * TAU + t * sp * dir * 0.7;
                    let d = r
                        * (0.12 + 0.42 * e)
                        * (0.85 + 0.15 * (t * 1.7 + fi * 2.3).sin())
                        * (1.0 + 0.12 * l * (t * 8.7 + fi).sin());
                    g.balls
                        .push(ball(a.cos() * d, a.sin() * d, r * (0.66 - 0.22 * e), pc(i)));
                }
                g.glint = rgb(hex(0xff6fd0));
            }
            ChipLook::Obsidian => {
                g.balls.push(ball(0.0, 0.0, r * (0.7 - 0.12 * e), pc(0)));
                for i in 0..5 {
                    let fi = i as f32;
                    let dir = if i % 2 == 1 { 1.0 } else { -1.0 };
                    let a = fi / 5.0 * TAU + t * if work { 1.3 } else { 0.4 } * dir;
                    let d = r * (0.08 + 0.52 * e) * (1.0 + 0.12 * l * (t * 8.0 + fi * 1.3).sin());
                    g.balls.push(ball(
                        a.cos() * d,
                        a.sin() * d,
                        r * (0.6 - 0.16 * e),
                        pc(i + 1),
                    ));
                }
                for i in 0..3 {
                    let fi = i as f32;
                    let a = t * if work { 2.0 } else { 0.7 } + fi * TAU / 3.0;
                    let d = r * (0.22 + 0.2 * e);
                    let lr = r * (0.2 + 0.08 * l * (1.0 + (t * 9.0 + fi).sin()));
                    g.lights
                        .push(ball(a.cos() * d, a.sin() * d * 0.8, lr, pc(i)));
                }
                // A pale tint of the rim's first colour, never white.
                g.ink = mixf(pc(0), [255.0; 3], 0.35);
                g.ink_a = 0.95;
                g.aura = 1.0;
            }
            ChipLook::Halo => {
                let rot = t * if work { 1.8 } else { 0.3 };
                let (rho, rb) = (r * (0.12 + 0.58 * e), r * (0.72 - 0.42 * e));
                for i in 0..9 {
                    let fi = i as f32;
                    let a = rot + fi / 9.0 * TAU;
                    let w = 1.0 + 0.14 * l * (t * 8.9 + fi * 2.4).sin();
                    let rr = rb * (1.0 + 0.12 * l * (t * 6.3 + fi * 1.1).sin());
                    g.balls
                        .push(ball(a.cos() * rho * w, a.sin() * rho * w, rr, pc(i)));
                }
                g.sigma = r * 0.14;
                if e > 0.45 {
                    // The halo opens: a pale glyph over the gap.
                    g.ink = mixf(pc(1), [255.0; 3], 0.3);
                    g.ink_a = 0.95;
                }
            }
            ChipLook::Beads => {
                let (gap, rb) = (r * 0.34 * e, r * (0.84 - 0.42 * e));
                for i in 0..5 {
                    let fi = i as f32;
                    let u = fi - 2.0;
                    let bounce = if work {
                        (t * 6.0 - fi * 0.9).sin() * r * 0.08
                    } else {
                        (t * 9.7 + fi * 1.35).sin() * r * 0.2 * l * (1.0 - u.abs() * 0.15)
                    };
                    let rr = rb * (1.0 + 0.12 * l * (t * 7.3 + fi * 2.0).sin());
                    g.balls.push(ball(u * gap, bounce, rr, pc(i)));
                }
                g.sigma = r * 0.14;
                if listen {
                    g.mic = 0.8 * (1.0 - ease(f64::from(l) * 1.8) as f32);
                }
            }
            ChipLook::Blob | ChipLook::Lava | ChipLook::Pill | ChipLook::Ring => {
                unreachable!("not a gooey look")
            }
        }
        let (mx, my) = mass(&g.balls);
        g.shift(mx, my);
        if b.kind == ChipLook::Obsidian {
            // The dark glass: the same body shrunk, laid on the colour (after the centring, as the page does).
            g.core = g
                .balls
                .iter()
                .map(|d| ball(d.x * 0.9, d.y * 0.9, d.r * 0.8, GLASS))
                .collect();
        }
        g
    }

    /// The body for a frame: the balls, then moved again by the cut body's own centre of mass (taken on a 3 px grid),
    /// since overlapping balls do not weigh as their areas do.
    pub fn of(b: &BlobLook) -> Goo {
        let mut g = Goo::raw(b);
        let reach = g.reach_x() + 2.0 * g.sigma;
        let n = (reach / 3.0).ceil() as i32;
        let (mut sx, mut sy, mut sw) = (0.0f32, 0.0f32, 0.0f32);
        for gy in -n..=n {
            for gx in -n..=n {
                let (x, y) = (gx as f32 * 3.0, gy as f32 * 3.0);
                if cut(field(&g.balls, g.sigma, x, y).0) > 0.5 {
                    sx += x;
                    sy += y;
                    sw += 1.0;
                }
            }
        }
        if sw > 0.0 {
            g.shift(sx / sw, sy / sw);
        }
        g
    }

    fn shift(&mut self, x: f32, y: f32) {
        for d in self.balls.iter_mut().chain(self.core.iter_mut()) {
            d.x -= x;
            d.y -= y;
        }
    }

    /// How far the balls reach from the centre (for the chip's `r` and the painted box).
    pub fn reach_x(&self) -> f32 {
        self.balls
            .iter()
            .map(|d| d.x.abs().max(d.y.abs()) + d.r)
            .fold(0.0, f32::max)
    }

    pub(super) fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
        let r = self.r;
        let p0 = rgb(palette(b.face)[0]);
        let aura_a = if light { 0.55 } else { 0.8 } * self.aura;
        let shadow = Shadow::new(r * 1.3, p0, light);
        let shade = Shade::new(r * 1.05);
        let glint = Glint {
            x: -r * 0.4,
            y: -r * 0.48,
            rx: (r * 0.26).max(4.0),
            ry: (r * 0.1).max(2.0),
            blur: (r * 0.05).max(1.0),
            col: mixf(self.glint, [255.0; 3], 0.45),
            a: 0.5,
        };
        let glyph = glyph_of(b);
        let gs = (r * 0.95).min(42.0);
        let ga = glyph_alpha(b);
        let ms = r * 0.9;
        let reach = self.reach_x() + 2.0 * self.sigma;
        let hx = reach.max(shadow.r) + b.dx.abs() + 2.0;
        let hy = reach.max(shadow.r * 1.12) + 2.0;
        let light_w = 2.0 * self.light_sigma;
        // Each node: what lies under the body (the shadow, then the aura: the cut body blurred again behind itself,
        // half strength at the cut), premultiplied; the shaded body colour premultiplied by the field's alpha; the
        // field's alpha (cut per pixel, so the edge stays sharp).
        let node = |x: f32, y: f32| {
            let x = x - b.dx;
            let mut base = [0.0f32; 4];
            over(&mut base, shadow.col, shadow.alpha(x, y));
            if x.abs() > reach || y.abs() > reach {
                return [base[0], base[1], base[2], base[3], 0.0, 0.0, 0.0, 0.0];
            }
            let (a, c) = field(&self.balls, self.sigma, x, y);
            if a < 0.01 {
                return [base[0], base[1], base[2], base[3], 0.0, 0.0, 0.0, 0.0];
            }
            let mut body = saturate([c[0] / a, c[1] / a, c[2] / a], GOO_SAT);
            if !self.core.is_empty() {
                let (ca, _) = field(&self.core, self.sigma, x, y);
                // Cut on the node grid, so the glass edge takes a few css px (a step read between nodes shows stairs).
                blend(&mut body, GLASS, smooth01((ca - 0.3) / 0.15));
                for l in &self.lights {
                    let d = ((x - l.x).powi(2) + (y - l.y).powi(2)).sqrt();
                    blend(&mut body, l.col, 0.85 * soft(l.r - d, light_w));
                }
            }
            shade.apply(&mut body, x, y);
            over(&mut base, body, aura_a * smooth01(a / 0.75));
            blend(&mut body, glint.col, glint.alpha(x, y));
            [
                base[0],
                base[1],
                base[2],
                base[3],
                body[0] * a,
                body[1] * a,
                body[2] * a,
                a,
            ]
        };
        grid_raster(scale, cap, (hx, hy), node, |v, x, y| {
            let x = x - b.dx;
            let mut out = [v[0], v[1], v[2], v[3]];
            let a = v[7];
            let k = cut(a) * b.fade;
            if k > 0.0 {
                let inv = 1.0 / a;
                over(&mut out, [v[4] * inv, v[5] * inv, v[6] * inv], k);
            }
            if let Some(g) = glyph {
                over(
                    &mut out,
                    self.ink,
                    self.ink_a * ga * b.fade * g.cover(x, y, gs, scale),
                );
            } else if self.mic > 0.0 {
                over(
                    &mut out,
                    [29.0, 6.0, 54.0],
                    self.mic * b.fade * Glyph::Mic.cover(x, y, ms, scale),
                );
            }
            out
        })
    }
}
