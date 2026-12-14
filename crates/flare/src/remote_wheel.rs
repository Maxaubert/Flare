//! The mouse wheel of a remote tab, at this machine's speed (rule 1616).
//!
//! Claude Code in full screen mode owns the mouse and scrolls itself, by a curve that differs by the system it runs
//! on: on Windows a slow notch is 3 rows and quick ones speed up to 36; on a Mac a wheel report is 1 row and only
//! reports closer than about 36 ms speed up, to 6. In a remote tab it runs on the host, so a wheel turned on a PC
//! scrolled a Mac's session by the Mac's curve, 3 to 17 times slower than a tab beside it.
//!
//! [`WheelPace`] turns the notches of such a tab into the rows Claude on Windows would scroll ([`PcCurve`]), and those
//! rows into the wheel reports the Mac's Claude turns back into them ([`reports_for`]): one burst a call, the calls
//! far enough apart that the Mac never chains two ([`CALL_GAP`]). Only counts change: each report is still one
//! checked mouse intent (rule 1317), so any host that takes those works, and nothing on the host changes.
//!
//! The numbers are measured from the real Claude Code 2.1.346 on both systems (2026-12-14, a made-up transcript, rows
//! counted on its screen). They are its internals: a later version may change them, and then they are measured again.

use flare_tabs::tabs::Os;
use flare_term::handle::{RemoteIntent, RemoteMouse, RemoteMouseAct};
use std::time::{Duration, Instant};

/// The least time from the answer of a call with wheel reports to the next one: the Mac's Claude chains two bursts
/// that come within about 36 ms into one longer, faster burst.
pub const CALL_GAP: Duration = Duration::from_millis(45);

/// The most wheel reports one call carries (measured up to here); the rest waits for the next call.
pub const CALL_REPORTS: usize = 100;

/// Notches farther apart than this start again from a slow notch.
const PC_REST: Duration = Duration::from_millis(80);
/// Notches closer than this are one turn read in pieces: a row each, no speed.
const PC_SAME: Duration = Duration::from_millis(5);
const PC_SLOW: f64 = 3.0;
const PC_FAST: f64 = 36.0;
const PC_STEP: f64 = 7.0;
const PC_HALF_LIFE_MS: f64 = 150.0;

const MAC_STEP: f64 = 0.3;
const MAC_FAST: f64 = 6.0;

/// Pure: whether a remote tab's wheel is turned into the rows of this machine. Only a PC that shows a Mac's Claude:
/// any other program (vim, less, tmux) reads a report as one notch on every system. Until the host has said what runs
/// in the tab, and with a host that never says it, every notch stays one report.
pub fn applies(viewer_is_pc: bool, host: Option<Os>, agent: Option<&str>) -> bool {
    viewer_is_pc && host == Some(Os::Mac) && agent == Some("claude")
}

/// Claude Code's wheel curve on Windows: the rows each notch scrolls, from the time since the one before.
#[derive(Default)]
struct PcCurve {
    /// Up or down, and when: the notch before.
    last: Option<(bool, Instant)>,
    speed: f64,
    /// The part of a row not scrolled yet.
    part: f64,
}

impl PcCurve {
    fn rows(&mut self, up: bool, at: Instant) -> i64 {
        let gap = self
            .last
            .filter(|(was_up, _)| *was_up == up)
            .map(|(_, t)| at.saturating_duration_since(t))
            .filter(|g| *g <= PC_REST);
        self.last = Some((up, at));
        match gap {
            None => {
                self.speed = PC_SLOW;
                self.part = 0.0;
            }
            Some(g) if g < PC_SAME => return 1,
            Some(g) => {
                let m = 0.5f64.powf(g.as_secs_f64() * 1000.0 / PC_HALF_LIFE_MS);
                self.speed = (1.0 + (self.speed - 1.0) * m + PC_STEP * m).min(PC_FAST);
            }
        }
        let owed = self.speed + self.part;
        self.part = owed.fract();
        owed.trunc() as i64
    }
}

/// Pure: the most wheel reports, at most [`CALL_REPORTS`], that scroll the Mac's Claude by no more than `rows` when
/// they come in one burst that starts at `speed` (1 from rest); the rows they scroll, and the speed after them.
fn reports_for(rows: i64, mut speed: f64) -> (usize, i64, f64) {
    let (mut reports, mut done) = (0, 0);
    while reports < CALL_REPORTS && done + speed as i64 <= rows {
        done += speed as i64;
        reports += 1;
        speed = (speed + MAC_STEP).min(MAC_FAST);
    }
    (reports, done, speed)
}

pub fn is_wheel(i: &RemoteIntent) -> bool {
    matches!(i, RemoteIntent::Mouse(m) if matches!(m.act, RemoteMouseAct::WheelUp | RemoteMouseAct::WheelDown))
}

/// Turns a remote tab's notches into the host's wheel reports: the rows owed add up, and go a burst a call.
#[derive(Default)]
pub struct WheelPace {
    curve: PcCurve,
    /// Rows not sent yet; above zero is up. Up and down cancel out, as they do on the screen.
    owed: i64,
    /// The last notch's event: the cell the reports name.
    notch: Option<RemoteMouse>,
    /// When the last call with wheel reports was answered.
    last: Option<Instant>,
    /// The Mac's speed after the last burst: one that cannot wait out [`CALL_GAP`] goes on from it.
    speed: f64,
}

impl WheelPace {
    /// What to send now of `typed` (typed at `at`, one time each), and of the rows owed before it. With `on` false
    /// the typing goes as it is. A motion never waits and never hurries the rows; a key, a click or text takes the
    /// rows owed with it, before it, so the order stays; when the Mac would chain them to the last burst, they are
    /// counted as that burst going on, so never more rows go than are owed.
    pub fn pace(
        &mut self,
        typed: Vec<RemoteIntent>,
        at: &[Instant],
        now: Instant,
        on: bool,
    ) -> Vec<RemoteIntent> {
        if !on {
            self.clear();
            return typed;
        }
        let mut rested = self.until_rest(now).is_zero();
        let mut out = Vec::new();
        for (n, i) in typed.into_iter().enumerate() {
            match i {
                RemoteIntent::Mouse(m) if is_wheel(&i) => {
                    let up = m.act == RemoteMouseAct::WheelUp;
                    let rows = self.curve.rows(up, at.get(n).copied().unwrap_or(now));
                    self.owed += if up { rows } else { -rows };
                    self.notch = Some(m);
                }
                RemoteIntent::Mouse(m) if m.is_motion() => out.push(i),
                _ => {
                    if self.owed != 0 {
                        self.burst(&mut out, rested);
                        rested = false;
                    }
                    // A few rows may be left that no burst gives: they never land after the key.
                    self.owed = 0;
                    out.push(i);
                }
            }
        }
        if self.owed != 0 && rested {
            self.burst(&mut out, true);
        }
        out
    }

    fn burst(&mut self, out: &mut Vec<RemoteIntent>, rested: bool) {
        let Some(mut m) = self.notch else { return };
        let from = if rested { 1.0 } else { self.speed.max(1.0) };
        let (reports, rows, speed) = reports_for(self.owed.abs(), from);
        self.speed = speed;
        m.act = if self.owed > 0 {
            RemoteMouseAct::WheelUp
        } else {
            RemoteMouseAct::WheelDown
        };
        self.owed -= self.owed.signum() * rows;
        out.extend(std::iter::repeat_n(RemoteIntent::Mouse(m), reports));
    }

    /// A call with wheel reports was answered.
    pub fn sent(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// How long until the rows owed may go, when there are any.
    pub fn due(&self, now: Instant) -> Option<Duration> {
        (self.owed != 0).then(|| self.until_rest(now))
    }

    /// How long until the Mac takes a burst as a new one.
    fn until_rest(&self, now: Instant) -> Duration {
        self.last.map_or(Duration::ZERO, |t| {
            (t + CALL_GAP).saturating_duration_since(now)
        })
    }

    /// The link went down, or the tab's wheel goes as it is: what is owed is dropped.
    pub fn clear(&mut self) {
        self.owed = 0;
        self.curve = PcCurve::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: RemoteMouseAct = RemoteMouseAct::WheelUp;
    const DOWN: RemoteMouseAct = RemoteMouseAct::WheelDown;

    fn mouse(act: RemoteMouseAct) -> RemoteIntent {
        RemoteIntent::Mouse(RemoteMouse {
            act,
            button: None,
            col: 19,
            row: 14,
            mods: Default::default(),
        })
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// The wheel reports in `sent`, up above zero.
    fn net(sent: &[RemoteIntent]) -> i64 {
        sent.iter()
            .map(|i| match i {
                RemoteIntent::Mouse(m) if m.act == UP => 1,
                RemoteIntent::Mouse(m) if m.act == DOWN => -1,
                _ => 0,
            })
            .sum()
    }

    fn pc_rows(gap: u64, notches: u64) -> i64 {
        let t = Instant::now();
        let mut c = PcCurve::default();
        (0..notches).map(|n| c.rows(true, t + ms(n * gap))).sum()
    }

    /// A burst from rest for `rows`: its reports and the rows they scroll.
    fn burst_of(rows: i64) -> (usize, i64) {
        let (reports, done, _) = reports_for(rows, 1.0);
        (reports, done)
    }

    /// What the Mac's Claude scrolls for `reports` at once.
    fn mac_rows(reports: i64) -> i64 {
        let (mut speed, mut rows) = (1.0f64, 0);
        for _ in 0..reports.abs() {
            rows += speed as i64;
            speed = (speed + MAC_STEP).min(MAC_FAST);
        }
        rows * reports.signum()
    }

    /// Plays `notches` (when, up) through the pace as the link does, a call taking `call` ms: each call with wheel
    /// reports as (when it was answered, its reports).
    fn play(notches: &[(u64, bool)], call: u64) -> Vec<(u64, i64)> {
        let t = Instant::now();
        let mut p = WheelPace::default();
        let (mut now, mut next, mut calls) = (0, 0, Vec::new());
        while next < notches.len() || p.owed != 0 {
            let due: Vec<_> = notches[next..]
                .iter()
                .take_while(|(at, _)| *at <= now)
                .collect();
            next += due.len();
            let at: Vec<Instant> = due.iter().map(|(at, _)| t + ms(*at)).collect();
            let typed = due
                .iter()
                .map(|(_, up)| mouse(if *up { UP } else { DOWN }))
                .collect();
            let sent = p.pace(typed, &at, t + ms(now), true);
            if sent.is_empty() {
                now += 1;
            } else {
                now += call;
                p.sent(t + ms(now));
                calls.push((now, net(&sent)));
            }
        }
        calls
    }

    fn spin(gap: u64, notches: u64) -> Vec<(u64, bool)> {
        (0..notches).map(|n| (n * gap, true)).collect()
    }

    /// Rule 1616: the rows measured from Claude Code 2.1.346 on Windows, by gap and number of notches.
    #[test]
    fn the_pc_curve_gives_the_rows_measured_on_windows() {
        for (gap, notches, rows) in [
            (200, 1, 3),
            (200, 10, 30),
            (100, 10, 30),
            (75, 12, 164),
            (50, 10, 170),
            (50, 20, 438),
            (50, 30, 717),
            (30, 10, 219),
            (30, 30, 939),
            (15, 10, 249),
            (15, 30, 969),
            (0, 10, 12),
        ] {
            assert_eq!(pc_rows(gap, notches), rows, "{notches} notches {gap} ms");
        }
    }

    /// Rule 1616: the rows measured from Claude Code 2.1.346 on a Mac for a burst of reports, and the burst for rows.
    #[test]
    fn a_burst_is_the_reports_the_macs_curve_turns_into_the_rows() {
        for (reports, rows) in [
            (1, 1),
            (3, 3),
            (4, 4),
            (5, 6),
            (6, 8),
            (7, 10),
            (8, 13),
            (10, 19),
            (12, 26),
            (15, 39),
            (20, 67),
            (30, 127),
            (60, 307),
            (100, 547),
        ] {
            assert_eq!(burst_of(rows), (reports, rows));
            assert_eq!(mac_rows(reports as i64), rows);
        }
        assert_eq!(burst_of(0), (0, 0));
        assert_eq!(burst_of(5), (4, 4), "never more rows than asked");
        assert_eq!(burst_of(10_000), (100, 547), "one call's most");
    }

    /// Rule 1616: at any speed the Mac's Claude ends where one on this PC would, however slow the calls are, and no
    /// two bursts come close enough for the Mac to chain them.
    #[test]
    fn a_macs_claude_scrolls_the_rows_one_on_this_pc_would() {
        for call in [1, 15, 30, 60] {
            for (gap, rows) in [
                (200, 30),
                (100, 30),
                (75, 129),
                (50, 170),
                (30, 219),
                (15, 249),
            ] {
                let calls = play(&spin(gap, 10), call);
                let got: i64 = calls.iter().map(|(_, k)| mac_rows(*k)).sum();
                assert_eq!(got, rows, "gap {gap}, calls of {call} ms: {calls:?}");
                assert!(calls.windows(2).all(|w| w[1].0 - w[0].0 >= 45), "{calls:?}");
            }
        }
    }

    #[test]
    fn the_first_notch_goes_at_once_and_a_slow_one_is_three_reports() {
        assert_eq!(play(&spin(0, 1), 15), vec![(15, 3)]);
        assert_eq!(play(&spin(200, 2), 15), vec![(15, 3), (215, 3)]);
    }

    /// Up and then the same down ends where it began.
    #[test]
    fn a_turn_back_ends_where_it_began() {
        for gap in [15, 30, 50, 100] {
            let mut n = spin(gap, 10);
            let end = n[9].0 + 60;
            n.extend((0..10).map(|i| (end + i * gap, false)));
            let got: i64 = play(&n, 30).iter().map(|(_, k)| mac_rows(*k)).sum();
            assert_eq!(got, 0, "gap {gap}");
        }
    }

    /// A key never waits: the rows owed go before it in the same call, and none after it.
    #[test]
    fn a_key_takes_the_rows_owed_with_it_and_a_motion_does_not() {
        let t = Instant::now();
        let mut p = WheelPace::default();
        p.sent(t);
        assert!(p.pace(vec![mouse(UP)], &[t], t, true).is_empty());
        let motion = mouse(RemoteMouseAct::Motion);
        assert_eq!(
            p.pace(vec![motion.clone()], &[t], t, true),
            vec![motion],
            "a motion goes alone"
        );
        assert_eq!(p.due(t), Some(CALL_GAP));
        let key = RemoteIntent::Text("a".into());
        assert_eq!(
            p.pace(vec![key.clone()], &[t], t, true),
            vec![mouse(UP), mouse(UP), mouse(UP), key]
        );
        assert_eq!(p.due(t), None);
    }

    /// Rule 1616: a key right after a burst takes the rows owed at once, and the Mac chains them to that burst (two of
    /// ten reports under 36 ms apart were measured as 67 rows, not 38): the two together never pass the rows wanted.
    #[test]
    fn a_key_right_after_a_burst_never_scrolls_past_the_rows_owed() {
        let t = Instant::now();
        let mut p = WheelPace::default();
        let spin: Vec<Instant> = (0..10).map(|n| t + ms(n * 15)).collect();
        let first = net(&p.pace(vec![mouse(UP); 10], &spin, spin[9], true));
        p.sent(spin[9]);
        let at = spin[9] + ms(15);
        let key = RemoteIntent::Text("a".into());
        let second = p.pace(vec![mouse(UP), key.clone()], &[at, at], at, true);
        assert_eq!(second.last(), Some(&key));
        assert!(net(&second) > 0, "the notch still goes");
        let (rows, wanted) = (mac_rows(first + net(&second)), pc_rows(15, 11));
        assert!(rows <= wanted, "{rows} rows, {wanted} wanted");
        assert!(rows > wanted - 6, "{rows} rows, {wanted} wanted");
    }

    /// Rule 1616: a take with a key in it gives one burst, before the key: what is turned after it waits for the next
    /// call, or the Mac would chain the two.
    #[test]
    fn notches_after_a_key_in_one_take_wait_for_the_next_call() {
        let t = Instant::now();
        let mut p = WheelPace::default();
        let key = RemoteIntent::Text("a".into());
        let typed = vec![mouse(UP), key.clone(), mouse(UP)];
        let at = [t, t + ms(100), t + ms(200)];
        assert_eq!(
            p.pace(typed, &at, t + ms(200), true),
            vec![mouse(UP), mouse(UP), mouse(UP), key]
        );
        p.sent(t + ms(210));
        assert_eq!(p.due(t + ms(210)), Some(CALL_GAP));
        assert_eq!(
            p.pace(Vec::new(), &[], t + ms(255), true),
            vec![mouse(UP); 3]
        );
    }

    /// Off, every notch is one report as before, and nothing owed from before it stays.
    #[test]
    fn off_the_typing_goes_as_it_is_and_nothing_is_owed() {
        let t = Instant::now();
        let mut p = WheelPace::default();
        p.sent(t);
        assert!(p.pace(vec![mouse(UP)], &[t], t, true).is_empty());
        let typed = vec![mouse(UP), mouse(DOWN), RemoteIntent::Text("a".into())];
        assert_eq!(p.pace(typed.clone(), &[t; 3], t, false), typed);
        assert_eq!(p.due(t), None);
    }

    #[test]
    fn only_a_pc_showing_a_macs_claude_turns_the_wheel() {
        assert!(applies(true, Some(Os::Mac), Some("claude")));
        assert!(!applies(false, Some(Os::Mac), Some("claude")));
        assert!(!applies(true, Some(Os::Pc), Some("claude")));
        assert!(!applies(true, None, Some("claude")), "an older host");
        assert!(!applies(true, Some(Os::Mac), Some("codex")));
        assert!(!applies(true, Some(Os::Mac), None));
    }
}
