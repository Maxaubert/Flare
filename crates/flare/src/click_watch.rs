//! Clicks that did nothing (rule 2046).
//!
//! A left click after which none of the window's own handlers ran leaves one `click-dead` crumb: the area it landed in
//! as a fixed word, its place in the window, how often it was tried there, and the handler that was dropped because the
//! app was busy, when that is what happened. Nothing typed and no text of the screen is ever part of it.
//!
//! What the window's markup does by itself (the keys go to a field) runs no handler and is counted as nothing, so one
//! line alone proves little: a click that is tried again on the same spot (`n`) does.

use std::time::{Duration, Instant};

/// A press that moved further than this (logical px) is a drag, not a click.
const SLOP: f32 = 4.0;
/// A press held longer than this is no click.
const HELD: Duration = Duration::from_millis(700);
/// How long after the release a click may still show an effect.
pub const SETTLE: Duration = Duration::from_millis(250);
/// A dead click this soon after one on the same spot is the same try again.
const AGAIN: Duration = Duration::from_secs(3);
/// How far (logical px) two tries on the same spot may lie apart.
const SAME_SPOT: f32 = 12.0;

/// What ran on the UI thread so far, read before a click and after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ran {
    /// Handlers that ran (`diag_ctl::acts`).
    pub acts: u64,
    /// Handlers dropped because the app was busy (`diag_ctl::losses`).
    pub losses: u64,
}

/// The areas of the window, in logical px, as the window reports them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Areas {
    pub overlay: bool,
    pub settings: bool,
    pub sidebar_w: f32,
    pub panel: bool,
    pub drawer: bool,
    pub drawer_top: f32,
    pub grid: (f32, f32),
    pub grid_right: f32,
}

impl Areas {
    /// The area at (x, y), as a fixed word.
    pub fn at(&self, x: f32, y: f32) -> &'static str {
        if self.settings {
            "settings"
        } else if self.overlay {
            "overlay"
        } else if x < self.sidebar_w {
            "sidebar"
        } else if y < self.grid.1 {
            "top"
        } else if self.panel && x >= self.grid_right {
            "panel"
        } else if self.drawer && y >= self.drawer_top {
            "drawer"
        } else if x >= self.grid.0 && x < self.grid_right {
            "terminal"
        } else {
            "edge"
        }
    }
}

/// A finished click, to be judged [`SETTLE`] later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    pub x: f32,
    pub y: f32,
    pub area: &'static str,
    before: Ran,
}

/// A click that did nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dead {
    pub click: Click,
    /// The app was busy and dropped the click's handler.
    pub busy: bool,
    /// Which try on this spot it was, from 1.
    pub n: u32,
}

#[derive(Default)]
pub struct ClickWatch {
    down: Option<(Click, Instant)>,
    last: Option<(f32, f32, Instant, u32)>,
}

impl ClickWatch {
    /// The left button went down, before the window's handlers hear it.
    pub fn press(&mut self, x: f32, y: f32, area: &'static str, before: Ran, now: Instant) {
        // A plain click in a terminal does nothing by design.
        self.down =
            (area != "terminal" && area != "drawer").then_some((Click { x, y, area, before }, now));
    }

    /// The left button came up: the click to judge, when it was one.
    pub fn release(&mut self, x: f32, y: f32, now: Instant) -> Option<Click> {
        let (c, at) = self.down.take()?;
        let still = (x - c.x).abs() <= SLOP && (y - c.y).abs() <= SLOP;
        (still && now.duration_since(at) <= HELD).then_some(c)
    }

    /// [`SETTLE`] after the release: the click, when nothing answered it.
    pub fn judge(&mut self, c: Click, after: Ran, now: Instant) -> Option<Dead> {
        if after.acts != c.before.acts {
            self.last = None;
            return None;
        }
        let n = self
            .last
            .filter(|(x, y, at, _)| {
                (x - c.x).abs() <= SAME_SPOT
                    && (y - c.y).abs() <= SAME_SPOT
                    && now.duration_since(*at) <= AGAIN
            })
            .map_or(1, |l| l.3.saturating_add(1));
        self.last = Some((c.x, c.y, now, n));
        Some(Dead {
            click: c,
            busy: after.losses != c.before.losses,
            n,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(acts: u64, losses: u64) -> Ran {
        Ran { acts, losses }
    }

    fn click(w: &mut ClickWatch, x: f32, now: Instant) -> Option<Click> {
        w.press(x, 20.0, "sidebar", ran(5, 0), now);
        w.release(x + 1.0, 20.0, now + Duration::from_millis(80))
    }

    #[test]
    fn a_click_that_a_handler_answered_is_not_dead() {
        let (mut w, t) = (ClickWatch::default(), Instant::now());
        let c = click(&mut w, 10.0, t).unwrap();
        assert_eq!(w.judge(c, ran(6, 0), t), None);
    }

    #[test]
    fn a_click_nothing_answered_is_dead_and_counts_the_tries_on_its_spot() {
        let (mut w, t) = (ClickWatch::default(), Instant::now());
        let mut tries = Vec::new();
        for (x, s) in [(10.0, 0), (12.0, 1), (80.0, 2), (80.0, 9)] {
            let at = t + Duration::from_secs(s);
            let c = click(&mut w, x, at).unwrap();
            let d = w.judge(c, ran(5, 0), at).unwrap();
            assert!(!d.busy);
            tries.push(d.n);
        }
        assert_eq!(tries, [1, 2, 1, 1]);
    }

    #[test]
    fn a_click_whose_handler_was_dropped_says_busy() {
        let (mut w, t) = (ClickWatch::default(), Instant::now());
        let c = click(&mut w, 10.0, t).unwrap();
        assert!(w.judge(c, ran(5, 1), t).unwrap().busy);
    }

    #[test]
    fn a_drag_a_long_press_and_a_click_in_a_terminal_are_not_judged() {
        let (mut w, t) = (ClickWatch::default(), Instant::now());
        w.press(10.0, 10.0, "sidebar", ran(0, 0), t);
        assert!(w.release(30.0, 10.0, t).is_none());
        w.press(10.0, 10.0, "sidebar", ran(0, 0), t);
        assert!(w.release(10.0, 10.0, t + Duration::from_secs(1)).is_none());
        w.press(10.0, 10.0, "terminal", ran(0, 0), t);
        assert!(w.release(10.0, 10.0, t).is_none());
        assert!(w.release(10.0, 10.0, t).is_none(), "no press before it");
    }

    #[test]
    fn every_area_has_its_word() {
        let a = Areas {
            sidebar_w: 200.0,
            panel: true,
            drawer: true,
            drawer_top: 500.0,
            grid: (210.0, 40.0),
            grid_right: 800.0,
            ..Areas::default()
        };
        assert_eq!(a.at(100.0, 300.0), "sidebar");
        assert_eq!(a.at(400.0, 10.0), "top");
        assert_eq!(a.at(900.0, 300.0), "panel");
        assert_eq!(a.at(400.0, 600.0), "drawer");
        assert_eq!(a.at(400.0, 300.0), "terminal");
        assert_eq!(a.at(205.0, 300.0), "edge");
        assert_eq!(Areas { overlay: true, ..a }.at(100.0, 300.0), "overlay");
        let settings = Areas {
            overlay: true,
            settings: true,
            ..a
        };
        assert_eq!(settings.at(100.0, 300.0), "settings");
    }
}
