//! Rule 1528: the agent marks come back on their own. Each test makes one way the mark clock got stuck under load
//! (Max, 2026-12-11: "agent animations have stopped once again ... the animations need to restart on their own")
//! and drives the real frame timer and the watchdog through the harness's Slint clock, never `mark_frame_now`.

use flare_agent::mark_motion::{ClockHeal, WATCHDOG_MS};

use super::*;
use flare_settings::term_prefs::set_dev_preview;

/// A tab whose agent is working, with the mark clock running at controller time 1000.
fn working() -> Fx {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    f.clock.set(1000);
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.row(0).mark_state == 1);
    assert!(f.clock_running());
    f.settle();
    f
}

impl Fx {
    /// Waits until the controller's own tick has nothing pending and stopped, as it does in Flare a moment after an
    /// agent starts: its `on_minimised` call would otherwise hide every stuck path below.
    fn settle(&self) {
        for _ in 0..100 {
            if !self.ctl.borrow().timer_running() {
                return;
            }
            self.step(100);
        }
        panic!("the controller's tick never went idle");
    }

    /// Moves both clocks (the controller's and Slint's, which runs the timers) on by `ms`.
    fn step(&self, ms: u64) {
        self.clock.set(self.clock.get() + ms);
        self.h.advance(ms);
    }

    /// Whether the spinner turns within `ms`: two frames in a row that differ, with the frame timer running.
    /// Steps of 130 ms never land on a whole turn twice in a row.
    fn turns_within(&self, ms: u64) -> bool {
        let mut last = self.motion().1;
        let mut waited = 0;
        while waited < ms {
            self.step(130);
            waited += 130;
            let now = self.motion().1;
            if self.clock_running() && !self.motion().0 && now != last {
                return true;
            }
            last = now;
        }
        false
    }
}

/// The lead: the frame timer saw the window go down and paused the marks, but the controller never heard the
/// minimise (Slint updates its minimised state after the window hook ran, so a geometry event reads the old
/// one). After the restore the pause was never lifted and the clock read the same instant forever.
#[test]
fn a_minimise_the_controller_never_heard_does_not_freeze_the_marks() {
    let f = working();
    f.h.comp.window().set_minimized(true);
    assert!(crate::window::is_minimised(f.h.comp.window()));
    f.step(20);
    f.step(20);
    f.h.comp.window().set_minimized(false);
    assert!(
        f.turns_within(2 * WATCHDOG_MS + 500),
        "the marks move again after a restore nobody told the controller about"
    );
}

/// The other half: the controller heard the minimise but not the restore. The frame timer stood stopped and every
/// refresh kept it stopped.
#[test]
fn a_restore_the_controller_never_heard_does_not_hold_the_marks() {
    let f = working();
    f.ctl.borrow_mut().on_minimised(true);
    assert!(!f.clock_running());
    // The window itself is up (it never went down in the harness): only the controller's belief is wrong.
    assert!(!crate::window::is_minimised(f.h.comp.window()));
    f.ctl.borrow_mut().refresh();
    assert!(
        f.turns_within(2 * WATCHDOG_MS + 500),
        "the watchdog reads the window again and the marks move"
    );
    assert!(!f.ctl.borrow().marks_paused());
}

/// Windows' "Animation effects" switch went off (a game, a booster, a low-resource moment) and came back on with
/// no refresh to read it again: the marks stood still until something else refreshed.
#[test]
fn the_effects_switch_coming_back_on_restarts_the_marks() {
    let f = working();
    let on = Rc::new(Cell::new(true));
    let src = Rc::clone(&on);
    f.ctl
        .borrow_mut()
        .set_animations_source(Rc::new(move || src.get()));
    on.set(false);
    f.ctl.borrow_mut().refresh();
    assert!(!f.clock_running(), "switch off: the marks stand still");
    assert!(f.motion().0);
    // Still off: the watchdog leaves it standing.
    for _ in 0..3 {
        f.step(WATCHDOG_MS);
    }
    assert!(
        !f.clock_running(),
        "the watchdog never wakes a clock that should stand"
    );
    assert!(f.motion().0);
    on.set(true);
    assert!(
        f.turns_within(2 * WATCHDOG_MS + 500),
        "the switch is read again without a refresh"
    );
}

/// The frame timer stopped (or was never restarted) while the marks should move: the watchdog starts it again and
/// says so in the log.
#[test]
fn a_stopped_frame_timer_is_started_again_and_the_heal_is_noted() {
    let f = working();
    f.ctl.borrow_mut().stop_mark_timer_for_test();
    assert!(!f.clock_running());
    assert!(
        f.turns_within(2 * WATCHDOG_MS + 500),
        "the watchdog restarts the frame timer"
    );
    assert_eq!(
        f.ctl.borrow().mark_heals().last().copied(),
        Some(ClockHeal::Stopped)
    );
}

/// The frame timer still runs but its callbacks stopped (a timer starved under load): no frame for a whole beat.
/// The watchdog starts it again, says so in the log, and the marks turn again.
#[test]
fn a_starved_frame_timer_is_started_again_and_the_heal_is_noted() {
    let f = working();
    // Two beats with frames, so the watchdog has seen the timer run.
    for _ in 0..2 {
        f.step(WATCHDOG_MS);
    }
    assert!(f.ctl.borrow().mark_heals().is_empty());
    f.ctl.borrow_mut().starve_mark_timer_for_test();
    assert!(f.clock_running(), "the timer runs but draws nothing");
    assert!(
        f.turns_within(3 * WATCHDOG_MS + 500),
        "the watchdog restarts a timer that drew no frame for a beat"
    );
    assert_eq!(
        f.ctl.borrow().mark_heals().last().copied(),
        Some(ClockHeal::Stalled)
    );
}

/// The watchdog costs nothing while nothing moves: it runs only while a mark would move, and a clock in step is
/// never "healed".
#[test]
fn the_watchdog_runs_only_while_something_would_move_and_leaves_a_good_clock_alone() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    assert!(!f.ctl.borrow().mark_watchdog_running(), "idle: no watchdog");
    f.clock.set(1000);
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.row(0).mark_state == 1);
    assert!(f.ctl.borrow().mark_watchdog_running());
    for _ in 0..200 {
        f.step(16);
    }
    for _ in 0..4 {
        f.step(WATCHDOG_MS);
    }
    assert!(f.clock_running());
    assert!(
        f.ctl.borrow().mark_heals().is_empty(),
        "a ticking clock is left alone: {:?}",
        f.ctl.borrow().mark_heals()
    );
    // Minimised for real: the watchdog keeps watching (a restore must be heard) but the marks stand.
    f.ctl.borrow_mut().on_minimised(true);
    f.h.comp.window().set_minimized(true);
    for _ in 0..3 {
        f.step(WATCHDOG_MS);
    }
    assert!(!f.clock_running(), "a minimised window moves no mark");
    assert!(f.ctl.borrow().mark_heals().is_empty());
    f.h.comp.window().set_minimized(false);
    f.ctl.borrow_mut().on_minimised(false);
    f.say("C:\\a", OSC_DONE);
    f.pump_until("finished", |f| f.row(0).mark_state == 3);
    assert!(!f.clock_running());
    assert!(
        !f.ctl.borrow().mark_watchdog_running(),
        "nothing moves: the watchdog stops too"
    );
}

/// macOS: a window wholly covered (or on another Space) draws no mark frames, and the watchdog does not "heal" the
/// standing clock. The marks move again when the window shows.
#[test]
fn a_covered_window_draws_no_mark_frames_and_moves_again_when_shown() {
    let f = working();
    let before = f.ctl.borrow().mark_frames();
    for _ in 0..50 {
        f.step(20);
    }
    let open = f.ctl.borrow().mark_frames() - before;
    eprintln!("mark frames in one second: shown {open}");
    assert!(open > 20, "{open} frames in a second while shown");
    // Ignored under `--e2e`, as these windows are: the clock goes on.
    f.ctl.borrow_mut().on_occluded(true);
    assert!(f.clock_running());
    f.occlude(true);
    assert!(!f.clock_running());
    let before = f.ctl.borrow().mark_frames();
    for _ in 0..(3 * WATCHDOG_MS / 100) {
        f.step(100);
    }
    assert_eq!(
        f.ctl.borrow().mark_frames(),
        before,
        "no frames while covered"
    );
    eprintln!("mark frames in {} ms covered: 0", 3 * WATCHDOG_MS);
    assert!(
        f.ctl.borrow().mark_heals().is_empty(),
        "a covered window is no stall"
    );
    f.occlude(false);
    assert!(f.clock_running());
    assert!(f.turns_within(1000), "the marks move again once shown");
}

/// Output from a tab behind the front one asks for no whole-window frame; the front tab's own output still does
/// (docs/perf/2026-12-23-app-idle.md).
#[test]
fn output_behind_the_front_tab_asks_for_no_window_frame() {
    // What opening the tabs reported (their folders, titles) is drained first, and the front grid is drawn.
    let f = two_tabs_drawn();
    let wakes = |cwd: &str| {
        let before = f.ctl.borrow().wake_redraws();
        for i in 0..40 {
            f.say(cwd, &format!("line {i}\r\n"));
            std::thread::sleep(std::time::Duration::from_millis(12)); // sync-ok: test code only
            f.pump();
        }
        f.ctl.borrow().wake_redraws() - before
    };
    let behind = wakes("C:\\a");
    let front = wakes("C:\\b");
    eprintln!("whole-window redraws from 40 output batches: behind {behind}, front {front}");
    assert_eq!(
        behind, 0,
        "the tab behind printed: nothing on screen changed"
    );
    assert!(front > 0, "the front tab printed: its grid is drawn");
}

/// Two tabs (the second in front) with what opening them reported drained, and the front grid drawn.
fn two_tabs_drawn() -> Fx {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(10)); // sync-ok: test code only
        f.pump();
    }
    if let Some(h) = f.ctl.borrow().front_handle() {
        h.snapshot();
    }
    f
}

/// Folds every queued shell wake into one, as the window's wake gate does when several land before it runs.
pub(super) fn merge_wakes(f: &Fx) {
    let mut q = f.q.lock().unwrap();
    q.retain(|m| !matches!(m, UiMsg::HostWake));
    q.push_back(UiMsg::HostWake);
}

/// The front grid changed with no output event of its own (a synchronized update's release, a selection cleared)
/// and its wake merged with a background tab's output: the window still draws it.
#[test]
fn a_front_grid_change_merged_with_background_output_is_drawn() {
    let f = two_tabs_drawn();
    let before = f.ctl.borrow().wake_redraws();
    let front = f.ctl.borrow().front_handle().expect("a front shell");
    front.with_emu(|_| ());
    f.say("C:\\a", "line\r\n");
    std::thread::sleep(std::time::Duration::from_millis(50)); // sync-ok: test code only
    merge_wakes(&f);
    f.pump();
    assert!(
        f.ctl.borrow().wake_redraws() > before,
        "the front grid changed: its frame is asked for"
    );
}

/// Output behind the front tab arms the question watch: the controller's timer runs it, so a question a background
/// session prints is read without other input (dev preview off, which used to start the timer by chance).
#[test]
fn background_output_starts_the_timer_for_the_question_watch() {
    let f = two_tabs_drawn();
    set_dev_preview(&f.prefs, false);
    for _ in 0..100 {
        if !f.ctl.borrow().timer_running() {
            break;
        }
        f.clock.set(f.clock.get() + 100);
        f.h.advance(100);
    }
    assert!(!f.ctl.borrow().timer_running(), "the tick went idle");
    f.say("C:\\a", "line\r\n");
    std::thread::sleep(std::time::Duration::from_millis(50)); // sync-ok: test code only
    merge_wakes(&f);
    f.pump();
    let c = f.ctl.borrow();
    assert!(c.hub().next_due().is_some(), "the watch is armed");
    assert!(c.timer_running(), "the timer runs the armed watch");
}
