//! The dictation chip's other looks beside the swelling blob (the "Dictation look" setting, rule 1690), each painted
//! through [`crate::tape::paint`] into one premultiplied square that the Slint chip shows:
//!
//! - Round 4 (Max's picks, 2026-12-17): Lava (variant 12) and the Living pill (variant 10) of
//!   `docs/mockups/2026-12-17-chip-round4/index.html`, ported from `form.html`'s `drawLava` and `drawPill`
//!   ([`lava`], [`pill`]).
//! - Round 5 (Max's picks, 2026-12-18): Triad (1), Duotone (3), Obsidian (4), Halo (6) and Beads (7), gooey bodies
//!   ported from `docs/mockups/2026-12-17-chip-round5/index.html` ([`goo`]), and the Breathing ring (10) ([`ring`]).
//!
//! Each is one object in deep, saturated colour with no white centre and no hard border: a soft edge, a colour aura
//! hugging it and a tinted under-shadow. Silent they are a 48 px drop; a loud voice swells them to about 140 to 170 px
//! about the SAME centre (rule 1691): the pill stretches into a wide capsule whose skin ripples, the lava's six
//! droplets push apart so the gooey body bulges, the round 5 bodies spread their balls. Gooey bodies are moved so their
//! opaque body's centre of mass stays on the anchor (the round 4 mockup's lava drifted off it). Working is a calm turn
//! with three dots, Done a mint pop with a check, an error ember red with a short shake and a '!', kept unsent a calm
//! drop with a clipboard. The glyphs are dark tinted glass (Obsidian's, and an open Halo's, a pale tint of the body),
//! never white. Reduced motion: still shapes, the level shown by the body's opacity.

use crate::tape::{ease, BlobLevel, BlobLook, ChipFace, ChipLook, Painted};

/// The forms' palette ("pushed past Siri": deeper, more saturated tones that hold on a light page too).
pub const SIRI_F: [[u8; 3]; 6] = [
    [0xa8, 0x55, 0xff],
    [0xff, 0x4f, 0xb8],
    [0x5b, 0x7c, 0xff],
    [0xff, 0x4d, 0x6d],
    [0xff, 0x9a, 0x3d],
    [0xc0, 0x6b, 0xff],
];
/// Done: mint.
pub const MINT: [[u8; 3]; 6] = [
    [0x14, 0xd3, 0x9a],
    [0x19, 0xc3, 0xe6],
    [0x46, 0xe0, 0x7a],
    [0x0f, 0xb5, 0xa8],
    [0x35, 0xe0, 0xc0],
    [0x2a, 0x9d, 0xff],
];
/// An error: ember red.
pub const EMBER: [[u8; 3]; 6] = [
    [0xff, 0x3b, 0x5c],
    [0xff, 0x6a, 0x3d],
    [0xff, 0x2d, 0x87],
    [0xe8, 0x21, 0x3f],
    [0xff, 0x8c, 0x42],
    [0xff, 0x4f, 0x6e],
];
/// The deep violet the shadows are tinted towards (`#1a0630`).
const DEEP: [f32; 3] = [26.0, 6.0, 48.0];
/// The done face runs the mockup's pop this much faster, so the check is whole 400 ms before the leave (it is whole
/// 0.6 s into the mockup's pop; the face holds 920 ms).
pub const DONE_SPEED: f64 = 1.5;
/// The base radius the mockup draws with: `24 + 40 * level` css px (a 48 px drop silent).
pub const R_SILENT: f32 = 24.0;
pub const R_PILL_SWELL: f32 = 40.0;
/// Lava's droplets spread past the base radius, so its swell is smaller for the same 140 px or so across.
pub const R_LAVA_SWELL: f32 = 30.0;
/// The round 5 looks' swell (the page's `sizeR`: `24 + 50 * level`).
pub const R_ROUND5_SWELL: f32 = 50.0;

/// A colour from its hex number.
pub(crate) const fn hex(n: u32) -> [u8; 3] {
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

const PI: f32 = std::f32::consts::PI;
const TAU: f32 = std::f32::consts::TAU;

/// The palette a face wears.
pub fn palette(face: ChipFace) -> [[u8; 3]; 6] {
    match face {
        ChipFace::Done => MINT,
        ChipFace::Error => EMBER,
        _ => SIRI_F,
    }
}

/// The base radius for a look at a size level.
pub fn base_r(kind: ChipLook, lv: f32) -> f32 {
    let swell = match kind {
        ChipLook::Lava => R_LAVA_SWELL,
        ChipLook::Blob | ChipLook::Pill => R_PILL_SWELL,
        ChipLook::Triad
        | ChipLook::Duotone
        | ChipLook::Obsidian
        | ChipLook::Halo
        | ChipLook::Beads
        | ChipLook::Ring => R_ROUND5_SWELL,
    };
    R_SILENT + swell * lv.clamp(0.0, 1.0)
}

/// A form's numbers for one frame (the mockup's `stateLevel`, `shake` and `glyphP`): `now_ms` is the frame clock,
/// `face_ms` how long the face has shown.
pub fn form_look(
    kind: ChipLook,
    face: ChipFace,
    starting: bool,
    level: &BlobLevel,
    now_ms: f64,
    face_ms: f64,
    reduced: bool,
) -> BlobLook {
    let t = if reduced { 0.0 } else { now_ms / 1000.0 };
    let fs = (face_ms / 1000.0).max(0.0);
    let voice = if face == ChipFace::Listening && !starting {
        level.shown()
    } else {
        0.0
    };
    let (mut lv, mut gp, mut dx) = match face {
        ChipFace::Listening => (f64::from(voice), 0.0, 0.0),
        ChipFace::Working => (0.22 + 0.05 * (t * 2.2).sin(), t, 0.0),
        ChipFace::Done => {
            let p = fs * DONE_SPEED;
            (
                0.2 + 0.5 * (-((p - 0.32) / 0.2).powi(2)).exp() + 0.12 * ease(p / 0.5),
                ((p - 0.15) / 0.45).clamp(0.0, 1.0),
                0.0,
            )
        }
        ChipFace::Kept => (0.2, ease((face_ms - 100.0) / 350.0), 0.0),
        ChipFace::Error => (
            0.3 + 0.06 * (fs * 3.0).sin(),
            1.0,
            (fs * 46.0).sin() * (-fs * 4.0).exp() * 6.0,
        ),
        ChipFace::Quiet => (0.15, 0.0, 0.0),
        ChipFace::None => (0.0, 0.0, 0.0),
    };
    let mut fade = 1.0;
    if reduced {
        // Still: one size per face, the glyphs whole, no shake; the level is the body's opacity.
        lv = match face {
            ChipFace::Listening => 0.1,
            ChipFace::Working => 0.22,
            ChipFace::Done => 0.32,
            ChipFace::Kept => 0.2,
            ChipFace::Error => 0.3,
            ChipFace::Quiet => 0.15,
            ChipFace::None => 0.0,
        };
        gp = match face {
            ChipFace::Done | ChipFace::Kept => 1.0,
            ChipFace::Working => 0.3,
            _ => gp,
        };
        dx = 0.0;
        if face == ChipFace::Listening {
            fade = 0.6 + 0.4 * voice;
        }
    }
    let lv = (lv as f32).clamp(0.0, 1.0);
    let mut b = BlobLook {
        palette: palette(face),
        kind,
        face,
        t,
        lv,
        voice,
        gp: gp as f32,
        dx: dx as f32,
        fade,
        v: lv,
        ..BlobLook::default()
    };
    b.glow = b.palette[0];
    b.r = match kind {
        ChipLook::Blob => b.r,
        ChipLook::Pill => Pill::of(&b).hw,
        ChipLook::Lava => Lava::raw(&b).reach_x(),
        ChipLook::Ring => Ring::of(&b).hw,
        ChipLook::Triad
        | ChipLook::Duotone
        | ChipLook::Obsidian
        | ChipLook::Halo
        | ChipLook::Beads => Goo::raw(&b).reach_x(),
    };
    b
}

// ---------------------------------------------------------------------------------------------------------------------
// The shared pieces: blending, soft edges, the glyphs
// ---------------------------------------------------------------------------------------------------------------------

/// A soft step across `v = 0`, `w` wide each side (a blur's edge): 0 at `-w`, 1 at `w`.
#[inline]
fn soft(v: f32, w: f32) -> f32 {
    let s = (0.5 + v / (2.0 * w)).clamp(0.0, 1.0);
    s * s * (3.0 - 2.0 * s)
}

#[inline]
fn smooth01(x: f32) -> f32 {
    let s = x.clamp(0.0, 1.0);
    s * s * (3.0 - 2.0 * s)
}

/// `src` at alpha `a` over the premultiplied `out` (colour 0 to 255, alpha 0 to 1).
#[inline]
fn over(out: &mut [f32; 4], src: [f32; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    for j in 0..3 {
        out[j] = src[j] * a + out[j] * (1.0 - a);
    }
    out[3] = a + out[3] * (1.0 - a);
}

/// An opaque colour `c` under `src` at `a`.
#[inline]
fn blend(c: &mut [f32; 3], src: [f32; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    for j in 0..3 {
        c[j] += (src[j] - c[j]) * a;
    }
}

fn rgb(c: [u8; 3]) -> [f32; 3] {
    [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])]
}

fn mixf(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
    ]
}

/// The tinted under-shadow (the mockup's `underShadow`): a radial pool of deep colour a little below the centre, so
/// the widget lifts off a light page; faint on a dark one.
struct Shadow {
    cy: f32,
    r: f32,
    col: [f32; 3],
    a0: f32,
    a1: f32,
}

impl Shadow {
    fn new(r: f32, p0: [f32; 3], light: bool) -> Shadow {
        Shadow {
            cy: r * 0.12,
            r: r.max(1.0),
            col: mixf(p0, DEEP, 0.7),
            a0: if light { 0.22 } else { 0.5 },
            a1: if light { 0.08 } else { 0.22 },
        }
    }

    fn alpha(&self, x: f32, y: f32) -> f32 {
        let dy = y - self.cy;
        let d2 = x * x + dy * dy;
        if d2 >= self.r * self.r {
            return 0.0;
        }
        let f = d2.sqrt() / self.r;
        if f >= 1.0 {
            0.0
        } else if f < 0.55 {
            self.a0 + (self.a1 - self.a0) * (f / 0.55)
        } else {
            self.a1 * (1.0 - (f - 0.55) / 0.45)
        }
    }
}

/// A soft tinted glint (the mockup's `tintedGlint`): a blurred ellipse turned -0.5 rad, a pale tint of the palette's
/// pink (never white).
struct Glint {
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
    blur: f32,
    col: [f32; 3],
    a: f32,
}

impl Glint {
    fn alpha(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.x, y - self.y);
        let reach = self.rx + 2.0 * self.blur + 1.0;
        if dx.abs() > reach || dy.abs() > reach {
            return 0.0;
        }
        // Into the ellipse's frame (turned back by the 0.5 rad it is drawn at): sin and cos of 0.5.
        let (s, c) = (0.479_425_55f32, 0.877_582_6f32);
        let u = (dx * c - dy * s) / self.rx;
        let v = (dx * s + dy * c) / self.ry;
        let k = (u * u + v * v).sqrt();
        if k > 3.0 {
            return 0.0;
        }
        let g = ((u / self.rx).powi(2) + (v / self.ry).powi(2)).sqrt() / k.max(1e-4);
        let d = (1.0 - k) / g.max(1e-4);
        self.a * soft(d, 2.0 * self.blur)
    }
}

/// The glyphs, dark tinted glass cut into the body (the mockup's `glyph`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Glyph {
    Mic,
    Check(f32),
    Bang,
    Dots(f32),
    Clip,
}

fn seg_d(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let (wx, wy) = (x - a.0, y - a.1);
    let l = vx * vx + vy * vy;
    let h = if l > 0.0 {
        ((wx * vx + wy * vy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((wx - vx * h).powi(2) + (wy - vy * h).powi(2)).sqrt()
}

/// A rounded box's signed distance (negative inside), `c` its centre, `h` its half size, `r` its corner.
fn rbox_d(x: f32, y: f32, c: (f32, f32), h: (f32, f32), r: f32) -> f32 {
    let qx = (x - c.0).abs() - h.0 + r;
    let qy = (y - c.1).abs() - h.1 + r;
    let o = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    o + qx.max(qy).min(0.0) - r
}

impl Glyph {
    /// The glyph's coverage at css (x, y) from its centre, drawn `s` px tall, antialiased at `scale`.
    fn cover(self, x: f32, y: f32, s: f32, scale: f32) -> f32 {
        if x.abs() > 0.75 * s + 4.0 || y.abs() > 0.75 * s + 4.0 {
            return 0.0;
        }
        let px = 1.0 / scale;
        // A stroke `w` wide at distance `d`; a fill at signed distance `d`.
        let stroke = |d: f32, w: f32| ((w / 2.0 - d) / px + 0.5).clamp(0.0, 1.0);
        let fill = |d: f32| (0.5 - d / px).clamp(0.0, 1.0);
        match self {
            Glyph::Mic => {
                let w = (s * 0.11).max(2.2);
                let body = fill(rbox_d(x, y, (0.0, -0.2 * s), (0.2 * s, 0.32 * s), 0.2 * s));
                // The cradle: an arc under the capsule, 0.05 pi to 0.95 pi (canvas angles, y down).
                let (ax, ay) = (x, y + 0.06 * s);
                let ang = ay.atan2(ax);
                let rr = 0.34 * s;
                let d_arc = if (0.05 * PI..=0.95 * PI).contains(&ang) {
                    ((ax * ax + ay * ay).sqrt() - rr).abs()
                } else {
                    let e =
                        |t: f32| ((ax - rr * t.cos()).powi(2) + (ay - rr * t.sin()).powi(2)).sqrt();
                    e(0.05 * PI).min(e(0.95 * PI))
                };
                let stem = seg_d(x, y, (0.0, 0.3 * s), (0.0, 0.46 * s));
                body.max(stroke(d_arc.min(stem), w))
            }
            Glyph::Check(p) => {
                let w = (s * 0.14).max(2.6);
                let q = ease(f64::from(p)) as f32;
                if q <= 0.0 {
                    return 0.0;
                }
                let p0 = (-0.32 * s, 0.02 * s);
                let p1 = (-0.08 * s, 0.26 * s);
                let l1 = (0.24f32 * 0.24 * 2.0).sqrt();
                let l2 = (0.44f32 * 0.44 + 0.5 * 0.5).sqrt();
                let l = (l1 + l2) * q;
                let d = if l <= l1 {
                    let f = l / l1;
                    seg_d(x, y, p0, (p0.0 + 0.24 * s * f, p0.1 + 0.24 * s * f))
                } else {
                    let f = (l - l1) / l2;
                    seg_d(x, y, p0, p1).min(seg_d(
                        x,
                        y,
                        p1,
                        (p1.0 + 0.44 * s * f, p1.1 - 0.5 * s * f),
                    ))
                };
                stroke(d, w)
            }
            Glyph::Bang => {
                let w = (s * 0.14).max(2.6);
                let line = stroke(seg_d(x, y, (0.0, -0.36 * s), (0.0, 0.08 * s)), w);
                let dot = fill((x * x + (y - 0.32 * s).powi(2)).sqrt() - w * 0.62);
                line.max(dot)
            }
            Glyph::Dots(p) => {
                let mut c = 0.0f32;
                for i in 0..3 {
                    let fi = i as f32;
                    let b = (p * 5.0 - fi * 0.9).sin().max(0.0);
                    let cx = (fi - 1.0) * s * 0.3;
                    let cy = -b * s * 0.14;
                    let r = s * 0.085 + b * s * 0.02;
                    c = c.max(fill(((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r));
                }
                c
            }
            Glyph::Clip => {
                let w = (s * 0.1).max(2.0);
                let board = rbox_d(x, y, (0.0, 0.04 * s), (0.3 * s, 0.4 * s), 0.08 * s).abs();
                let tab = fill(rbox_d(
                    x,
                    y,
                    (0.0, -0.36 * s),
                    (0.14 * s, 0.07 * s),
                    0.04 * s,
                ));
                let lines = seg_d(x, y, (-0.15 * s, -0.04 * s), (0.15 * s, -0.04 * s))
                    .min(seg_d(x, y, (-0.15 * s, 0.13 * s), (0.15 * s, 0.13 * s)))
                    .min(seg_d(x, y, (-0.15 * s, 0.3 * s), (0.05 * s, 0.3 * s)));
                tab.max(stroke(board.min(lines), w))
            }
        }
    }
}

/// The glyph a face shows (none while listening: the pill draws its own fading mic).
fn glyph_of(b: &BlobLook) -> Option<Glyph> {
    match b.face {
        ChipFace::Working => Some(Glyph::Dots(b.gp)),
        ChipFace::Done => Some(Glyph::Check(b.gp)),
        ChipFace::Error => Some(Glyph::Bang),
        ChipFace::Kept => Some(Glyph::Clip),
        _ => None,
    }
}

/// The glyph's fade: the clipboard fades in, the others show at once.
fn glyph_alpha(b: &BlobLook) -> f32 {
    if b.face == ChipFace::Kept {
        b.gp
    } else {
        1.0
    }
}

/// Runs `f` over the device pixels of a `2 * cap` css px square whose css box `hx` by `hy` about the centre may
/// hold ink; the rest stays clear. `prep` is worked out once per column (whatever depends on x alone), so `f` keeps
/// to cheap arithmetic. Everything fades out over the last 4 css px before the square's edge, so a wide aura never
/// ends in a cut.
fn raster<C>(
    scale: f32,
    cap: f32,
    (hx, hy): (f32, f32),
    prep: impl Fn(f32) -> C,
    mut f: impl FnMut(&C, f32) -> [f32; 4],
) -> Painted {
    let mut side = (2.0 * cap.max(1.0) * scale).ceil() as u32;
    side += side & 1;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    let half = side as f32 / 2.0;
    let edge = cap - 0.5 / scale;
    let lo = |h: f32| ((half - h * scale).floor().max(0.0)) as u32;
    let hi = |h: f32| ((half + h * scale).ceil().min(side as f32)) as u32;
    let (x0, x1, y0, y1) = (lo(hx), hi(hx), lo(hy), hi(hy));
    let at = |p: u32| (p as f32 + 0.5 - half) / scale;
    // The fade towards the square's edge, per column and per row (the smaller wins).
    let fade = |v: f32| ((edge - v.abs()) / 4.0).clamp(0.0, 1.0);
    let cols: Vec<(C, f32)> = (x0..x1).map(|px| (prep(at(px)), fade(at(px)))).collect();
    let row_len = (side * 4) as usize;
    for py in y0..y1 {
        let y = at(py);
        let wy = fade(y);
        if wy <= 0.0 {
            continue;
        }
        let row = &mut rgba[py as usize * row_len..(py as usize + 1) * row_len];
        for ((col, wx), px) in cols
            .iter()
            .zip(row.as_chunks_mut::<4>().0.iter_mut().skip(x0 as usize))
        {
            let w = wx.min(wy);
            if w <= 0.0 {
                continue;
            }
            let out = f(col, y);
            if out[3] <= 0.0 {
                continue;
            }
            // `as u8` saturates; + 0.5 rounds (cheaper than `round`).
            px[0] = (out[0] * w + 0.5) as u8;
            px[1] = (out[1] * w + 0.5) as u8;
            px[2] = (out[2] * w + 0.5) as u8;
            px[3] = (out[3] * w * 255.0 + 0.5) as u8;
        }
    }
    Painted { side, rgba }
}

/// The node spacing of [`grid_raster`], in css px.
const NODE: f32 = 2.0;

/// Like [`raster`], for the round 5 looks: whatever is smooth (the shadow, the aura, the body's colour) is worked out
/// once per node of a 2 css px grid over the box by `node` (at the node's css x and y), and each pixel reads it
/// between the four nodes round it and hands that to `px` with its own css x and y, which adds what must stay sharp
/// (the body's edge, the glyph).
fn grid_raster(
    scale: f32,
    cap: f32,
    (hx, hy): (f32, f32),
    node: impl Fn(f32, f32) -> [f32; 8],
    mut px: impl FnMut(&[f32; 8], f32, f32) -> [f32; 4],
) -> Painted {
    let nx = (hx / NODE).ceil() as i32 + 1;
    let ny = (hy / NODE).ceil() as i32 + 1;
    let gw = (2 * nx + 1) as usize;
    let gh = (2 * ny + 1) as usize;
    let mut grid = vec![[0.0f32; 8]; gw * gh];
    for gy in -ny..=ny {
        for gx in -nx..=nx {
            grid[(gy + ny) as usize * gw + (gx + nx) as usize] =
                node(gx as f32 * NODE, gy as f32 * NODE);
        }
    }
    let (lx, ly) = ((gw - 1) as f32, (gh - 1) as f32);
    let mut band = vec![[0.0f32; 8]; gw];
    let mut band_y = f32::NAN;
    let mut band_on = false;
    raster(
        scale,
        cap,
        (hx, hy),
        |x| {
            let u = (x / NODE + nx as f32).clamp(0.0, lx - 1e-3);
            let i = u as usize;
            (x, i, u - i as f32)
        },
        |&(x, i, fu), y| {
            if y != band_y {
                band_y = y;
                let v = y / NODE + ny as f32;
                band_on = v >= 0.0 && v < ly;
                if band_on {
                    let j = v as usize;
                    let fv = v - j as f32;
                    let (top, bot) = (
                        &grid[j * gw..(j + 1) * gw],
                        &grid[(j + 1) * gw..(j + 2) * gw],
                    );
                    for ((o, t), d) in band.iter_mut().zip(top).zip(bot) {
                        for q in 0..8 {
                            o[q] = t[q] + (d[q] - t[q]) * fv;
                        }
                    }
                }
            }
            if !band_on {
                return [0.0; 4];
            }
            let (l, r) = (&band[i], &band[i + 1]);
            let v: [f32; 8] = std::array::from_fn(|q| l[q] + (r[q] - l[q]) * fu);
            px(&v, x, y)
        },
    )
}

/// Paints a form for one frame: a square `2 * cap` css px wide at `scale`, premultiplied RGBA8, its centre the chip's.
pub fn paint(look: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    match look.kind {
        ChipLook::Lava => Lava::of(look).paint(look, light, scale, cap),
        ChipLook::Blob | ChipLook::Pill => Pill::of(look).paint(look, light, scale, cap),
        ChipLook::Ring => Ring::of(look).paint(look, light, scale, cap),
        ChipLook::Triad
        | ChipLook::Duotone
        | ChipLook::Obsidian
        | ChipLook::Halo
        | ChipLook::Beads => Goo::of(look).paint(look, light, scale, cap),
    }
}

/// Whether a look's glyph for this frame is dark tinted glass (Obsidian's, and an open Halo's, is a pale tint of the
/// body, the page's choice: dark glass on dark glass would not show).
pub fn glyph_is_dark(b: &BlobLook) -> bool {
    match b.kind {
        ChipLook::Obsidian => false,
        ChipLook::Halo => ease(f64::from(b.lv)) <= 0.45,
        _ => true,
    }
}

/// The two-circle radial shade the gooey bodies wear (the mockups' `shadeAtop` about the anchor at radius `rs`): a lit
/// spot up left, a deep rim.
struct Shade {
    fx: f32,
    fy: f32,
    r0: f32,
    dr: f32,
    ex: f32,
    ey: f32,
    qa: f32,
}

impl Shade {
    fn new(rs: f32) -> Shade {
        let (fx, fy, r0, r1) = (-0.3 * rs, -0.35 * rs, 0.05 * rs, 1.05 * rs);
        let dr = r1 - r0;
        let (ex, ey) = (-fx, -fy);
        Shade {
            fx,
            fy,
            r0,
            dr,
            ex,
            ey,
            qa: ex * ex + ey * ey - dr * dr,
        }
    }

    /// Shades the colour at css (x, y): solve for the circle the point lies on.
    fn apply(&self, body: &mut [f32; 3], x: f32, y: f32) {
        let (qx, qy) = (x - self.fx, y - self.fy);
        let qb = -2.0 * (qx * self.ex + qy * self.ey + self.r0 * self.dr);
        let qc = qx * qx + qy * qy - self.r0 * self.r0;
        let disc = (qb * qb - 4.0 * self.qa * qc).max(0.0).sqrt();
        let st = if self.qa.abs() > 1e-6 {
            (-qb - disc) / (2.0 * self.qa)
        } else {
            -qc / qb.min(-1e-6)
        };
        if st < 0.5 {
            blend(body, [255.0, 230.0, 250.0], 0.1 * (1.0 - 2.0 * st.max(0.0)));
        } else {
            blend(body, [26.0, 4.0, 52.0], 0.42 * (2.0 * st - 1.0).min(1.0));
        }
    }
}

pub mod goo;
mod lava;
mod pill;
pub mod ring;

pub use goo::Goo;
pub use lava::Lava;
pub use pill::Pill;
pub use ring::Ring;

#[cfg(test)]
mod tests;
