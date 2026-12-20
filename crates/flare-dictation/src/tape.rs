//! The dictation chip's pure state: the swelling blob (Max's pick, 2026-12-16, variant 1 of
//! `docs/mockups/2026-12-16-chip-siri-2/index.html`), the face numbers the Slint chip reads, and how long an end face
//! holds before it leaves. No clock of its own: every call is handed the time, so the tests step it without waiting.
//!
//! The blob is one gradient circle in the browser's Siri palette, nothing else (one indicator: no bars, no dots).
//! Silent it is a 25 px pebble that breathes (`sin(2 pi t / 3.4)`, 0.9 px of radius); every word swells it towards
//! 46 px and brightens it, then it sinks back slowly. The level runs through the browser's filter: fast attack (22 per
//! second), slow release (9 per second). It spins slowly in silence and faster while you talk. Working is a calm slow
//! spin; done is a bloom, then a white check on a dark disc; an error drains the palette to red, then a struck
//! microphone draws on a dark disc. Reduced motion: a steady blob, the level shown by brightness only.
//!
//! Source: the mockup's `faceState`, `stepLevels` and `VARIANTS[0].draw` (2026-12-16).
//!
//! The chip wears one of three looks (the "Dictation look" setting, rule 1690): the swelling blob (the default), Lava
//! or the Living pill (Max's picks of round 4, 2026-12-17, variants 12 and 10 of
//! `docs/mockups/2026-12-17-chip-round4/index.html`). The two newer looks are painted by [`crate::form`] through the
//! same [`paint`]; [`chip_look`] picks the look's numbers for a face.

/// The Siri palette, fixed (not theme tokens: rule 1393 is amended for the blob).
pub const SIRI: [[u8; 3]; 6] = [
    [0xbc, 0x82, 0xf3],
    [0xf5, 0xb9, 0xea],
    [0x8d, 0x9f, 0xff],
    [0xff, 0x67, 0x78],
    [0xff, 0xba, 0x71],
    [0xc6, 0x86, 0xff],
];
/// The red an error drains the palette to.
pub const SIRI_RED: [u8; 3] = [0xff, 0x3b, 0x3b];
/// The level filter: `shown += (level - shown) * (1 - exp(-dt * k))`, k 22 rising and 9 falling (dt in seconds,
/// at most 0.1).
pub const ATTACK: f64 = 22.0;
pub const RELEASE: f64 = 9.0;
/// One breath, in seconds.
pub const BREATH_S: f64 = 3.4;
/// The radius in css px: `12.5 + 10.5 * v + 0.9 * breath`.
pub const R_REST: f32 = 12.5;
pub const R_SWELL: f32 = 10.5;
pub const R_BREATH: f32 = 0.9;
/// The smallest and largest radius the blob can take.
pub const R_MIN: f32 = R_REST - R_BREATH;
pub const R_MAX: f32 = R_REST + R_SWELL + R_BREATH;
/// Reduced motion: one steady radius (a 26 px blob).
pub const R_STILL: f32 = 13.0;
/// The glow reaches this many radii from the centre (capped by the room below the centre, `tape_chip.slint`).
pub const GLOW: f32 = 1.9;
/// The chip's slot in css px: a fixed 28 px square whose centre is the blob's centre and whose bottom edge is the
/// anchor (rule 1395). It never changes with the face or the level.
pub const SLOT: f32 = 28.0;
/// How far above the slot's bottom the largest blob reaches (14 + 24): a toast sits 8 px above it.
pub const REACH: f32 = 38.0;
/// The frame clock's period, and with reduced motion (the level is sampled for the brightness only).
pub const FRAME_MS: u64 = 16;
pub const REDUCED_MS: f64 = 390.0;
/// The done face's bloom and check, and the error's drain, mic and strike, run on the mockup's curves, scaled to
/// these cycles so the glyph is whole well inside the holds (the mockup loops them over 2.8 s and 3.2 s; the real done
/// face holds 920 ms and the error 1600 ms).
pub const DONE_CYCLE_MS: f64 = 1400.0;
pub const ERROR_CYCLE_MS: f64 = 2000.0;
/// The glyph shows whole at least this long before the leave (the check by 504 ms of 920, the strike by 1160 of
/// 1600).
pub const GLYPH_WHOLE_MS: f64 = 400.0;
/// An end face holds this long, then the chip leaves.
pub const LEAVE_MS: u64 = 920;
/// The error face holds longer (proposed in the spec, not in the mockup).
pub const ERROR_LEAVE_MS: u64 = 1600;
/// The leave itself (330 ms ease-in); then the chip is out of the tree.
pub const GONE_MS: u64 = 330;
/// Reduced motion: the leave is a cut this long after the end face began (the mockup's `X0 + X - 0.05`).
pub const REDUCED_CUT_MS: u64 = 1200;

const TAU: f64 = std::f64::consts::TAU;

/// The chip's look, as the "Dictation look" setting stores it (`flare.dictation.look`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChipLook {
    /// The swelling blob (Max's pick of 2026-12-16): the default.
    #[default]
    Blob,
    /// Six coloured droplets that melt into one gooey body (round 4, variant 12).
    Lava,
    /// A drop of flowing rainbow that stretches into a wide pill (round 4, variant 10).
    Pill,
    /// Three big drops of molten pink, violet and orange fused into one body (round 5, variant 1).
    Triad,
    /// Hot pink and electric blue droplets melting into violet (round 5, variant 3).
    Duotone,
    /// Dark glass lava with a vivid rim and glowing colour inside (round 5, variant 4).
    Obsidian,
    /// Nine droplets that spread into a gooey halo (round 5, variant 6).
    Halo,
    /// A pill of five fused drops that bounce with the voice (round 5, variant 7).
    Beads,
    /// A breathing ring of turning colour that closes into a wide pill (round 5, variant 10).
    Ring,
}

/// The room below (and around) the centre of a Lava or Living pill chip, in css px: the painted square is twice
/// this, so the loudest body (about 150 px across) and its aura fit about one fixed centre.
pub const FORM_CAP: f32 = 96.0;
/// How far above the slot's bottom the largest Lava or Living pill body reaches: a toast sits 8 px above it.
pub const FORM_REACH: f32 = 90.0;

impl ChipLook {
    /// The looks, in the setting's order.
    pub const ALL: [ChipLook; 9] = [
        ChipLook::Blob,
        ChipLook::Lava,
        ChipLook::Pill,
        ChipLook::Triad,
        ChipLook::Duotone,
        ChipLook::Obsidian,
        ChipLook::Halo,
        ChipLook::Beads,
        ChipLook::Ring,
    ];

    /// The stored value.
    pub fn id(self) -> &'static str {
        match self {
            ChipLook::Blob => "blob",
            ChipLook::Lava => "lava",
            ChipLook::Pill => "pill",
            ChipLook::Triad => "triad",
            ChipLook::Duotone => "duotone",
            ChipLook::Obsidian => "obsidian",
            ChipLook::Halo => "halo",
            ChipLook::Beads => "beads",
            ChipLook::Ring => "ring",
        }
    }

    /// The setting's words for it.
    pub fn name(self) -> &'static str {
        match self {
            ChipLook::Blob => "Swelling blob",
            ChipLook::Lava => "Lava",
            ChipLook::Pill => "Living pill",
            ChipLook::Triad => "Triad",
            ChipLook::Duotone => "Duotone",
            ChipLook::Obsidian => "Obsidian",
            ChipLook::Halo => "Halo",
            ChipLook::Beads => "Beads",
            ChipLook::Ring => "Breathing ring",
        }
    }

    /// The look a stored value names; anything else (missing, damaged, an older build's) is the blob.
    pub fn of_id(id: &str) -> ChipLook {
        ChipLook::ALL
            .into_iter()
            .find(|l| l.id() == id)
            .unwrap_or_default()
    }

    /// Every look but the blob: the forms, painted by [`crate::form`].
    pub fn is_form(self) -> bool {
        self != ChipLook::Blob
    }

    /// The room about a form's centre, in css px: its painted square (and its widget window) is twice this, so the
    /// loudest body, its aura and its under-shadow fit about one fixed centre (round 5's shadow, `1.3 R` a little
    /// below the centre, reaches about 107 px: `form::tests::measure`). The blob's is 30 (its slot's 16 px lift and
    /// half the slot).
    pub fn cap(self) -> f32 {
        match self {
            ChipLook::Blob => 16.0 + SLOT / 2.0,
            ChipLook::Lava | ChipLook::Pill => FORM_CAP,
            ChipLook::Triad => 112.0,
            ChipLook::Duotone => 112.0,
            ChipLook::Obsidian => 112.0,
            ChipLook::Halo => 112.0,
            ChipLook::Beads => 112.0,
            ChipLook::Ring => 112.0,
        }
    }

    /// A form's room about its centre on a flat surface (no alpha, so no aura or shadow): its loudest body fits (the
    /// opaque body's half extent from `form::tests::measure`, and about 6 px).
    pub fn flat_cap(self) -> f32 {
        match self {
            ChipLook::Blob => 16.0 + SLOT / 2.0,
            ChipLook::Lava | ChipLook::Pill => 80.0,
            ChipLook::Triad => 90.0,
            ChipLook::Duotone => 88.0,
            ChipLook::Obsidian => 92.0,
            ChipLook::Halo => 92.0,
            ChipLook::Beads => 94.0,
            ChipLook::Ring => 82.0,
        }
    }

    /// The in-tab slot's bottom edge above the terminal area's foot: 16 px for the blob; for a form, high enough that
    /// the painted square ([`ChipLook::cap`] below the centre) ends on the foot.
    pub fn tab_lift(self) -> f32 {
        self.cap() - SLOT / 2.0
    }

    /// How far above the slot's bottom the largest body reaches (the toast sits 8 px above it): the loudest opaque
    /// body's top (`form::tests::measure`), half the slot and about 3 px.
    pub fn reach(self) -> f32 {
        match self {
            ChipLook::Blob => REACH,
            ChipLook::Lava | ChipLook::Pill => FORM_REACH,
            ChipLook::Triad => 100.0,
            ChipLook::Duotone => 96.0,
            ChipLook::Obsidian => 102.0,
            ChipLook::Halo => 102.0,
            ChipLook::Beads => 68.0,
            ChipLook::Ring => 64.0,
        }
    }
}

/// The smoothed level and how much of it has been heard (the spin's fuel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlobLevel {
    shown: f32,
    /// The level integrated over time, in level-seconds.
    acc: f64,
    /// The last frame's time (`None`: no frame yet).
    last_ms: Option<f64>,
}

impl BlobLevel {
    pub fn new() -> Self {
        Self::default()
    }

    /// One frame: the level filter (fast attack, slow release) and the heard total.
    pub fn frame(&mut self, level: f32, now_ms: f64) {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dt = self
            .last_ms
            .map_or(0.0, |at| ((now_ms - at) / 1000.0).clamp(0.0, 0.1));
        self.last_ms = Some(now_ms);
        let k = if level > self.shown { ATTACK } else { RELEASE };
        let step = (f64::from(level - self.shown) * (1.0 - (-dt * k).exp())) as f32;
        self.shown = (self.shown + step).clamp(0.0, 1.0);
        self.acc += f64::from(self.shown) * dt;
    }

    /// A level held steady (the scenes and a face set at once): no filter, nothing heard yet.
    pub fn steady(level: f32) -> Self {
        BlobLevel {
            shown: if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                0.0
            },
            ..Self::default()
        }
    }

    /// The smoothed level now, 0 to 1.
    pub fn shown(&self) -> f32 {
        self.shown
    }

    /// The level heard so far, in level-seconds.
    pub fn acc(&self) -> f64 {
        self.acc
    }

    /// Back to silence, for the next recording.
    pub fn clear(&mut self) {
        *self = BlobLevel::new();
    }
}

/// What the Slint chip draws for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlobLook {
    /// The radius in css px.
    pub r: f32,
    /// The brightness: the level, or the face's own (0 to 1).
    pub v: f32,
    /// The gradient's turn, in radians (wrapped every 20 pi, where every spot's own turn is whole).
    pub spin: f32,
    /// The done face's bloom flash, 0 to 1.
    pub fl: f32,
    /// The error's drain to red, 0 to 1.
    pub rd: f32,
    /// The check's stroke drawn, 0 to 1.
    pub check: f32,
    /// The clipboard's or the microphone's fade, 0 to 1.
    pub mark: f32,
    /// The microphone's strike drawn, 0 to 1.
    pub strike: f32,
    /// The dark disc behind a glyph, 0 to 1.
    pub disc: f32,
    /// The palette, drained towards red by `rd`.
    pub palette: [[u8; 3]; 6],
    /// The glow's colour: the palette entry the spin is on.
    pub glow: [u8; 3],
    /// The look it is painted in; the fields below are the forms' own (Lava and the Living pill).
    pub kind: ChipLook,
    /// The face, for the forms' palette and glyph.
    pub face: ChipFace,
    /// The forms' clock, in seconds (frozen at 0 with reduced motion).
    pub t: f64,
    /// The forms' size level, 0 to 1: the voice while listening, the face's own swell otherwise (the mockup's
    /// `stateLevel`).
    pub lv: f32,
    /// The voice level while listening (the pill's mic fades as it rises), 0 to 1.
    pub voice: f32,
    /// The glyph's progress: the check's stroke, the clipboard's fade, the working dots' phase (seconds).
    pub gp: f32,
    /// The error's shake, in css px across.
    pub dx: f32,
    /// The body's opacity, 0 to 1 (below 1 only with reduced motion, where it carries the level).
    pub fade: f32,
}

/// The chip for a face in a `look`: the blob's numbers ([`blob_look`]) or a form's ([`crate::form::form_look`]).
pub fn chip_look(
    look: ChipLook,
    face: ChipFace,
    starting: bool,
    level: &BlobLevel,
    now_ms: f64,
    face_ms: f64,
    reduced: bool,
) -> BlobLook {
    match look {
        ChipLook::Blob => blob_look(face, starting, level, now_ms, face_ms, reduced),
        _ => crate::form::form_look(look, face, starting, level, now_ms, face_ms, reduced),
    }
}

/// The blob for a face: `now_ms` is the frame clock (breath and spin), `face_ms` how long the face has shown.
pub fn blob_look(
    face: ChipFace,
    starting: bool,
    level: &BlobLevel,
    now_ms: f64,
    face_ms: f64,
    reduced: bool,
) -> BlobLook {
    let t = now_ms / 1000.0;
    let fs = (face_ms / 1000.0).max(0.0);
    let mut b = BlobLook {
        palette: SIRI,
        ..BlobLook::default()
    };
    // v and spin (f64 radians) per face; the glyphs as they draw.
    let (v, spin) = match face {
        ChipFace::Listening if starting => (0.0, 0.45 * t),
        ChipFace::Listening => (f64::from(level.shown()), 0.45 * t + 2.8 * level.acc()),
        ChipFace::Working => (0.1 + 0.06 * (t * 1.6).sin(), 0.32 * t),
        ChipFace::Done => {
            let p = face_ms.max(0.0) / DONE_CYCLE_MS;
            let fl = if p < 0.1 {
                ease(p / 0.1)
            } else if p < 0.38 {
                1.0 - ease((p - 0.1) / 0.28)
            } else {
                0.0
            };
            b.fl = fl as f32;
            b.check = ((p - 0.16) / 0.2).clamp(0.0, 1.0) as f32;
            b.disc = (b.check * 3.0).min(1.0);
            (0.12 + 0.88 * fl, 0.32 * t + 0.6 * fl)
        }
        ChipFace::Kept => {
            b.mark = ease((face_ms - 100.0) / 350.0) as f32;
            b.disc = b.mark;
            (0.12, 0.32 * t)
        }
        ChipFace::Error => {
            let p = face_ms.max(0.0) / ERROR_CYCLE_MS;
            let rd = if p < 0.12 {
                0.0
            } else if p < 0.46 {
                ease((p - 0.12) / 0.34)
            } else {
                1.0
            };
            b.rd = rd as f32;
            b.mark = ((p - 0.3) / 0.16).clamp(0.0, 1.0) as f32;
            b.strike = ((p - 0.4) / 0.18).clamp(0.0, 1.0) as f32;
            b.disc = b.mark;
            // The turn slows as it drains, from where it was when the face began (no jump).
            (
                0.3 * (1.0 - rd),
                0.32 * (t - fs) + 0.32 * fs * (1.0 - 0.9 * rd),
            )
        }
        ChipFace::Quiet => (0.12, 0.32 * t),
        ChipFace::None => (0.0, 0.0),
    };
    let breath = (t * TAU / BREATH_S).sin();
    if reduced {
        // A steady blob: no swell, no breath, no turn; the glyphs whole at once.
        b.r = R_STILL;
        b.spin = 0.0;
        b.fl = 0.0;
        b.v = match face {
            ChipFace::Listening | ChipFace::Working => v as f32,
            _ => 0.12,
        };
        match face {
            ChipFace::Done => {
                b.check = 1.0;
                b.disc = 1.0;
            }
            ChipFace::Kept => {
                b.mark = 1.0;
                b.disc = 1.0;
            }
            ChipFace::Error => {
                b.rd = 1.0;
                b.mark = 1.0;
                b.strike = 1.0;
                b.disc = 1.0;
            }
            _ => {}
        }
    } else {
        b.v = v.clamp(0.0, 1.0) as f32;
        b.r = (R_REST + R_SWELL * b.v + R_BREATH * breath as f32).clamp(R_MIN, R_MAX);
        b.spin = spin.rem_euclid(10.0 * TAU) as f32;
    }
    if b.rd > 0.0 {
        for c in b.palette.iter_mut() {
            *c = mix(*c, SIRI_RED, b.rd);
        }
    }
    b.glow = b.palette[(b.spin.floor() as i64).rem_euclid(6) as usize];
    b
}

/// The blob painted for one frame: a square of `side` device pixels (`side / scale` css px), premultiplied RGBA8, with
/// the blob's centre in its middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Painted {
    pub side: u32,
    pub rgba: Vec<u8>,
}

/// Paints the blob as the mockup's canvas does (`VARIANTS[0].draw`): the glow, the light ground's shadow, the body (the
/// gradient along the turn, two wandering spots, the white core and the gloss, all cut by the circle with a soft
/// one-pixel edge) and the light ground's hairline. Slint's software renderer (the fallback and the tests) cannot
/// round a gradient or clip to a circle, so the chip shows this image instead of building the blob from Slint
/// gradients. `cap` is the room below the centre in css px: the square is `2 * cap` wide and the glow stops there.
pub fn paint(look: &BlobLook, light: bool, scale: f32, cap: f32) -> Painted {
    if look.kind.is_form() {
        return crate::form::paint(look, light, scale, cap);
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut side = (2.0 * cap.max(1.0) * scale).ceil() as u32;
    side += side & 1;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    let r = look.r.max(0.5);
    let half = side as f32 / 2.0;
    let spin = look.spin;
    let (ca, sa) = (spin.cos(), spin.sin());
    let p = look
        .palette
        .map(|c| [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])]);
    let glow = [
        f32::from(look.glow[0]),
        f32::from(look.glow[1]),
        f32::from(look.glow[2]),
    ];
    // The glow ends half a device pixel inside the square, so its last row is clear.
    let gr = (r * GLOW).min(cap - 0.5 / scale);
    let ga = 0.16 + 0.36 * look.v;
    let s1 = ((spin * 1.7).cos() * r * 0.45, (spin * 1.3).sin() * r * 0.45);
    let s2 = (
        (2.0 - spin * 1.2).cos() * r * 0.5,
        (2.0 - spin * 1.5).sin() * r * 0.5,
    );
    let core = 0.08 + 0.3 * look.v + 0.4 * look.fl;
    let gloss = (-0.3 * r, -0.45 * r, 0.75 * r);
    let stops = [p[0], p[2], p[3], p[4], p[5]];
    for py in 0..side {
        for px in 0..side {
            let x = (px as f32 + 0.5 - half) / scale;
            let y = (py as f32 + 0.5 - half) / scale;
            let d = (x * x + y * y).sqrt();
            // Premultiplied colour, 0 to 255, and alpha 0 to 1.
            let mut out = [0.0f32; 4];
            over(&mut out, glow, ga * spot_alpha(d / gr));
            if light {
                let ds = (x * x + (y - 1.5) * (y - 1.5)).sqrt();
                over(
                    &mut out,
                    [30.0, 15.0, 40.0],
                    0.3 * 0.5 * erfc((ds - r) / (3.0 * std::f32::consts::SQRT_2)),
                );
            }
            let cov = ((r - d) * scale + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let t = ((x * ca + y * sa) / r * 0.5 + 0.5).clamp(0.0, 1.0) * 4.0;
                let i = (t.floor() as usize).min(3);
                let k = t - i as f32;
                let mut c = [0.0f32; 3];
                for (j, v) in c.iter_mut().enumerate() {
                    *v = stops[i][j] + (stops[i + 1][j] - stops[i][j]) * k;
                }
                let e1 = ((x - s1.0).powi(2) + (y - s1.1).powi(2)).sqrt() / (0.9 * r);
                blend(&mut c, p[1], 0.8 * spot_alpha(e1));
                let e2 = ((x - s2.0).powi(2) + (y - s2.1).powi(2)).sqrt() / (0.8 * r);
                blend(&mut c, p[5], 0.7 * spot_alpha(e2));
                blend(&mut c, [255.0; 3], core * spot_alpha(d / r));
                let eg = ((x - gloss.0).powi(2) + (y - gloss.1).powi(2)).sqrt() / gloss.2;
                blend(&mut c, [255.0; 3], 0.38 * (1.0 - eg).clamp(0.0, 1.0));
                over(&mut out, c, cov);
            }
            if light {
                let ring = ((0.5 - (d - (r + 0.3)).abs()) * scale + 0.5).clamp(0.0, 1.0);
                over(&mut out, [30.0, 18.0, 45.0], 0.3 * ring);
            }
            let o = ((py * side + px) * 4) as usize;
            for j in 0..3 {
                rgba[o + j] = out[j].round().clamp(0.0, 255.0) as u8;
            }
            rgba[o + 3] = (out[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Painted { side, rgba }
}

/// The canvas spot's alpha at `f` radii out: 1 in the centre, 0.55 half way, 0 at the rim and beyond.
fn spot_alpha(f: f32) -> f32 {
    if f < 0.5 {
        1.0 - 0.45 * (f / 0.5)
    } else if f < 1.0 {
        0.55 * (1.0 - (f - 0.5) / 0.5)
    } else {
        0.0
    }
}

/// An opaque colour `c` under `src` at `a` (source over, straight).
fn blend(c: &mut [f32; 3], src: [f32; 3], a: f32) {
    let a = a.clamp(0.0, 1.0);
    for j in 0..3 {
        c[j] += (src[j] - c[j]) * a;
    }
}

/// `src` at alpha `a` over the premultiplied `out`.
fn over(out: &mut [f32; 4], src: [f32; 3], a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    for j in 0..3 {
        out[j] = src[j] * a + out[j] * (1.0 - a);
    }
    out[3] = a + out[3] * (1.0 - a);
}

/// The complementary error function (Abramowitz and Stegun 7.1.26, good to 1.5e-7): the canvas shadow's blur edge.
fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let y = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152_1 + t * 1.061_405_4))))
        * (-z * z).exp();
    if x >= 0.0 {
        y
    } else {
        2.0 - y
    }
}

/// The mockup's ease: cubic out, clamped.
pub(crate) fn ease(x: f64) -> f64 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

/// `a` towards `b` by `k` (the mockup's `mix`, rounded per channel).
fn mix(a: [u8; 3], b: [u8; 3], k: f32) -> [u8; 3] {
    let k = k.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    [ch(a[0], b[0]), ch(a[1], b[1]), ch(a[2], b[2])]
}

/// How a recording ended, as the chip shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndKind {
    /// Sent or pasted: the check.
    Done,
    /// Unsent and copied: the clipboard.
    Kept,
    /// Something went wrong: the struck microphone.
    Error,
    /// Cancelled, or nothing heard: no glyph, the chip just leaves.
    Quiet,
}

/// The number Slint reads for the chip's face (kept stable for the probes: `dict.pill` face 1 and 2 keep their
/// meaning).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChipFace {
    #[default]
    None,
    Listening,
    /// Transcribing, or sending from the widget.
    Working,
    Done,
    Kept,
    Error,
    Quiet,
}

impl ChipFace {
    /// 0 none, 1 listening, 2 transcribing or sending, 3 done, 4 kept, 5 error, 6 quiet end.
    pub fn number(self) -> i32 {
        match self {
            ChipFace::None => 0,
            ChipFace::Listening => 1,
            ChipFace::Working => 2,
            ChipFace::Done => 3,
            ChipFace::Kept => 4,
            ChipFace::Error => 5,
            ChipFace::Quiet => 6,
        }
    }

    pub fn of_end(kind: EndKind) -> ChipFace {
        match kind {
            EndKind::Done => ChipFace::Done,
            EndKind::Kept => ChipFace::Kept,
            EndKind::Error => ChipFace::Error,
            EndKind::Quiet => ChipFace::Quiet,
        }
    }
}

/// An end face and when it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipEnd {
    pub kind: EndKind,
    pub began_ms: u64,
}

/// How long an end face holds before the chip leaves: 920 ms, 1600 ms for an error, none for a quiet end (it just
/// leaves). Reduced motion: the face is cut at 1200 ms (an error keeps its 1600 ms), a quiet end at once.
pub fn hold_ms(kind: EndKind, reduced: bool) -> u64 {
    match (kind, reduced) {
        (EndKind::Quiet, _) => 0,
        (EndKind::Error, _) => ERROR_LEAVE_MS,
        (_, false) => LEAVE_MS,
        (_, true) => REDUCED_CUT_MS,
    }
}

/// How long the leave takes: 330 ms, or a cut with reduced motion.
pub fn leave_ms(reduced: bool) -> u64 {
    if reduced {
        0
    } else {
        GONE_MS
    }
}

/// The note words the widget's service says, read for the chip's end face. The service's notes are a closed set of
/// constants: a note that ends with ", copied" (or the plain "Not sent", or "that tab has closed") kept the words; "Typed into ..." and
/// "Sent to ..." delivered them; "Cancelled", "Heard nothing" and other quiet notes just leave; any other warning
/// is an error.
pub fn end_of_note(message: &str, warn: bool) -> EndKind {
    if message.ends_with(", copied")
        || message.ends_with(". Copied.")
        || message.ends_with("Words copied.")
        || message == "Not sent"
        || message.ends_with("that tab has closed")
    {
        EndKind::Kept
    } else if message.starts_with("Typed into ") || message.starts_with("Sent to ") {
        EndKind::Done
    } else if warn {
        EndKind::Error
    } else {
        EndKind::Quiet
    }
}

/// The toast a widget note puts above the chip, if any (section 4's table): delivered notes and "Cancelled" say
/// nothing; a note that kept or failed keeps its words. `Typed into the tab in front` is a plain delivery.
pub fn toast_of_note(message: &str, warn: bool) -> Option<String> {
    let kind = end_of_note(message, warn);
    match kind {
        EndKind::Done if !warn => None,
        EndKind::Quiet if message == "Cancelled" => None,
        _ => Some(if message == "Not sent" {
            "Not sent, copied".to_string()
        } else {
            message.to_string()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The filter over `ms` of 16 ms frames at a steady `level`.
    fn run(l: &mut BlobLevel, level: f32, from_ms: f64, ms: f64) -> f64 {
        let mut t = from_ms;
        while t < from_ms + ms {
            t += 16.0;
            l.frame(level, t);
        }
        t
    }

    #[test]
    fn the_level_rises_fast_and_falls_slowly() {
        let mut l = BlobLevel::new();
        l.frame(0.0, 0.0);
        l.frame(1.0, 16.0);
        // One 16 ms frame up: 1 - exp(-0.016 * 22).
        let up = 1.0 - (-0.016f64 * 22.0).exp();
        assert!((f64::from(l.shown()) - up).abs() < 1e-5, "{}", l.shown());
        let t = run(&mut l, 1.0, 16.0, 300.0);
        assert!(l.shown() > 0.99, "{}", l.shown());
        // 100 ms of silence: falls by exp(-0.1 * 9), far slower than it rose.
        run(&mut l, 0.0, t, 96.0);
        assert!(l.shown() > 0.35 && l.shown() < 0.5, "{}", l.shown());
        // A stalled frame counts as 100 ms at most.
        let mut s = BlobLevel::new();
        s.frame(0.0, 0.0);
        s.frame(1.0, 5000.0);
        let k = 1.0 - (-0.1f64 * 22.0).exp();
        assert!((f64::from(s.shown()) - k).abs() < 1e-5, "{}", s.shown());
        // Junk in, silence out.
        s.frame(f32::NAN, 5016.0);
        assert!(s.shown().is_finite() && s.shown() < k as f32);
    }

    #[test]
    fn the_heard_level_fuels_the_spin() {
        let mut l = BlobLevel::new();
        let t = run(&mut l, 0.0, 0.0, 1000.0);
        assert_eq!(l.acc(), 0.0);
        run(&mut l, 1.0, t, 1000.0);
        assert!(l.acc() > 0.9 && l.acc() < 1.01, "{}", l.acc());
        let quiet = blob_look(
            ChipFace::Listening,
            false,
            &BlobLevel::new(),
            2000.0,
            2000.0,
            false,
        );
        let loud = blob_look(ChipFace::Listening, false, &l, 2000.0, 2000.0, false);
        assert!(loud.spin > quiet.spin + 2.0, "{} {}", loud.spin, quiet.spin);
        l.clear();
        assert_eq!(l, BlobLevel::new());
    }

    #[test]
    fn the_blob_size_follows_the_level_within_bounds() {
        let mut l = BlobLevel::new();
        let mut t = 0.0;
        let mut last = 0.0f32;
        for step in 0..=10 {
            let level = step as f32 / 10.0;
            t = run(&mut l, level, t, 600.0);
            // Read on a breath's zero crossing so the level alone decides.
            let at = (t / (BREATH_S * 1000.0)).ceil() * BREATH_S * 1000.0;
            let b = blob_look(ChipFace::Listening, false, &l, at, at, false);
            assert!(b.r >= R_MIN && b.r <= R_MAX, "level {level}: r {}", b.r);
            assert!(b.r >= last - 1e-3, "level {level}: r {} after {last}", b.r);
            last = b.r;
            assert!(
                (b.v - l.shown()).abs() < 1e-6,
                "the brightness is the level"
            );
        }
        assert!(last > 22.5, "a loud voice swells it to about 46 px: {last}");
        // Out of range levels stay in bounds.
        let mut hot = BlobLevel::new();
        run(&mut hot, 7.0, 0.0, 500.0);
        for ms in (0..4000).step_by(50) {
            let b = blob_look(ChipFace::Listening, false, &hot, f64::from(ms), 0.0, false);
            assert!(b.r <= R_MAX && b.r >= R_MIN, "{}", b.r);
        }
        assert!((R_MIN - 11.6).abs() < 1e-5 && (R_MAX - 23.9).abs() < 1e-5);
    }

    #[test]
    fn silence_breathes() {
        let l = BlobLevel::new();
        let rs: Vec<f32> = (0..=34)
            .map(|k| {
                blob_look(
                    ChipFace::Listening,
                    false,
                    &l,
                    f64::from(k) * 100.0,
                    0.0,
                    false,
                )
                .r
            })
            .collect();
        let (lo, hi) = rs
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), r| (a.min(*r), b.max(*r)));
        assert!((hi - (R_REST + R_BREATH)).abs() < 0.05, "{hi}");
        assert!((lo - (R_REST - R_BREATH)).abs() < 0.05, "{lo}");
        // One breath is 3.4 s.
        let a = blob_look(ChipFace::Listening, false, &l, 850.0, 0.0, false).r;
        let b = blob_look(ChipFace::Listening, false, &l, 850.0 + 3400.0, 0.0, false).r;
        assert!((a - b).abs() < 1e-4);
        // And it still turns slowly.
        let s0 = blob_look(ChipFace::Listening, false, &l, 0.0, 0.0, false).spin;
        let s1 = blob_look(ChipFace::Listening, false, &l, 1000.0, 0.0, false).spin;
        assert!((s1 - s0 - 0.45).abs() < 1e-4, "{s0} {s1}");
    }

    #[test]
    fn reduced_motion_holds_still_and_shows_the_level_by_brightness() {
        let mut l = BlobLevel::new();
        run(&mut l, 0.8, 0.0, 500.0);
        let looks: Vec<BlobLook> = (0..40)
            .map(|k| {
                blob_look(
                    ChipFace::Listening,
                    false,
                    &l,
                    f64::from(k) * 97.0,
                    0.0,
                    true,
                )
            })
            .collect();
        for b in &looks {
            assert_eq!(b.r, R_STILL);
            assert_eq!(b.spin, looks[0].spin);
            assert!((b.v - l.shown()).abs() < 1e-6);
        }
        let quiet = blob_look(
            ChipFace::Listening,
            false,
            &BlobLevel::new(),
            0.0,
            0.0,
            true,
        );
        assert_eq!(quiet.r, R_STILL);
        assert!(quiet.v < looks[0].v);
        // The end faces show their glyph whole at once.
        let done = blob_look(ChipFace::Done, false, &l, 0.0, 0.0, true);
        assert_eq!(
            (done.check, done.disc, done.fl, done.r),
            (1.0, 1.0, 0.0, R_STILL)
        );
        let err = blob_look(ChipFace::Error, false, &l, 0.0, 0.0, true);
        assert_eq!(
            (err.rd, err.mark, err.strike, err.disc),
            (1.0, 1.0, 1.0, 1.0)
        );
        let kept = blob_look(ChipFace::Kept, false, &l, 0.0, 0.0, true);
        assert_eq!((kept.mark, kept.disc), (1.0, 1.0));
        let work = blob_look(ChipFace::Working, false, &l, 1234.0, 0.0, true);
        assert_eq!(work.r, R_STILL);
        assert_eq!(
            work.spin,
            blob_look(ChipFace::Working, false, &l, 9999.0, 0.0, true).spin
        );
    }

    #[test]
    fn starting_is_a_silent_blob_that_ignores_the_level() {
        let mut l = BlobLevel::new();
        run(&mut l, 1.0, 0.0, 500.0);
        let b = blob_look(ChipFace::Listening, true, &l, 0.0, 0.0, false);
        assert_eq!(b.v, 0.0);
        assert!((b.r - R_REST).abs() < 1e-5, "{}", b.r);
    }

    #[test]
    fn working_is_a_calm_slow_spin() {
        let l = BlobLevel::new();
        for ms in (0..5000).step_by(100) {
            let b = blob_look(ChipFace::Working, false, &l, f64::from(ms), 0.0, false);
            assert!(b.v >= 0.04 - 1e-6 && b.v <= 0.16 + 1e-6, "{}", b.v);
            assert!(b.r < R_REST + R_SWELL * 0.17 + R_BREATH);
            assert_eq!((b.check, b.mark, b.disc), (0.0, 0.0, 0.0));
        }
        let s0 = blob_look(ChipFace::Working, false, &l, 0.0, 0.0, false).spin;
        let s1 = blob_look(ChipFace::Working, false, &l, 1000.0, 0.0, false).spin;
        assert!((s1 - s0 - 0.32).abs() < 1e-4);
    }

    #[test]
    fn done_blooms_then_draws_a_white_check_inside_the_hold() {
        let l = BlobLevel::new();
        let at = |ms: f64| blob_look(ChipFace::Done, false, &l, 10_000.0 + ms, ms, false);
        assert_eq!(at(0.0).fl, 0.0);
        // The bloom peaks at a tenth of the cycle and swells the blob.
        let peak = at(DONE_CYCLE_MS * 0.1);
        assert!((peak.fl - 1.0).abs() < 1e-4 && peak.r > 22.0, "{peak:?}");
        assert_eq!(peak.check, 0.0);
        // The check draws from 16 to 36 percent of the cycle, its disc first.
        let mid = at(DONE_CYCLE_MS * 0.26);
        assert!(
            mid.check > 0.4 && mid.check < 0.6 && mid.disc == 1.0,
            "{mid:?}"
        );
        let whole = at(DONE_CYCLE_MS * 0.36);
        assert_eq!(whole.check, 1.0);
        assert!(
            DONE_CYCLE_MS * 0.36 + GLYPH_WHOLE_MS <= LEAVE_MS as f64,
            "the check is whole 400 ms before the leave"
        );
        // The bloom has gone by 38 percent.
        assert_eq!(at(DONE_CYCLE_MS * 0.4).fl, 0.0);
        assert_eq!(at(DONE_CYCLE_MS * 0.4).palette, SIRI);
    }

    #[test]
    fn an_error_drains_to_red_then_strikes_the_mic_inside_the_hold() {
        let l = BlobLevel::new();
        let at = |ms: f64| blob_look(ChipFace::Error, false, &l, 10_000.0 + ms, ms, false);
        let start = at(0.0);
        assert_eq!((start.rd, start.mark, start.strike), (0.0, 0.0, 0.0));
        assert_eq!(start.palette, SIRI);
        let end = at(ERROR_CYCLE_MS * 0.6);
        assert_eq!(
            (end.rd, end.mark, end.strike, end.disc),
            (1.0, 1.0, 1.0, 1.0)
        );
        assert!(
            end.palette.iter().all(|c| *c == SIRI_RED),
            "{:?}",
            end.palette
        );
        assert_eq!(end.glow, SIRI_RED);
        assert!(
            ERROR_CYCLE_MS * 0.58 + GLYPH_WHOLE_MS <= ERROR_LEAVE_MS as f64,
            "the strike is whole 400 ms before the leave"
        );
        // Half way through the drain every colour is between its own and red.
        let half = at(ERROR_CYCLE_MS * 0.2);
        assert!(half.rd > 0.2 && half.rd < 0.95, "{}", half.rd);
        assert!(half.palette[2] != SIRI[2] && half.palette[2] != SIRI_RED);
        // The spin slows but never jumps between frames.
        for k in 0..100 {
            let a = at(f64::from(k) * 16.0).spin;
            let b = at(f64::from(k + 1) * 16.0).spin;
            assert!((b - a).abs() < 0.05, "frame {k}: {a} -> {b}");
        }
    }

    #[test]
    fn kept_fades_a_clipboard_in_on_its_disc() {
        let l = BlobLevel::new();
        let b0 = blob_look(ChipFace::Kept, false, &l, 0.0, 0.0, false);
        assert_eq!(b0.mark, 0.0);
        let b1 = blob_look(ChipFace::Kept, false, &l, 900.0, 900.0, false);
        assert_eq!((b1.mark, b1.disc, b1.check), (1.0, 1.0, 0.0));
    }

    #[test]
    fn the_glow_wears_the_palette_colour_the_spin_is_on() {
        let l = BlobLevel::new();
        for ms in (0..20_000).step_by(250) {
            let b = blob_look(ChipFace::Working, false, &l, f64::from(ms), 0.0, false);
            let i = (b.spin.floor() as i64).rem_euclid(6) as usize;
            assert_eq!(b.glow, SIRI[i]);
            assert!(b.spin.is_finite() && b.spin >= 0.0 && b.spin < 63.0);
        }
        // An hour in, the turn stays exact (it wraps every 20 pi).
        let late = blob_look(ChipFace::Working, false, &l, 3.6e6, 0.0, false).spin;
        assert!(late.is_finite() && late < 63.0);
    }

    /// The painted square's alpha at css (x, y) from the centre.
    fn alpha_at(p: &Painted, scale: f32, x: f32, y: f32) -> u8 {
        let h = p.side as f32 / 2.0;
        let px = (h + x * scale).floor() as u32;
        let py = (h + y * scale).floor() as u32;
        p.rgba[((py * p.side + px) * 4 + 3) as usize]
    }

    fn opaque_run(p: &Painted) -> u32 {
        let row = p.side / 2;
        (0..p.side)
            .filter(|&x| p.rgba[((row * p.side + x) * 4 + 3) as usize] >= 250)
            .count() as u32
    }

    #[test]
    fn the_painted_blob_is_round_centred_and_clear_at_its_corners() {
        for scale in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
            let l = BlobLevel::steady(1.0);
            let b = blob_look(ChipFace::Listening, false, &l, 0.0, 0.0, false);
            let p = paint(&b, false, scale, 30.0);
            assert_eq!(p.side % 2, 0);
            assert_eq!(
                p.side,
                (60.0 * scale).ceil() as u32 + (60.0 * scale).ceil() as u32 % 2
            );
            assert_eq!(p.rgba.len(), (p.side * p.side * 4) as usize);
            // The corners: nothing (the glow stops at the cap, inside the square).
            for (x, y) in [
                (0, 0),
                (p.side - 1, 0),
                (0, p.side - 1),
                (p.side - 1, p.side - 1),
            ] {
                assert_eq!(
                    p.rgba[((y * p.side + x) * 4 + 3) as usize],
                    0,
                    "scale {scale}"
                );
            }
            // The body is opaque inside r - 1 every way round, and the glow is faint past r + 1.
            for k in 0..16 {
                let a = k as f32 * std::f32::consts::TAU / 16.0;
                let (c, s) = (a.cos(), a.sin());
                assert!(
                    alpha_at(&p, scale, c * (b.r - 1.0), s * (b.r - 1.0)) >= 250,
                    "scale {scale}, angle {k}"
                );
                assert!(
                    alpha_at(&p, scale, c * (b.r + 1.5), s * (b.r + 1.5)) < 160,
                    "scale {scale}, angle {k}"
                );
            }
            // The opaque run across the middle row is the diameter.
            let run = opaque_run(&p) as f32 / scale;
            assert!(
                (run - 2.0 * b.r).abs() <= 1.5,
                "scale {scale}: {run} vs {}",
                2.0 * b.r
            );
        }
    }

    #[test]
    fn the_painted_width_follows_the_level() {
        let mut last = 0;
        for k in 0..=4 {
            let l = BlobLevel::steady(k as f32 / 4.0);
            let b = blob_look(ChipFace::Listening, false, &l, 0.0, 0.0, false);
            let run = opaque_run(&paint(&b, false, 2.0, 30.0));
            assert!(run > last, "level {k}: {run} after {last}");
            last = run;
        }
    }

    #[test]
    fn the_painted_glow_never_passes_the_cap() {
        let b = blob_look(
            ChipFace::Listening,
            false,
            &BlobLevel::steady(1.0),
            0.0,
            0.0,
            false,
        );
        let p = paint(&b, false, 2.0, 30.0);
        // Straight down from the centre, the last row is clear.
        let x = p.side / 2;
        assert_eq!(p.rgba[(((p.side - 1) * p.side + x) * 4 + 3) as usize], 0);
        // And the glow shows just past the body.
        assert!(alpha_at(&p, 2.0, b.r + 3.0, 0.0) > 8);
    }

    #[test]
    fn a_light_ground_adds_the_hairline_and_the_shadow() {
        let b = blob_look(
            ChipFace::Listening,
            false,
            &BlobLevel::steady(0.0),
            0.0,
            0.0,
            false,
        );
        let dark = paint(&b, false, 2.0, 30.0);
        let light = paint(&b, true, 2.0, 30.0);
        // Below the blob the shadow darkens; at r + 0.3 the hairline shows.
        let below = |p: &Painted| alpha_at(p, 2.0, 0.0, b.r + 2.5);
        assert!(
            below(&light) > below(&dark),
            "{} {}",
            below(&light),
            below(&dark)
        );
        let rim = |p: &Painted| alpha_at(p, 2.0, -(b.r + 0.3), 0.0);
        assert!(
            rim(&light) > rim(&dark) + 30,
            "{} {}",
            rim(&light),
            rim(&dark)
        );
    }

    #[test]
    fn the_paint_is_still_when_the_look_is() {
        let b = blob_look(
            ChipFace::Listening,
            false,
            &BlobLevel::steady(0.3),
            0.0,
            0.0,
            true,
        );
        assert_eq!(paint(&b, false, 1.5, 30.0), paint(&b, false, 1.5, 30.0));
    }

    #[test]
    fn the_face_numbers_are_stable() {
        let all = [
            (ChipFace::None, 0),
            (ChipFace::Listening, 1),
            (ChipFace::Working, 2),
            (ChipFace::Done, 3),
            (ChipFace::Kept, 4),
            (ChipFace::Error, 5),
            (ChipFace::Quiet, 6),
        ];
        for (f, n) in all {
            assert_eq!(f.number(), n, "{f:?}");
        }
    }

    #[test]
    fn an_end_holds_920_ms_an_error_1600_and_a_quiet_end_leaves_at_once() {
        assert_eq!(hold_ms(EndKind::Done, false), 920);
        assert_eq!(hold_ms(EndKind::Kept, false), 920);
        assert_eq!(hold_ms(EndKind::Error, false), 1600);
        assert_eq!(hold_ms(EndKind::Quiet, false), 0);
        assert_eq!(hold_ms(EndKind::Done, true), 1200);
        assert_eq!(leave_ms(false), 330);
        assert_eq!(leave_ms(true), 0);
    }

    #[test]
    fn every_widget_note_has_its_end_face_and_toast() {
        let cases: [(&str, bool, EndKind, Option<&str>); 10] = [
            ("Not sent", false, EndKind::Kept, Some("Not sent, copied")),
            (
                "Not sent, copied",
                false,
                EndKind::Kept,
                Some("Not sent, copied"),
            ),
            ("Typed into the tab in front", false, EndKind::Done, None),
            (
                "Typed into Web, press Enter there",
                true,
                EndKind::Done,
                Some("Typed into Web, press Enter there"),
            ),
            ("Cancelled", false, EndKind::Quiet, None),
            (
                "Heard nothing",
                false,
                EndKind::Quiet,
                Some("Heard nothing"),
            ),
            (
                "No agent tab to send to, copied",
                true,
                EndKind::Kept,
                Some("No agent tab to send to, copied"),
            ),
            (
                "Not typed: that tab has closed",
                true,
                EndKind::Kept,
                Some("Not typed: that tab has closed"),
            ),
            (
                "Microphone access was refused",
                true,
                EndKind::Error,
                Some("Microphone access was refused"),
            ),
            (
                "Dictation is off",
                true,
                EndKind::Error,
                Some("Dictation is off"),
            ),
        ];
        for (m, warn, kind, toast) in cases {
            assert_eq!(end_of_note(m, warn), kind, "{m}");
            assert_eq!(toast_of_note(m, warn).as_deref(), toast, "{m}");
        }
    }
}
