//! The round 4 dictation looks (Max's picks, 2026-12-17): Lava (variant 12) and the Living pill (variant 10) of
//! `docs/mockups/2026-12-17-chip-round4/index.html`, ported from `form.html`'s `drawLava` and `drawPill`. They are
//! the "Dictation look" setting's two other choices beside the swelling blob (rule 1690), painted through the same
//! [`crate::tape::paint`] into one premultiplied square that the Slint chip shows.
//!
//! Both are one object in deep, saturated colour with no white centre and no hard border: a soft edge, a colour aura
//! hugging it and a tinted under-shadow. Silent they are a 48 px drop; a loud voice swells them to about 140 px about
//! the SAME centre (rule 1691): the pill stretches into a wide capsule whose skin ripples, the lava's six droplets
//! push apart so the gooey body bulges. Lava's body is a field of seven blurred discs cut at a threshold with a soft
//! edge (the mockup's metaball pass); its discs are moved so their area-weighted centre stays on the anchor (the
//! mockup's body drifted off it). Working is a calm turn with three dots, Done a mint pop with a dark check, an error
//! ember red with a short shake and a dark '!', kept unsent a calm drop with a dark clipboard. The glyphs are dark
//! tinted glass, never white. Reduced motion: still shapes, the level shown by the body's opacity.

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
    let swell = if kind == ChipLook::Lava {
        R_LAVA_SWELL
    } else {
        R_PILL_SWELL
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
        ChipLook::Pill => Pill::of(&b).hw,
        _ => Lava::raw(&b).reach_x(),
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

/// Paints a form for one frame: a square `2 * cap` css px wide at `scale`, premultiplied RGBA8, its centre the chip's.
pub fn paint(look: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    match look.kind {
        ChipLook::Lava => Lava::of(look).paint(look, light, scale, cap),
        _ => Pill::of(look).paint(look, light, scale, cap),
    }
}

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

    fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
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
    fn raw(b: &BlobLook) -> Lava {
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

    fn paint(&self, b: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tape::{self, chip_look, paint as tape_paint};

    const FORMS: [ChipLook; 2] = [ChipLook::Lava, ChipLook::Pill];
    const SCALES: [f32; 8] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];

    fn listening(kind: ChipLook, level: f32, now_ms: f64) -> BlobLook {
        chip_look(
            kind,
            ChipFace::Listening,
            false,
            &BlobLevel::steady(level),
            now_ms,
            0.0,
            false,
        )
    }

    fn face(kind: ChipFace, look: ChipLook, face_ms: f64) -> BlobLook {
        chip_look(
            look,
            kind,
            false,
            &BlobLevel::new(),
            10_000.0 + face_ms,
            face_ms,
            false,
        )
    }

    /// Alpha's bounding box (alpha over `min`), in css px about the centre: (left, top, right, bottom).
    fn bbox(p: &Painted, scale: f32, min: u8) -> (f32, f32, f32, f32) {
        let h = p.side as f32 / 2.0;
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..p.side {
            for x in 0..p.side {
                if p.rgba[((y * p.side + x) * 4 + 3) as usize] > min {
                    x0 = x0.min(x);
                    x1 = x1.max(x + 1);
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
        }
        (
            (x0 as f32 - h) / scale,
            (y0 as f32 - h) / scale,
            (x1 as f32 - h) / scale,
            (y1 as f32 - h) / scale,
        )
    }

    /// The opaque body's centre of mass (alpha over 200), css px from the centre.
    fn centroid(p: &Painted, scale: f32) -> (f32, f32) {
        let h = p.side as f32 / 2.0;
        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for y in 0..p.side {
            for x in 0..p.side {
                if p.rgba[((y * p.side + x) * 4 + 3) as usize] > 200 {
                    sx += f64::from(x as f32 + 0.5 - h);
                    sy += f64::from(y as f32 + 0.5 - h);
                    n += 1.0;
                }
            }
        }
        ((sx / n) as f32 / scale, (sy / n) as f32 / scale)
    }

    /// The body's width across (alpha over 200).
    fn width(p: &Painted, scale: f32) -> f32 {
        let b = bbox(p, scale, 200);
        (b.2 - b.0).max(b.3 - b.1)
    }

    /// The mockup's near-white: alpha over 230 and every channel over 225.
    fn near_white(p: &Painted) -> usize {
        p.rgba
            .chunks(4)
            .filter(|c| {
                c[3] > 230 && {
                    // Un-premultiply.
                    let a = f32::from(c[3]) / 255.0;
                    (0..3).all(|j| f32::from(c[j]) / a > 225.0)
                }
            })
            .count()
    }

    #[test]
    fn the_look_ids_read_back_and_anything_else_is_the_blob() {
        for l in ChipLook::ALL {
            assert_eq!(ChipLook::of_id(l.id()), l);
        }
        assert_eq!(ChipLook::of_id(""), ChipLook::Blob);
        assert_eq!(ChipLook::of_id("LAVA"), ChipLook::Blob);
        assert_eq!(ChipLook::of_id("sun"), ChipLook::Blob);
        assert_eq!(ChipLook::default(), ChipLook::Blob);
        assert_eq!(
            ChipLook::ALL.map(ChipLook::name),
            ["Swelling blob", "Lava", "Living pill"]
        );
        // A form's slot sits high enough in a tab that its square ends on the foot.
        for l in FORMS {
            assert_eq!(l.tab_lift() + tape::SLOT / 2.0, FORM_CAP_CHECK);
            assert!(l.reach() > 80.0);
        }
        assert_eq!(ChipLook::Blob.tab_lift(), 16.0);
        assert_eq!(ChipLook::Blob.reach(), tape::REACH);
    }

    const FORM_CAP_CHECK: f32 = tape::FORM_CAP;

    #[test]
    fn each_form_grows_with_the_level_from_a_48px_drop_to_about_140px() {
        for kind in FORMS {
            let mut last = 0.0;
            let mut widths = Vec::new();
            for k in 0..=10 {
                let lv = k as f32 / 10.0;
                let w = (0..6)
                    .map(|j| {
                        let b = listening(kind, lv, 1000.0 + 517.0 * f64::from(j));
                        width(&tape_paint(&b, false, 1.0, FORM_CAP_CHECK), 1.0)
                    })
                    .sum::<f32>()
                    / 6.0;
                assert!(w >= last - 2.0, "{kind:?} level {lv}: {w} after {last}");
                last = w;
                widths.push(w);
            }
            assert!(
                (40.0..=58.0).contains(&widths[0]),
                "{kind:?} silent: {}",
                widths[0]
            );
            assert!(
                (125.0..=160.0).contains(&widths[10]),
                "{kind:?} loud: {}",
                widths[10]
            );
        }
    }

    #[test]
    fn each_form_keeps_its_centre_on_the_anchor_within_2px() {
        for kind in FORMS {
            for k in 0..=5 {
                let lv = k as f32 / 5.0;
                for j in 0..12 {
                    let b = listening(kind, lv, 333.0 * f64::from(j) + 41.0);
                    let p = tape_paint(&b, false, 1.0, FORM_CAP_CHECK);
                    let (cx, cy) = centroid(&p, 1.0);
                    assert!(
                        cx.abs() <= 2.0 && cy.abs() <= 2.0,
                        "{kind:?} level {lv} frame {j}: centre ({cx}, {cy})"
                    );
                }
            }
        }
    }

    #[test]
    fn no_form_has_a_white_centre() {
        for kind in FORMS {
            for light in [false, true] {
                let mut looks: Vec<BlobLook> = (0..=4)
                    .map(|k| listening(kind, k as f32 / 4.0, 1234.0))
                    .collect();
                for f in [ChipFace::Working, ChipFace::Kept] {
                    looks.push(face(f, kind, 600.0));
                }
                for ms in [0.0, 150.0, 300.0, 500.0, 800.0] {
                    looks.push(face(ChipFace::Done, kind, ms));
                    looks.push(face(ChipFace::Error, kind, ms));
                }
                for b in looks {
                    let p = tape_paint(&b, light, 2.0, FORM_CAP_CHECK);
                    assert_eq!(near_white(&p), 0, "{kind:?} {:?} lv {}", b.face, b.lv);
                }
            }
        }
    }

    #[test]
    fn each_form_has_a_soft_edge_and_is_clear_outside() {
        for kind in FORMS {
            for scale in SCALES {
                let b = listening(kind, 0.6, 900.0);
                let p = tape_paint(&b, false, scale, FORM_CAP_CHECK);
                assert_eq!(p.side % 2, 0);
                // The square's rim is clear all round.
                for i in 0..p.side {
                    for (x, y) in [(i, 0), (i, p.side - 1), (0, i), (p.side - 1, i)] {
                        assert_eq!(
                            p.rgba[((y * p.side + x) * 4 + 3) as usize],
                            0,
                            "{kind:?} scale {scale}: ink at the rim ({x}, {y})"
                        );
                    }
                }
                // Along the middle row, going out from the centre, the alpha falls through the edge in several
                // steps (no hard border): at least 2 css px from 220 down to 40.
                let row = p.side / 2;
                let a = |x: u32| p.rgba[((row * p.side + x) * 4 + 3) as usize];
                let mid = p.side / 2;
                let inner = (mid..p.side).find(|&x| a(x) < 220).unwrap();
                let outer = (inner..p.side).find(|&x| a(x) < 40).unwrap();
                let soft = (outer - inner) as f32 / scale;
                assert!(soft >= 2.0, "{kind:?} scale {scale}: edge {soft} px");
            }
        }
    }

    #[test]
    fn done_is_mint_with_a_dark_check_whole_400ms_before_the_leave() {
        for kind in FORMS {
            let whole_ms = 1000.0 * (0.6 / DONE_SPEED);
            assert!(whole_ms + tape::GLYPH_WHOLE_MS <= tape::LEAVE_MS as f64);
            let b = face(ChipFace::Done, kind, whole_ms);
            assert_eq!(b.gp, 1.0);
            assert_eq!(b.palette, MINT);
            assert!(face(ChipFace::Done, kind, 0.0).gp == 0.0);
            // A dark mark in the middle of a mint body.
            let p = tape_paint(&b, false, 2.0, FORM_CAP_CHECK);
            assert!(dark_in_middle(&p, 2.0, 12.0) > 20, "{kind:?}: no check");
            assert!(minty(&p) > 1000, "{kind:?}: not mint");
            // Before the check draws there is no dark mark.
            let p0 = tape_paint(&face(ChipFace::Done, kind, 0.0), false, 2.0, FORM_CAP_CHECK);
            assert_eq!(dark_in_middle(&p0, 2.0, 12.0), 0, "{kind:?}");
        }
    }

    #[test]
    fn an_error_is_ember_red_with_a_dark_mark_and_a_short_shake() {
        for kind in FORMS {
            let b = face(ChipFace::Error, kind, 900.0);
            assert_eq!(b.palette, EMBER);
            let p = tape_paint(&b, false, 2.0, FORM_CAP_CHECK);
            assert!(dark_in_middle(&p, 2.0, 12.0) > 20, "{kind:?}");
            assert!(reddish(&p) > 1000, "{kind:?}");
            // It shakes at first, then settles.
            let early = (0..20)
                .map(|k| face(ChipFace::Error, kind, f64::from(k) * 16.0).dx.abs())
                .fold(0.0f32, f32::max);
            assert!(early > 1.5 && early <= 6.0, "{early}");
            assert!(face(ChipFace::Error, kind, 1500.0).dx.abs() < 0.05);
        }
    }

    #[test]
    fn working_turns_with_dots_and_kept_fades_its_clipboard_in() {
        for kind in FORMS {
            let a = face(ChipFace::Working, kind, 0.0);
            let b = chip_look(
                kind,
                ChipFace::Working,
                false,
                &BlobLevel::new(),
                10_400.0,
                0.0,
                false,
            );
            assert_ne!(
                tape_paint(&a, false, 1.0, 96.0),
                tape_paint(&b, false, 1.0, 96.0)
            );
            assert!(dark_in_middle(&tape_paint(&a, false, 2.0, 96.0), 2.0, 14.0) > 10);
            assert_eq!(face(ChipFace::Kept, kind, 0.0).gp, 0.0);
            let kept = face(ChipFace::Kept, kind, 900.0);
            assert_eq!(kept.gp, 1.0);
            assert!(dark_in_middle(&tape_paint(&kept, false, 2.0, 96.0), 2.0, 14.0) > 20);
        }
    }

    #[test]
    fn the_living_pill_shows_a_dark_mic_in_silence_that_fades_with_the_voice() {
        let quiet = tape_paint(&listening(ChipLook::Pill, 0.0, 500.0), false, 2.0, 96.0);
        let loud = tape_paint(&listening(ChipLook::Pill, 0.8, 500.0), false, 2.0, 96.0);
        assert!(dark_in_middle(&quiet, 2.0, 10.0) > 20);
        assert_eq!(dark_in_middle(&loud, 2.0, 10.0), 0);
        // Lava has no mic while listening.
        let lava = tape_paint(&listening(ChipLook::Lava, 0.0, 500.0), false, 2.0, 96.0);
        assert_eq!(dark_in_middle(&lava, 2.0, 10.0), 0);
    }

    #[test]
    fn reduced_motion_holds_each_form_still_and_shows_the_level_by_opacity() {
        for kind in FORMS {
            let at = |level: f32, ms: f64| {
                chip_look(
                    kind,
                    ChipFace::Listening,
                    false,
                    &BlobLevel::steady(level),
                    ms,
                    0.0,
                    true,
                )
            };
            let a = at(0.7, 0.0);
            let b = at(0.7, 5555.0);
            assert_eq!(a, b, "still");
            assert_eq!(
                tape_paint(&a, false, 1.5, 96.0),
                tape_paint(&b, false, 1.5, 96.0)
            );
            assert_eq!(at(0.0, 0.0).lv, at(1.0, 0.0).lv, "no swell");
            assert!(at(1.0, 0.0).fade > at(0.0, 0.0).fade);
            let err = chip_look(
                kind,
                ChipFace::Error,
                false,
                &BlobLevel::new(),
                3.0,
                3.0,
                true,
            );
            assert_eq!(err.dx, 0.0, "no shake");
            let done = chip_look(
                kind,
                ChipFace::Done,
                false,
                &BlobLevel::new(),
                0.0,
                0.0,
                true,
            );
            assert_eq!(done.gp, 1.0, "the check whole at once");
        }
    }

    #[test]
    fn the_blob_look_is_unchanged_by_the_forms() {
        let l = BlobLevel::steady(0.5);
        let a = chip_look(
            ChipLook::Blob,
            ChipFace::Listening,
            false,
            &l,
            700.0,
            0.0,
            false,
        );
        let b = tape::blob_look(ChipFace::Listening, false, &l, 700.0, 0.0, false);
        assert_eq!(a, b);
        assert_eq!(a.kind, ChipLook::Blob);
    }

    /// Dark pixels (every channel under 90, alpha over 200) within `r` css px of the centre.
    fn dark_in_middle(p: &Painted, scale: f32, r: f32) -> usize {
        let h = p.side as f32 / 2.0;
        let mut n = 0;
        for y in 0..p.side {
            for x in 0..p.side {
                let (dx, dy) = ((x as f32 + 0.5 - h) / scale, (y as f32 + 0.5 - h) / scale);
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                let o = ((y * p.side + x) * 4) as usize;
                let c = &p.rgba[o..o + 4];
                if c[3] > 200 && c[0] < 90 && c[1] < 90 && c[2] < 90 {
                    n += 1;
                }
            }
        }
        n
    }

    fn minty(p: &Painted) -> usize {
        p.rgba
            .chunks(4)
            .filter(|c| c[3] > 200 && c[1] > c[0].saturating_add(40))
            .count()
    }

    fn reddish(p: &Painted) -> usize {
        p.rgba
            .chunks(4)
            .filter(|c| c[3] > 200 && c[0] > c[1].saturating_add(60))
            .count()
    }

    /// Paint cost at the largest size and scale 2.0, in ms per frame. Run in release:
    /// `cargo test -p flare-dictation --release --lib form::tests::paint_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a timing, run by hand in release"]
    fn paint_cost() {
        for kind in [ChipLook::Blob, ChipLook::Lava, ChipLook::Pill] {
            let cap = if kind.is_form() { tape::FORM_CAP } else { 30.0 };
            let mut worst = 0.0f64;
            for lv in [0.0f32, 0.5, 1.0] {
                let n = 200;
                let start = std::time::Instant::now();
                for k in 0..n {
                    let b = listening(kind, lv, 16.0 * f64::from(k));
                    std::hint::black_box(tape_paint(&b, true, 2.0, cap));
                }
                let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
                println!("{kind:?} level {lv}: {ms:.3} ms per frame at scale 2.0");
                worst = worst.max(ms);
            }
            println!("{kind:?} worst: {worst:.3} ms");
        }
    }

    /// Writes the previews beside the mockup: each look silent, talking, loud and in every state, over the mockup's
    /// dark and light grounds, at scale 2.0. Run by hand:
    /// `cargo test -p flare-dictation --lib form::tests::write_previews -- --ignored`.
    #[test]
    #[ignore = "writes PNGs into docs/, run by hand"]
    fn write_previews() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/mockups/2026-12-17-chip-round4/rust-previews");
        std::fs::create_dir_all(&dir).unwrap();
        let scale = 2.0f32;
        type Shot = Box<dyn Fn(ChipLook) -> BlobLook>;
        let shots: Vec<(&str, Shot)> = vec![
            ("silent", Box::new(|k| listening(k, 0.03, 2000.0))),
            ("talking", Box::new(|k| listening(k, 0.45, 2000.0))),
            ("loud", Box::new(|k| listening(k, 0.95, 2000.0))),
            ("working", Box::new(|k| face(ChipFace::Working, k, 0.0))),
            ("done", Box::new(|k| face(ChipFace::Done, k, 600.0))),
            ("error", Box::new(|k| face(ChipFace::Error, k, 900.0))),
            ("kept", Box::new(|k| face(ChipFace::Kept, k, 900.0))),
        ];
        for kind in [ChipLook::Blob, ChipLook::Lava, ChipLook::Pill] {
            let cap = if kind.is_form() { tape::FORM_CAP } else { 30.0 };
            let tile = (2.0 * tape::FORM_CAP * scale) as u32;
            let (w, h) = (tile * shots.len() as u32, tile * 2);
            let mut sheet = vec![0u8; (w * h * 4) as usize];
            for (i, (name, make)) in shots.iter().enumerate() {
                for (row, (light, ground)) in
                    [(false, [0x0cu8, 0x0c, 0x0e]), (true, [0xf6, 0xf5, 0xf1])]
                        .iter()
                        .enumerate()
                {
                    let b = if kind == ChipLook::Blob {
                        // The blob's own scenes.
                        let f = make(ChipLook::Lava);
                        chip_look(
                            ChipLook::Blob,
                            f.face,
                            false,
                            &BlobLevel::steady(f.voice),
                            10_000.0,
                            600.0,
                            false,
                        )
                    } else {
                        make(kind)
                    };
                    let p = tape_paint(&b, *light, scale, cap);
                    let mut img = vec![0u8; (tile * tile * 4) as usize];
                    let off = (tile - p.side) / 2;
                    for y in 0..tile {
                        for x in 0..tile {
                            let o = ((y * tile + x) * 4) as usize;
                            let (mut c, mut a) = ([0.0f32; 3], 0.0f32);
                            if x >= off && y >= off && x - off < p.side && y - off < p.side {
                                let q = (((y - off) * p.side + (x - off)) * 4) as usize;
                                a = f32::from(p.rgba[q + 3]) / 255.0;
                                c = [
                                    f32::from(p.rgba[q]),
                                    f32::from(p.rgba[q + 1]),
                                    f32::from(p.rgba[q + 2]),
                                ];
                            }
                            for j in 0..3 {
                                img[o + j] =
                                    (c[j] + f32::from(ground[j]) * (1.0 - a)).round() as u8;
                            }
                            img[o + 3] = 255;
                            let so =
                                (((row as u32 * tile + y) * w + i as u32 * tile + x) * 4) as usize;
                            sheet[so..so + 4].copy_from_slice(&img[o..o + 4]);
                        }
                    }
                    let ground_name = if *light { "light" } else { "dark" };
                    save(
                        &dir.join(format!("{}-{name}-{ground_name}.png", kind.id())),
                        &img,
                        tile,
                        tile,
                    );
                }
            }
            save(&dir.join(format!("{}-sheet.png", kind.id())), &sheet, w, h);
        }
    }

    fn save(path: &std::path::Path, rgba: &[u8], w: u32, h: u32) {
        let file = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    }
}
