//! The agent's pointer on the web panel (Surfaces stage 4) and the device panel: where it is, its glide to the next
//! target and the ripples of its presses. Pure state on a clock the caller passes in; the window code maps the point
//! to the screen and draws it (`flare_win::agent_cursor`, the pictures of [`crate::agent_glow`]).
//!
//! A point is in CSS pixels of the page's visual viewport, with that viewport's size, as the DevTools Protocol's input
//! events take it (the device panel: points of the device's screen). It moves as Flare Browser's pointer does (Max,
//! 2026-12-08: "match Flare Browser's look exactly"): it never jumps, it glides from where it is to each next target
//! in [`GLIDE_MS`] on `cubic-bezier(.25, .8, .3, 1)` ([`crate::agent_glow::open_ease`]), and a first point comes in
//! from the middle of the right edge, where the glow comes in. A press shows a ring ripple once the glide is over. It
//! stays while the glow does (from the turn's first action on the panel to the turn's end), and goes at once when the
//! turn ends or the person takes over. With
//! animation effects off nothing glides and nothing ripples: the pointer is placed at once.

use crate::agent_glow::open_ease;

/// The glide to a new point (Flare Browser's `GLIDE_S`).
pub const GLIDE_MS: u64 = 320;
/// The longest a job waits for the glide (the glide is always [`GLIDE_MS`] now; the name is the jobs').
pub const GLIDE_MAX_MS: u64 = GLIDE_MS;
/// How long a ripple grows and fades (Flare Browser's `RIPPLE_S`).
pub const RIPPLE_MS: u64 = 450;
/// Two presses closer than this ripple one after the other, so a double click shows two.
pub const RIPPLE_GAP_MS: u64 = 120;

/// Where a pointer action lands: CSS pixels of the visual viewport, and that viewport's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub vp_w: f64,
    pub vp_h: f64,
}

impl Point {
    /// Where a first point comes in from: the middle of the viewport's right edge.
    fn enter(&self) -> Point {
        Point {
            x: (self.vp_w - 1.0).max(0.0),
            y: self.vp_h / 2.0,
            ..*self
        }
    }
}

/// What to draw now: the tip's point and the ripples' progress (0..1 each).
#[derive(Clone, Debug, PartialEq)]
pub struct CursorFrame {
    pub at: Point,
    pub ripples: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    from: Point,
    start_ms: u64,
}

/// The pointer's state. `Default` is hidden, with motion.
#[derive(Clone, Debug, Default)]
pub struct AgentCursor {
    /// Where the pointer rests (or is gliding to); None while hidden.
    at: Option<Point>,
    glide: Option<Glide>,
    /// When each ripple starts: at the end of the glide to its press, after the one before by [`RIPPLE_GAP_MS`].
    ripples: Vec<u64>,
    /// Animation effects are off: no glide, no ripple.
    still: bool,
    /// How many presses were shown since the window began (the e2e reads it).
    presses: u64,
    /// How many points it went to.
    moves: u64,
}

impl AgentCursor {
    pub fn shown(&self) -> bool {
        self.at.is_some()
    }

    pub fn presses(&self) -> u64 {
        self.presses
    }

    pub fn moves(&self) -> u64 {
        self.moves
    }

    /// Animation effects off (`still`): the pointer is placed at once and shows no ripple.
    pub fn set_still(&mut self, still: bool) {
        self.still = still;
    }

    /// Where the tip is drawn at `now_ms` (partway through a glide, or where it rests).
    pub fn position(&self, now_ms: u64) -> Option<Point> {
        let to = self.at?;
        let Some(g) = self.glide else {
            return Some(to);
        };
        let t = open_ease(now_ms.saturating_sub(g.start_ms) as f64 / GLIDE_MS as f64);
        Some(Point {
            x: g.from.x + (to.x - g.from.x) * t,
            y: g.from.y + (to.y - g.from.y) * t,
            vp_w: to.vp_w,
            vp_h: to.vp_h,
        })
    }

    /// When the glide under way ends (now when none is).
    fn glide_end(&self, now_ms: u64) -> u64 {
        self.glide
            .map_or(now_ms, |g| (g.start_ms + GLIDE_MS).max(now_ms))
    }

    /// The next action lands at `p`: the pointer glides there from where it is drawn (a first point, or one after a
    /// change of the viewport's size, from the right edge's middle). Answers how long the job holds its events: the
    /// glide's time, 0 when it is drawn there already or nothing moves (no motion).
    pub fn point(&mut self, p: Point, now_ms: u64) -> u64 {
        self.moves += 1;
        let from = self
            .position(now_ms)
            .filter(|f| f.vp_w == p.vp_w && f.vp_h == p.vp_h)
            .unwrap_or_else(|| p.enter());
        let mut ms = 0;
        if self.still || (from.x == p.x && from.y == p.y) {
            self.glide = None;
        } else {
            ms = GLIDE_MS;
            self.glide = Some(Glide {
                from,
                start_ms: now_ms,
            });
        }
        self.at = Some(p);
        ms
    }

    /// Placed at `p` at once, with no glide (a swipe's path is the motion).
    pub fn place(&mut self, p: Point) {
        self.at = Some(p);
        self.glide = None;
    }

    /// A button went down at the tip: a ripple once the glide there is over, after the previous one by at least
    /// [`RIPPLE_GAP_MS`]. Counted with no motion too, but not drawn.
    pub fn press(&mut self, now_ms: u64) {
        if self.at.is_none() {
            return;
        }
        self.presses += 1;
        if self.still {
            return;
        }
        let end = self.glide_end(now_ms);
        let start = self
            .ripples
            .last()
            .map_or(end, |last| end.max(last + RIPPLE_GAP_MS));
        self.ripples.push(start);
    }

    /// Gone at once (the turn ended, the person took over, the page went out of sight): the next point comes in from
    /// the right edge.
    pub fn hide(&mut self) {
        *self = Self {
            presses: self.presses,
            moves: self.moves,
            still: self.still,
            ..Self::default()
        };
    }

    /// What to draw at `now_ms`, None when nothing is. A finished glide and finished ripples are let go of here.
    pub fn frame(&mut self, now_ms: u64) -> Option<CursorFrame> {
        if self.glide.is_some_and(|g| now_ms >= g.start_ms + GLIDE_MS) {
            self.glide = None;
        }
        self.ripples.retain(|s| now_ms < s + RIPPLE_MS);
        let at = self.position(now_ms)?;
        let ripples = self
            .ripples
            .iter()
            .filter(|s| **s <= now_ms)
            .map(|s| (now_ms - s) as f32 / RIPPLE_MS as f32)
            .collect();
        Some(CursorFrame { at, ripples })
    }

    /// Is something moving (a glide, a ripple), so the window must draw again soon?
    pub fn needs_tick(&self, now_ms: u64) -> bool {
        self.at.is_some()
            && (self.glide.is_some_and(|g| now_ms < g.start_ms + GLIDE_MS)
                || self.ripples.iter().any(|s| now_ms < s + RIPPLE_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point {
            x,
            y,
            vp_w: 800.0,
            vp_h: 500.0,
        }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
    }

    #[test]
    fn a_first_point_comes_in_from_the_right_edge_s_middle() {
        let mut c = AgentCursor::default();
        assert!(!c.shown());
        assert_eq!(c.frame(0), None);
        assert_eq!(c.point(p(100.0, 50.0), 1_000), GLIDE_MS);
        let f = c.frame(1_000).unwrap();
        assert!(close(f.at, p(799.0, 250.0)), "{:?}", f.at);
        assert!(f.ripples.is_empty());
        assert!(c.needs_tick(1_000));
        assert_eq!(c.frame(1_000 + GLIDE_MS).unwrap().at, p(100.0, 50.0));
        assert!(!c.needs_tick(1_000 + GLIDE_MS), "nothing moves");
        assert_eq!(c.moves(), 1);
    }

    #[test]
    fn a_glide_rushes_out_on_the_open_curve_for_its_time() {
        let mut c = AgentCursor::default();
        c.set_still(true);
        c.point(p(0.0, 0.0), 0);
        c.set_still(false);
        assert_eq!(c.point(p(300.0, 400.0), 1_000), GLIDE_MS);
        assert_eq!(c.frame(1_000).unwrap().at, p(0.0, 0.0), "from where it was");
        // A third of the time in, most of the way (cubic-bezier(.25, .8, .3, 1)).
        let early = c.frame(1_000 + GLIDE_MS / 3).unwrap().at;
        assert!(early.x > 0.7 * 300.0 && early.x < 300.0, "{early:?}");
        assert!(c.needs_tick(1_000 + GLIDE_MS - 1));
        assert_eq!(c.frame(1_000 + GLIDE_MS).unwrap().at, p(300.0, 400.0));
        assert_eq!(c.point(p(300.0, 400.0), 2_000), 0, "already there");
        // A new target mid-glide starts from where the pointer is drawn, not where it was going.
        c.point(p(0.0, 0.0), 3_000);
        let mid = c.frame(3_000 + GLIDE_MS / 2).unwrap().at;
        c.point(p(50.0, 0.0), 3_000 + GLIDE_MS / 2);
        assert!(close(c.frame(3_000 + GLIDE_MS / 2).unwrap().at, mid));
    }

    #[test]
    fn a_new_viewport_or_a_hide_comes_in_from_the_edge_again() {
        let mut c = AgentCursor::default();
        c.point(p(100.0, 100.0), 0);
        c.frame(GLIDE_MS);
        let other = Point {
            vp_w: 900.0,
            ..p(300.0, 300.0)
        };
        c.point(other, 1_000);
        assert!(close(
            c.frame(1_000).unwrap().at,
            Point {
                x: 899.0,
                y: 250.0,
                ..other
            }
        ));
        c.hide();
        assert!(!c.shown());
        c.point(p(10.0, 10.0), 2_000);
        assert!(close(c.frame(2_000).unwrap().at, p(799.0, 250.0)));
    }

    #[test]
    fn with_no_motion_the_pointer_is_placed_at_once_and_shows_no_ripple() {
        let mut c = AgentCursor::default();
        c.set_still(true);
        assert_eq!(c.point(p(0.0, 0.0), 0), 0, "placed, no wait");
        assert_eq!(c.point(p(300.0, 400.0), 100), 0);
        assert_eq!(c.frame(100).unwrap().at, p(300.0, 400.0));
        c.press(100);
        assert_eq!(c.presses(), 1, "counted");
        assert!(c.frame(100).unwrap().ripples.is_empty(), "not drawn");
        assert!(!c.needs_tick(100));
    }

    #[test]
    fn a_ripple_starts_when_the_glide_ends_and_is_gone_after_its_time() {
        let mut c = AgentCursor::default();
        c.press(0);
        assert_eq!(c.presses(), 0, "no pointer, no ripple");
        c.point(p(10.0, 10.0), 0);
        c.press(0);
        assert!(
            c.frame(GLIDE_MS - 1).unwrap().ripples.is_empty(),
            "not during the glide"
        );
        assert_eq!(c.frame(GLIDE_MS).unwrap().ripples, [0.0]);
        let half = c.frame(GLIDE_MS + RIPPLE_MS / 2).unwrap().ripples[0];
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert!(c.needs_tick(GLIDE_MS + 1));
        assert!(c.frame(GLIDE_MS + RIPPLE_MS).unwrap().ripples.is_empty());
        assert!(!c.needs_tick(GLIDE_MS + RIPPLE_MS));
        assert_eq!(c.presses(), 1);
    }

    #[test]
    fn a_double_click_ripples_twice_one_after_the_other() {
        let mut c = AgentCursor::default();
        c.place(p(10.0, 10.0));
        c.press(10);
        c.press(14);
        assert_eq!(c.presses(), 2);
        assert_eq!(
            c.frame(20).unwrap().ripples.len(),
            1,
            "the second waits its turn"
        );
        assert_eq!(c.frame(10 + RIPPLE_GAP_MS).unwrap().ripples.len(), 2);
    }

    #[test]
    fn a_hide_is_immediate_and_keeps_the_counts() {
        let mut c = AgentCursor::default();
        c.place(p(10.0, 10.0));
        c.press(0);
        c.hide();
        assert!(!c.shown());
        assert_eq!(c.frame(1), None);
        assert!(!c.needs_tick(1));
        assert_eq!(c.presses(), 1, "the count is kept");
        c.place(p(300.0, 300.0));
        assert!(c.frame(5).unwrap().ripples.is_empty());
    }
}
