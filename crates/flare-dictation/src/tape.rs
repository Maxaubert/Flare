//! The Tape chip's pure state (2026-12-15 spec, section 2): the level history its 17 bars draw, the face numbers the
//! Slint chip reads, and how long an end face holds before it leaves. No clock of its own: every call is handed the
//! time, so the tests step it without waiting.
//!
//! Source: Part A of `docs/mockups/2026-12-15-dictation-picker.html` (`TAPE`, `tapeDraw`, `mixes`, `tapeExit`,
//! `DONE`).

/// The chip draws this many bars, oldest on the left.
pub const BARS: usize = 17;
/// A new bar is pushed this often while the full motion runs.
pub const PUSH_MS: f64 = 60.0;
/// With reduced motion the ring is refilled this often from one sampled level.
pub const REDUCED_MS: f64 = 390.0;
/// The fixed shape the reduced refill multiplies the level by (repeated across the 17 bars).
pub const REDUCED_SHAPE: [f32; 10] = [1.0, 0.8, 0.6, 0.9, 0.7, 0.5, 0.85, 0.65, 0.75, 0.55];
/// The soft curve applied to a bar's level: `v = level ^ 1.3`.
pub const SOFT: f32 = 1.3;
/// An end face holds this long, then the chip leaves.
pub const LEAVE_MS: u64 = 920;
/// The error face holds longer (proposed in the spec, not in the mockup).
pub const ERROR_LEAVE_MS: u64 = 1600;
/// The leave itself (330 ms ease-in); then the chip is out of the tree.
pub const GONE_MS: u64 = 330;
/// Reduced motion: the leave is a cut this long after the end face began (the mockup's `X0 + X - 0.05`).
pub const REDUCED_CUT_MS: u64 = 1200;

/// The chip's widths in css px: listening, transcribing or sending, and the end glyph.
pub const WIDTH_LISTENING: f32 = 80.0;
pub const WIDTH_WORKING: f32 = 44.0;
pub const WIDTH_END: f32 = 28.0;
pub const HEIGHT: f32 = 28.0;

/// A bar's height in css px for a level that has had the soft curve applied: `max(2, 2.5 + v * 18)`.
pub fn bar_height(v: f32) -> f32 {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (2.5 + v * 18.0).max(2.0)
}

/// A bar's opacity by its place, oldest (0) faintest: `0.22 + 0.78 * j / 16`.
pub fn bar_opacity(j: usize) -> f32 {
    0.22 + 0.78 * (j.min(BARS - 1) as f32) / (BARS - 1) as f32
}

/// The last 17 smoothed levels, and when the last one was pushed.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelTape {
    /// Oldest first; `ring[BARS - 1]` is the newest bar.
    ring: [f32; BARS],
    /// The smoothed level: fast up, slow down.
    shown: f32,
    /// When the newest bar was pushed (`None`: nothing pushed yet).
    pushed_at_ms: Option<f64>,
    /// The last frame's time.
    last_frame_ms: f64,
    /// When the reduced refill last ran (`None`: never).
    reduced_at_ms: Option<f64>,
}

impl Default for LevelTape {
    fn default() -> Self {
        Self::new()
    }
}

impl LevelTape {
    pub fn new() -> Self {
        LevelTape {
            ring: [0.0; BARS],
            shown: 0.0,
            pushed_at_ms: None,
            last_frame_ms: 0.0,
            reduced_at_ms: None,
        }
    }

    /// One frame of the full motion: smooths `level` into `shown` (`level > shown ? level : shown * 0.82 +
    /// level * 0.18`) and pushes `shown` into the ring once every 60 ms. True when a bar was pushed.
    pub fn frame(&mut self, level: f32, now_ms: f64) -> bool {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.shown = if level > self.shown {
            level
        } else {
            self.shown * 0.82 + level * 0.18
        };
        self.last_frame_ms = now_ms;
        match self.pushed_at_ms {
            None => {
                self.push(self.shown);
                self.pushed_at_ms = Some(now_ms);
                true
            }
            Some(at) if now_ms - at >= PUSH_MS => {
                self.push(self.shown);
                // Keep the 60 ms beat; a long gap (a stalled frame) starts a fresh one.
                let next = at + PUSH_MS;
                self.pushed_at_ms = Some(if now_ms - next >= PUSH_MS {
                    now_ms
                } else {
                    next
                });
                true
            }
            Some(_) => false,
        }
    }

    /// How far the bars have slid toward the next push, 0 to 1 (the slide is `frac * 4` px).
    pub fn frac(&self, now_ms: f64) -> f32 {
        match self.pushed_at_ms {
            Some(at) => (((now_ms - at) / PUSH_MS) as f32).clamp(0.0, 1.0),
            None => 0.0,
        }
    }

    /// Reduced motion: every 390 ms the ring is refilled from one sampled level times `REDUCED_SHAPE`. True when
    /// it refilled.
    pub fn reduced_sample(&mut self, level: f32, now_ms: f64) -> bool {
        if self
            .reduced_at_ms
            .is_some_and(|at| now_ms - at < REDUCED_MS)
        {
            return false;
        }
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        for (j, slot) in self.ring.iter_mut().enumerate() {
            *slot = level * REDUCED_SHAPE[j % REDUCED_SHAPE.len()];
        }
        self.shown = level;
        self.reduced_at_ms = Some(now_ms);
        true
    }

    /// The bars' levels, oldest first, with the soft curve applied (`level ^ 1.3`).
    pub fn bars(&self) -> [f32; BARS] {
        self.ring.map(|l| l.clamp(0.0, 1.0).powf(SOFT))
    }

    /// The smoothed level now.
    pub fn shown(&self) -> f32 {
        self.shown
    }

    /// Back to silence, for the next recording.
    pub fn clear(&mut self) {
        *self = LevelTape::new();
    }

    fn push(&mut self, v: f32) {
        self.ring.rotate_left(1);
        self.ring[BARS - 1] = v;
    }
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

    /// The chip's width in css px for this face.
    pub fn width(self) -> f32 {
        match self {
            ChipFace::None => 0.0,
            ChipFace::Listening => WIDTH_LISTENING,
            ChipFace::Working => WIDTH_WORKING,
            _ => WIDTH_END,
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

    #[test]
    fn the_tape_keeps_17_bars_and_pushes_every_60_ms() {
        let mut t = LevelTape::new();
        assert!(t.frame(0.5, 0.0), "the first frame pushes a bar");
        assert!(!t.frame(0.5, 16.0));
        assert!(!t.frame(0.5, 59.0));
        assert!(t.frame(0.5, 60.0), "60 ms after the last push");
        assert!(!t.frame(0.5, 76.0));
        assert!(t.frame(0.5, 120.0));
        let bars = t.bars();
        assert_eq!(bars.len(), 17);
        // Three pushes: the three newest bars hold 0.5 (curved), the rest silence.
        let v = 0.5f32.powf(1.3);
        assert!(bars[14..].iter().all(|b| (b - v).abs() < 1e-5), "{bars:?}");
        assert!(bars[..14].iter().all(|b| *b == 0.0), "{bars:?}");
        // Seventeen more pushes roll the ring round; it never grows.
        for k in 3..40 {
            t.frame(1.0, 60.0 * f64::from(k));
        }
        assert!(t.bars().iter().all(|b| (b - 1.0).abs() < 1e-5));
    }

    #[test]
    fn the_level_rises_at_once_and_falls_slowly() {
        let mut t = LevelTape::new();
        t.frame(0.5, 0.0);
        assert!((t.shown() - 0.5).abs() < 1e-6);
        t.frame(0.0, 16.0);
        assert!((t.shown() - 0.41).abs() < 1e-6, "{}", t.shown());
        t.frame(0.9, 32.0);
        assert!((t.shown() - 0.9).abs() < 1e-6);
        t.frame(0.1, 48.0);
        assert!((t.shown() - (0.9 * 0.82 + 0.1 * 0.18)).abs() < 1e-6);
    }

    #[test]
    fn frac_runs_from_0_to_1_over_each_step() {
        let mut t = LevelTape::new();
        assert_eq!(t.frac(0.0), 0.0);
        t.frame(0.2, 1000.0);
        assert_eq!(t.frac(1000.0), 0.0);
        assert!((t.frac(1030.0) - 0.5).abs() < 1e-6);
        assert_eq!(t.frac(1200.0), 1.0);
        t.frame(0.2, 1060.0);
        assert_eq!(t.frac(1060.0), 0.0);
    }

    #[test]
    fn a_stalled_frame_starts_a_fresh_beat() {
        let mut t = LevelTape::new();
        t.frame(0.3, 0.0);
        assert!(t.frame(0.3, 500.0));
        assert_eq!(t.frac(500.0), 0.0, "the beat restarts at the late frame");
    }

    #[test]
    fn the_reduced_sample_refills_every_390_ms_with_the_fixed_shape() {
        let mut t = LevelTape::new();
        assert!(t.reduced_sample(1.0, 0.0));
        let want: Vec<f32> = (0..BARS).map(|j| REDUCED_SHAPE[j % 10].powf(1.3)).collect();
        for (g, w) in t.bars().iter().zip(&want) {
            assert!((g - w).abs() < 1e-5);
        }
        assert!(!t.reduced_sample(0.0, 389.0), "too soon");
        assert!((t.bars()[0] - 1.0).abs() < 1e-5);
        assert!(t.reduced_sample(0.5, 390.0));
        assert!((t.bars()[1] - (0.5f32 * 0.8).powf(1.3)).abs() < 1e-5);
    }

    #[test]
    fn clear_goes_back_to_silence() {
        let mut t = LevelTape::new();
        t.frame(1.0, 0.0);
        t.clear();
        assert_eq!(t, LevelTape::new());
        assert!(t.bars().iter().all(|b| *b == 0.0));
    }

    #[test]
    fn a_bar_is_at_least_2_px_and_at_most_20_5() {
        assert_eq!(bar_height(0.0), 2.5);
        assert_eq!(bar_height(1.0), 20.5);
        assert_eq!(bar_height(f32::NAN), 2.5);
        assert_eq!(bar_height(-1.0), 2.5);
        assert!((bar_opacity(0) - 0.22).abs() < 1e-6);
        assert!((bar_opacity(16) - 1.0).abs() < 1e-6);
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
        assert_eq!(ChipFace::Listening.width(), 80.0);
        assert_eq!(ChipFace::Working.width(), 44.0);
        assert_eq!(ChipFace::Done.width(), 28.0);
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
