//! The agent's indicators over the device picture (rule 1321): the agent's pointer (with its ripples), the swipe
//! trail, the keyboard badge and the turn's glow. Pure state on a clock the caller passes in; Slint draws it over the
//! picture, so it is never in the sim host's picture and never in `device_look`.
//!
//! The pointer and the glow are the web panel's (Flare Browser's look, Max 2026-12-08): the pointer is
//! [`flare_surfaces::agent_cursor`] (a 0.32 s glide, ripples, "animations off"), its viewport the device's screen in
//! points (current orientation); the glow is [`flare_surfaces::agent_glow::Glow`], on from the turn's first device call
//! to the stop (Max, 2026-12-09: each turn starts dark; the caller keeps that with
//! [`flare_surfaces::agent_glow::TurnGate`]), or from a device call with no turn on until a minute passes without one,
//! grown while a call runs. The pointer shows while the glow is on. This file adds only the trail and the badge.

use std::collections::VecDeque;

use flare_surfaces::agent_cursor::{AgentCursor, CursorFrame, Point};
use flare_surfaces::agent_glow::{Glow, Look};

use crate::geom::Size;

/// How long a swipe's trail stays behind the pointer.
pub const TRAIL_MS: u64 = 250;
/// The trail's width, in device points.
pub const TRAIL_PT: f64 = 6.0;
/// The keyboard badge shows at least this long, so a key press (done in a frame or two) is seen too.
pub const BADGE_MIN_MS: u64 = 600;

/// The keyboard badge: a pill under the pointer (or at the bottom centre with no pointer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    /// The agent's name ("Claude", "Codex", "Agent").
    pub agent: String,
    /// "Typing..." while `device_type` runs, or the key's name ("Return") for a key press.
    pub text: String,
}

/// What to draw now, in device points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndicatorFrame {
    /// The pointer's tip and ripples.
    pub dot: Option<CursorFrame>,
    /// The trail's points, oldest first, each with its opacity (0..1, fading with age).
    pub trail: Vec<(f64, f64, f32)>,
    pub badge: Option<Badge>,
    /// The turn's glow as it looks now.
    pub glow: Option<Look>,
}

/// Seconds on the indicators' clock (the glow's unit).
fn secs(now_ms: u64) -> f64 {
    now_ms as f64 / 1000.0
}

/// The indicators of one device panel.
#[derive(Debug, Default)]
pub struct Indicators {
    cursor: AgentCursor,
    /// The turn's glow, while it is drawn (on or leaving).
    glow: Option<Glow>,
    /// A call runs (the glow grows).
    busy: bool,
    screen: Option<Size>,
    trail: VecDeque<(u64, f64, f64)>,
    badge: Option<Badge>,
    /// When the badge was put up, and (after its job) until when it stays.
    badge_from: u64,
    badge_until: Option<u64>,
    /// Animation effects are off.
    still: bool,
}

impl Indicators {
    /// Animation effects off: the pointer is placed at once, ripples are one frame, the glow neither spins nor sweeps.
    pub fn set_still(&mut self, still: bool) {
        self.still = still;
        self.cursor.set_still(still);
        if let Some(g) = &mut self.glow {
            g.set_reduced(still);
        }
    }

    /// The device's screen in points (current orientation). A new size (a rotation) means the pointer's spot means
    /// nothing any more: the next action comes in again from the right edge.
    pub fn set_screen(&mut self, screen: Size) {
        if self.screen != Some(screen) {
            self.screen = Some(screen);
            self.cursor.hide();
            self.trail.clear();
        }
    }

    fn point(&self, x: f64, y: f64) -> Point {
        let s = self.screen.unwrap_or(Size::new(0.0, 0.0));
        Point {
            x,
            y,
            vp_w: s.w,
            vp_h: s.h,
        }
    }

    fn glow_mut(&mut self) -> &mut Glow {
        let still = self.still;
        self.glow.get_or_insert_with(|| Glow::new(still))
    }

    /// The agent's turn began (its prompt): dark until the turn's first call (Max, 2026-12-09), so a glow still on
    /// from before (a call with no turn) leaves, and the pointer with it.
    pub fn prompt(&mut self, now_ms: u64) {
        if let Some(g) = &mut self.glow {
            g.turn_stop(secs(now_ms), "turn");
        }
        self.cursor.hide();
    }

    /// The turn has already acted on the device and its panel is drawn again: the glow comes back in, at rest.
    pub fn light(&mut self, now_ms: u64) {
        self.glow_mut().turn_start(secs(now_ms));
    }

    /// The agent's turn ended (its stop hook): the glow leaves, and the pointer goes with it.
    pub fn turn_stop(&mut self, now_ms: u64) {
        if let Some(g) = &mut self.glow {
            g.turn_stop(secs(now_ms), "stop");
        }
        self.cursor.hide();
    }

    /// The hooks still say the turn is on: it does not end for a minute with no device call (the idle end is for a
    /// turn no hook tells of).
    pub fn keep_on(&mut self, now_ms: u64) {
        if let Some(g) = &mut self.glow
            && g.on()
        {
            g.turn_start(secs(now_ms));
        }
    }

    /// The person's own touch: the pointer, the trail and the badge go at once; the turn's glow stays (Flare
    /// Browser's: only the turn's end takes it), and the pointer comes in again with the agent's next call.
    pub fn hide_pointer(&mut self) {
        self.cursor.hide();
        self.busy = false;
        self.trail.clear();
        self.badge = None;
        self.badge_until = None;
    }

    /// The turn is on (not leaving).
    pub fn on(&self) -> bool {
        self.glow.as_ref().is_some_and(Glow::on)
    }

    /// The agent's call started: the turn is on (one starts if none is), and the glow grows while it runs.
    pub fn job_started(&mut self, now_ms: u64) {
        self.busy = true;
        self.glow_mut().request(secs(now_ms), false);
        self.badge = None;
        self.badge_until = None;
    }

    /// A call with no touch (a look, a launch, the state): the turn is on (one starts if none is), and the glow grows
    /// a moment (`instant`: one answered at once pulses a little longer).
    pub fn request(&mut self, now_ms: u64, instant: bool) {
        self.glow_mut().request(secs(now_ms), instant);
    }

    /// The next touch lands at `(x, y)`: the pointer glides there. Returns how long the job holds the touch for the
    /// glide.
    pub fn move_to(&mut self, x: f64, y: f64, now_ms: u64) -> u64 {
        let p = self.point(x, y);
        self.cursor.point(p, now_ms)
    }

    /// A touch went down at the pointer: a ripple.
    pub fn press(&mut self, now_ms: u64) {
        self.cursor.press(now_ms);
    }

    /// A swipe moved on to `(x, y)`: the pointer follows the path at once and leaves a trail.
    pub fn drag_to(&mut self, x: f64, y: f64, now_ms: u64) {
        let p = self.point(x, y);
        if self.cursor.position(now_ms) != Some(p) {
            // Placed, not glided: the path is the motion.
            self.cursor.place(p);
        }
        self.trail.push_back((now_ms, x, y));
        self.trim(now_ms);
    }

    /// The badge says `text` for `agent` ("Typing...", or a key's name) from `now_ms`.
    pub fn badge(&mut self, agent: &str, text: &str, now_ms: u64) {
        self.badge = Some(Badge {
            agent: agent.to_string(),
            text: text.to_string(),
        });
        self.badge_from = now_ms;
        self.badge_until = None;
    }

    /// The call is over: the glow shrinks back (the turn goes on). The badge goes now, or once it has shown for
    /// [`BADGE_MIN_MS`].
    pub fn job_ended(&mut self, now_ms: u64) {
        self.busy = false;
        if self.badge.is_some() {
            let until = self.badge_from + BADGE_MIN_MS;
            if until > now_ms && !self.still {
                self.badge_until = Some(until);
            } else {
                self.badge = None;
            }
        }
    }

    /// Gone at once, all of it, the turn's glow too (the panel closed, the tab went behind, the window was minimised).
    /// The glow is back when the panel is drawn again in the turn, or with the agent's next call.
    pub fn hide(&mut self) {
        self.cursor.hide();
        self.glow = None;
        self.busy = false;
        self.trail.clear();
        self.badge = None;
        self.badge_until = None;
    }

    fn trim(&mut self, now_ms: u64) {
        while self
            .trail
            .front()
            .is_some_and(|(t, ..)| now_ms.saturating_sub(*t) >= TRAIL_MS)
        {
            self.trail.pop_front();
        }
    }

    /// What to draw at `now_ms`.
    pub fn frame(&mut self, now_ms: u64) -> IndicatorFrame {
        let busy = self.busy;
        let glow = self.glow.as_mut().and_then(|g| g.frame(secs(now_ms), busy));
        if glow.is_none() {
            self.glow = None;
        }
        if !self.on() {
            self.cursor.hide();
        }
        self.trim(now_ms);
        if self.badge_until.is_some_and(|u| now_ms >= u) {
            self.badge = None;
            self.badge_until = None;
        }
        let trail = self
            .trail
            .iter()
            .map(|&(t, x, y)| {
                let age = now_ms.saturating_sub(t) as f32 / TRAIL_MS as f32;
                (x, y, (1.0 - age).clamp(0.0, 1.0))
            })
            .collect();
        IndicatorFrame {
            dot: self.cursor.frame(now_ms),
            trail,
            badge: self.badge.clone(),
            glow,
        }
    }

    /// Something moves (the glow, a glide, a ripple, a trail, a badge to end), so the window must draw again soon.
    pub fn needs_tick(&self, now_ms: u64) -> bool {
        self.cursor.needs_tick(now_ms)
            || self.glow.is_some()
            || !self.trail.is_empty()
            || self.badge_until.is_some()
    }

    /// Nothing is drawn.
    pub fn is_hidden(&self) -> bool {
        !self.cursor.shown() && self.glow.is_none() && self.trail.is_empty() && self.badge.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_surfaces::agent_cursor::{GLIDE_MS, RIPPLE_MS};
    use flare_surfaces::agent_glow::{FADE_OUT_S, IDLE_END_S, RESET_S};

    const PHONE: Size = Size { w: 402.0, h: 874.0 };

    fn dp(x: f64, y: f64) -> Point {
        Point {
            x,
            y,
            vp_w: 402.0,
            vp_h: 874.0,
        }
    }

    fn ind() -> Indicators {
        let mut i = Indicators::default();
        i.set_screen(PHONE);
        i
    }

    /// How long a leaving glow takes to go, in ms.
    fn gone_ms() -> u64 {
        (FADE_OUT_S.max(RESET_S) * 1000.0).ceil() as u64 + 1
    }

    #[test]
    fn the_pointer_is_the_agent_cursor_in_device_points() {
        let mut i = ind();
        i.job_started(0);
        assert_eq!(
            i.move_to(100.0, 200.0, 0),
            GLIDE_MS,
            "comes in from the right edge"
        );
        assert_eq!(
            i.frame(0).dot.unwrap().at,
            dp(401.0, 437.0),
            "starts at the edge"
        );
        let f = i.frame(GLIDE_MS);
        assert_eq!(
            f.dot.as_ref().unwrap().at,
            dp(100.0, 200.0),
            "device points, the screen as viewport"
        );
        assert!(f.glow.is_some_and(|g| g.opacity > 0.99), "the glow is up");
        // The next touch glides from there, never jumps.
        assert_eq!(i.move_to(300.0, 600.0, 1_000), GLIDE_MS);
        assert_eq!(i.frame(1_000).dot.unwrap().at, dp(100.0, 200.0));
        assert_eq!(i.frame(1_000 + GLIDE_MS).dot.unwrap().at, dp(300.0, 600.0));
        // A tap ripples.
        let at = 1_000 + GLIDE_MS;
        i.press(at);
        assert_eq!(i.frame(at + RIPPLE_MS / 2).dot.unwrap().ripples, [0.5]);
        // The call ends; the turn goes on, and the pointer with it.
        i.job_ended(2_000);
        assert!(i.frame(10_000).dot.is_some(), "stays for the turn");
        // The turn ends: the pointer goes, the glow fades out.
        i.turn_stop(10_000);
        let f = i.frame(10_000);
        assert!(f.dot.is_none() && f.glow.is_some());
        assert!(i.frame(10_000 + gone_ms()).glow.is_none());
        assert!(i.is_hidden());
        assert!(!i.needs_tick(10_000 + gone_ms()));
        // Animations off: placed at once.
        let mut i = ind();
        i.set_still(true);
        i.job_started(0);
        assert_eq!(i.move_to(10.0, 10.0, 0), 0);
        assert_eq!(i.move_to(300.0, 10.0, 10), 0);
    }

    #[test]
    fn the_glow_grows_while_a_call_runs_and_ends_after_a_minute_without_one() {
        let mut i = ind();
        i.prompt(0);
        assert!(!i.on(), "the prompt is dark");
        assert!(i.frame(0).glow.is_none());
        i.light(0);
        assert!(i.on());
        i.frame(0);
        let rest = i.frame(2_000).glow.unwrap().level;
        assert!(rest < 0.01, "no call: the glow rests");
        i.job_started(2_000);
        let frames = |i: &mut Indicators, from: u64, to: u64| {
            let mut level = 0.0;
            for t in (from..=to).step_by(16) {
                level = i.frame(t).glow.unwrap().level;
            }
            level
        };
        let grown = frames(&mut i, 2_000, 2_500);
        assert!(grown > 0.9, "a call grows it ({grown})");
        i.job_ended(2_500);
        let back = frames(&mut i, 2_500, 4_500);
        assert!(back < 0.05, "and it shrinks back between calls ({back})");
        // A call with no turn on starts one, which ends after a minute without another.
        let mut i = ind();
        i.job_started(0);
        i.job_ended(10);
        assert!(i.on());
        let end = (IDLE_END_S * 1000.0) as u64 + 100;
        i.frame(end);
        assert!(!i.on(), "idle end");
    }

    #[test]
    fn a_turn_the_hooks_keep_on_outlasts_the_idle_end_and_a_touch_keeps_the_glow() {
        let mut i = ind();
        i.prompt(0);
        i.request(0, true);
        let end = (IDLE_END_S * 1000.0) as u64 * 2;
        for t in (0..=end).step_by(1_000) {
            i.keep_on(t);
            i.frame(t);
        }
        assert!(i.on(), "the hooks say the turn is on");
        // The person's touch: the pointer goes, the glow stays.
        i.job_started(end);
        i.move_to(10.0, 10.0, end);
        assert!(i.frame(end).dot.is_some());
        i.hide_pointer();
        let f = i.frame(end + 16);
        assert!(f.dot.is_none() && f.glow.is_some());
    }

    /// Max, 2026-12-09: a glow on from a call with no turn is not carried into a turn that begins; the turn starts
    /// dark, pointer and all.
    #[test]
    fn a_prompt_takes_a_glow_from_before_out() {
        let mut i = ind();
        i.job_started(0);
        i.move_to(10.0, 10.0, 0);
        i.job_ended(100);
        assert!(i.on() && i.frame(100).dot.is_some());
        i.prompt(1_000);
        let f = i.frame(1_000);
        assert!(!i.on() && f.dot.is_none(), "dark at the prompt");
        assert!(i.frame(1_000 + gone_ms()).glow.is_none());
        assert!(i.is_hidden());
    }

    #[test]
    fn the_trail_keeps_only_the_last_250_ms() {
        let mut i = ind();
        i.job_started(0);
        i.move_to(100.0, 100.0, 0);
        for k in 0..=50u32 {
            i.drag_to(100.0, 100.0 + f64::from(k) * 8.0, u64::from(k) * 10);
        }
        // At 500 ms the trail holds the points of 260..500 ms (25 of them), the newest whole.
        let f = i.frame(500);
        assert_eq!(f.trail.len(), 25);
        assert_eq!(f.trail.last().unwrap(), &(100.0, 500.0, 1.0));
        assert!(
            f.trail[0].2 > 0.0 && f.trail[0].2 < 0.2,
            "the oldest nearly gone"
        );
        assert!(
            f.trail.windows(2).all(|w| w[0].2 <= w[1].2),
            "older is fainter"
        );
        assert_eq!(
            f.dot.unwrap().at,
            dp(100.0, 500.0),
            "the pointer follows the path, no glide"
        );
        assert!(i.needs_tick(500));
        // 250 ms after the last point the trail is gone.
        assert_eq!(i.frame(749).trail.len(), 1);
        assert!(i.frame(750).trail.is_empty());
    }

    #[test]
    fn the_badge_shows_while_typing_and_names_the_key() {
        let mut i = ind();
        assert_eq!(i.frame(0).badge, None);
        i.job_started(0);
        i.badge("Claude", "Typing...", 10);
        let b = i.frame(10).badge.unwrap();
        assert_eq!((b.agent.as_str(), b.text.as_str()), ("Claude", "Typing..."));
        assert!(
            i.frame(10).dot.is_none(),
            "no pointer: the badge sits at the bottom centre"
        );
        i.badge("Claude", crate::keymap::label("return").unwrap(), 20);
        assert_eq!(i.frame(20).badge.unwrap().text, "Return");
        i.job_ended(30);
        // A key press is done in a frame: its badge stays long enough to be seen, then goes.
        assert!(i.frame(30).badge.is_some(), "seen for a moment");
        assert!(i.needs_tick(30));
        assert_eq!(
            i.frame(20 + BADGE_MIN_MS).badge,
            None,
            "then gone with the job"
        );
        assert!(i.frame(30).glow.is_some(), "the turn's glow stays");
        // A long typing job's badge goes as the job ends.
        i.job_started(1_000);
        i.badge("Claude", "Typing...", 1_000);
        i.job_ended(1_000 + BADGE_MIN_MS + 1);
        assert_eq!(i.frame(1_000 + BADGE_MIN_MS + 1).badge, None);
    }

    #[test]
    fn hide_clears_pointer_trail_badge_and_glow_at_once() {
        let mut i = ind();
        i.job_started(0);
        i.move_to(50.0, 50.0, 0);
        i.press(0);
        i.drag_to(60.0, 60.0, 10);
        i.badge("Codex", "Typing...", 0);
        let f = i.frame(20);
        assert!(f.dot.is_some() && !f.trail.is_empty() && f.badge.is_some() && f.glow.is_some());
        i.hide();
        assert_eq!(i.frame(20), IndicatorFrame::default());
        assert!(i.is_hidden());
        assert!(!i.needs_tick(20));
        // The next call comes in again from the right edge.
        i.job_started(30);
        assert_eq!(i.move_to(300.0, 300.0, 30), GLIDE_MS);
        assert_eq!(i.frame(30).dot.unwrap().at, dp(401.0, 437.0));
    }
}
