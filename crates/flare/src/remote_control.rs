//! The "Remote Control" rows of the Flare mark's menu and of a tab's "Manage session" (rules 1520 to 1525; spec
//! `docs/superpowers/specs/2026-12-11-remote-control-flyout-design.md`): what each session's row shows, and the runner
//! that turns Remote Control on (a tick) or off (an untick) by typing `/remote-control` into an idle Claude and walking
//! its measured screens one checked key at a time.
//!
//! Pure, as `claude_sessions`: the window hands in each tab's facts and the time, and types the keys the runner returns
//! through `TermHandle::session_key`. The screen text is read by `flare_agent::remote_control`.
//!
//! Safety (rule 1522, 1523): a key is pressed only when the screen shows exactly what plan step 0 measured for that
//! moment. The Enter after the command needs the box to read exactly `/remote-control` AND the selected slash row to
//! name the wanted direction. Inside the status panel, Up is pressed only with `❯ Continue` or `❯ Show QR code` up, and
//! the Enter that disconnects only with `❯ Disconnect this session` up. On any other screen nothing is pressed and the
//! row shows "Failed": a key may still be on its way to Claude then, so no exit key follows it (the status panel may
//! stay up for the person). Nothing is typed into a tab narrower than the measured [`MIN_COLS`], whose rows may wrap.

use std::collections::BTreeMap;

use flare_agent::remote_control::{
    PanelStep, RcState, SlashRow, first_use_dialog, last_result, panel_step, rc_state, slash_row,
};

use crate::claude_sessions::TabFacts;

/// What the window knows of one listed tab, read fresh at every step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RcFacts {
    pub tab: TabFacts,
    /// The live screen's rows (`TermHandle::screen_rows`), read for a Claude tab only.
    pub rows: Vec<String>,
    /// The tab's width in columns.
    pub cols: usize,
    /// The last report of the tab's turn hooks (`AgentHub::rc_hook`): connected or not, and its number.
    pub hook: Option<(bool, u64)>,
    /// The Claude session the tab's agent is in now (`AgentHub::claude_session`; none once the agent left).
    pub session: Option<String>,
    /// The emulator is on the alternate screen: Claude's fullscreen view, the only place its header was measured.
    pub alt_screen: bool,
}

/// Which way a job turns Remote Control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    On,
    Off,
}

/// A key the runner presses, as `flare_term::handle::SessionKey` types it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RcKey {
    /// `/remote-control`.
    Command,
    /// `\r`.
    Enter,
    /// `ESC [ A`.
    Up,
}

impl RcKey {
    /// The session intent that types it.
    pub fn session_key(self) -> flare_term::handle::SessionKey<'static> {
        use flare_term::handle::SessionKey;
        match self {
            RcKey::Command => SessionKey::RemoteControl,
            RcKey::Enter => SessionKey::Enter,
            RcKey::Up => SessionKey::PanelUp,
        }
    }
}

/// One key for one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcAct {
    pub tab: String,
    pub key: RcKey,
}

/// The command and its Enter this far apart, as every other typed send.
pub const ENTER_AFTER_MS: u64 = flare_dictation::route::SEND_ENTER_MS;
/// The command has this long to show in the box (with its slash row) after `ENTER_AFTER_MS`.
pub const ECHO_WAIT_MS: u64 = 2_000;
/// Each panel screen has this long to show after the key before it.
pub const PANEL_WAIT_MS: u64 = 3_000;
/// Two panel keys are at least this far apart.
pub const KEY_GAP_MS: u64 = 120;
/// A tick has this long to read connected.
pub const CONNECT_WAIT_MS: u64 = 30_000;
/// An untick has this long to read off.
pub const OFF_WAIT_MS: u64 = 10_000;
/// The width plan step 0 measured at (140 x 40). In a narrower tab the slash row (92 columns) and the panel's text row
/// (about 118) may wrap and match nothing, so no job types there: the row is greyed.
pub const MIN_COLS: usize = 140;

/// How the runner walks the status panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Walk {
    /// Up, Up, Enter: Disconnect (an untick).
    Disconnect,
    /// Enter on `❯ Continue`: close, nothing changed (a tick into a session that was connected after all).
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits until Claude is idle, as long as the tab lives; a click cancels it.
    Queued,
    /// `/remote-control` is typed; the Enter is due at `at`, once the box and its slash row show, given up at `until`.
    Typed { at: u64, until: u64 },
    /// In the status panel: the next key is pressed once `expect` is on the screen, not before `not_before`.
    Panel {
        walk: Walk,
        expect: PanelStep,
        not_before: u64,
        until: u64,
    },
    /// The last key is pressed: waits for the result.
    Watch { until: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    want: Want,
    phase: Phase,
}

/// What became of a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The wanted state was read.
    Done,
    /// It was so already: nothing was changed.
    Already,
    /// The person cancelled it while it waited, or an "End all" took the tab while it waited.
    Cancelled,
    /// The tab is narrower than [`MIN_COLS`]: nothing typed.
    Narrow,
    /// Claude's prompt box held unsent text: nothing typed.
    KeptDraft,
    /// No prompt box on the screen: nothing typed.
    NoPrompt,
    /// The state could not be read when it was time to act: nothing typed.
    Unsure,
    /// `/remote-control` was typed but its Enter was not pressed: the command may stand in Claude's box, where the
    /// person's next Enter would run it.
    LeftInBox,
    /// A panel screen or the result did not show as measured in time (the status panel may still be up).
    GaveUp,
    /// The shell reported its prompt after the command was typed: Claude had exited and the text is at the shell.
    LeftAtShell,
    /// Claude's first-use question came up: left for the person.
    Dialog,
    /// The tab closed or stopped running Claude.
    Gone,
}

impl Outcome {
    /// The word of the log crumb.
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Already => "already",
            Outcome::Cancelled => "cancelled",
            Outcome::Narrow => "too-narrow",
            Outcome::LeftInBox => "left-in-box",
            Outcome::LeftAtShell => "left-at-shell",
            Outcome::KeptDraft => "kept-draft",
            Outcome::NoPrompt => "no-prompt",
            Outcome::Unsure => "unsure",
            Outcome::GaveUp => "gave-up",
            Outcome::Dialog => "dialog",
            Outcome::Gone => "gone",
        }
    }

    /// The row shows "Failed" after it.
    fn failed(self) -> bool {
        matches!(
            self,
            Outcome::KeptDraft
                | Outcome::NoPrompt
                | Outcome::Unsure
                | Outcome::Narrow
                | Outcome::LeftInBox
                | Outcome::GaveUp
                | Outcome::Dialog
        )
    }
}

/// The tick box of a row (`MenuRow.check`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Check {
    #[default]
    None,
    Empty,
    Ticked,
    Half,
    Working,
    Failed,
}

impl Check {
    pub fn code(self) -> i32 {
        match self {
            Check::None => 0,
            Check::Empty => 1,
            Check::Ticked => 2,
            Check::Half => 3,
            Check::Working => 4,
            Check::Failed => 5,
        }
    }
}

/// The ink of a row's word (`MenuRow.hint-tone`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Plain,
    Progress,
    Error,
}

impl Tone {
    pub fn code(self) -> i32 {
        match self {
            Tone::Plain => 0,
            Tone::Progress => 1,
            Tone::Error => 2,
        }
    }
}

pub const TURNING_ON: &str = "Turning on";
pub const TURNING_OFF: &str = "Turning off";
pub const WAITS: &str = "Waits until idle";
pub const FAILED: &str = "Failed";

/// What one session's row shows (spec 4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowView {
    pub check: Check,
    pub word: &'static str,
    pub tone: Tone,
    /// A click does something (tick, untick, retry, or cancel a wait).
    pub enabled: bool,
    /// Remote Control reads on, with no untick under way (the "N" of the counts).
    pub on: bool,
    /// "All sessions" may act on it: enabled and no job.
    pub acts: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    on: bool,
    seq: Option<u64>,
    session: String,
}

/// The tick and untick runner, one job a tab, and what it learnt.
#[derive(Debug, Default)]
pub struct RcRunner {
    jobs: BTreeMap<String, Job>,
    /// A job's measured result: on or off, the hook report number it was read at, and the Claude session it was read
    /// in. It stands until a newer hook report (typing `/remote-control` fires no hook, so the hook is stale until the
    /// next real prompt) and only in that session.
    known: BTreeMap<String, Known>,
    /// The tabs whose last job failed, with the reading and the session then: "Failed" until the next click, a new
    /// reading or another session.
    failed: BTreeMap<String, (RcState, Option<String>)>,
    done: Vec<(String, Want, Outcome)>,
}

impl RcRunner {
    /// The state a row goes by (spec 4.5: the screen while it shows the state, then the hook, then nothing).
    /// In order: the live fullscreen header (on the alternate screen only); the slash row or the status panel, whose
    /// words name the state; the result row of a `/remote-control` that is the last thing in the transcript; this
    /// runner's own measured result while no newer hook report came, in the same Claude session; the last hook
    /// report. With none of them, `Unknown`.
    pub fn reading(&self, id: &str, f: &RcFacts) -> RcState {
        if !f.tab.local || !f.tab.claude {
            return RcState::Unknown;
        }
        let live = header(f);
        if live != RcState::Unknown {
            return live;
        }
        match slash_row(&f.rows) {
            Some(SlashRow::Disconnect) => return RcState::Active,
            Some(SlashRow::Connect) => return RcState::Off,
            None => {}
        }
        if panel_step(&f.rows).is_some() {
            return RcState::Active;
        }
        if let Some(on) = last_result(&f.rows) {
            return on_off(on);
        }
        if let Some(k) = self.known.get(id)
            && k.seq == f.hook.map(|h| h.1)
            && f.session.as_deref() == Some(k.session.as_str())
        {
            return on_off(k.on);
        }
        match f.hook {
            Some((on, _)) => on_off(on),
            None => RcState::Unknown,
        }
    }

    /// A job runs or waits in the tab.
    pub fn has_job(&self, id: &str) -> bool {
        self.jobs.contains_key(id)
    }

    /// A job has typed its command in the tab: the box holds it, or its status panel may be up.
    pub fn typing(&self, id: &str) -> bool {
        self.jobs.get(id).is_some_and(|j| j.phase != Phase::Queued)
    }

    /// Any job runs or waits.
    pub fn active(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// What `id`'s row shows (spec 4.3). `f` None: the tab closed.
    pub fn row_view(&self, id: &str, f: Option<&RcFacts>) -> RowView {
        let gone = RowView {
            check: Check::Empty,
            word: "",
            tone: Tone::Plain,
            enabled: false,
            on: false,
            acts: false,
        };
        let Some(f) = f.filter(|f| f.tab.local && f.tab.claude) else {
            return gone;
        };
        let reading = self.reading(id, f);
        if let Some(j) = self.jobs.get(id) {
            let waiting = j.phase == Phase::Queued && f.tab.busy;
            let word = if waiting {
                WAITS
            } else if j.want == Want::On {
                TURNING_ON
            } else {
                TURNING_OFF
            };
            return RowView {
                check: Check::Working,
                word,
                tone: Tone::Progress,
                enabled: j.phase == Phase::Queued,
                on: reading == RcState::Active && j.want == Want::On,
                acts: false,
            };
        }
        // Nothing is typed into a tab narrower than the measured width, nor where an End or a Compact has the tab
        // (rule 1799): the row shows its state, greyed.
        let free = f.cols >= MIN_COLS && !f.tab.held;
        let can = matches!(reading, RcState::Active | RcState::Off) && free;
        if self
            .failed
            .get(id)
            .is_some_and(|(r, s)| *r == reading && *s == f.session)
        {
            return RowView {
                check: Check::Failed,
                word: FAILED,
                tone: Tone::Error,
                enabled: can,
                on: reading == RcState::Active,
                acts: can,
            };
        }
        match reading {
            RcState::Active => RowView {
                check: Check::Ticked,
                enabled: free,
                on: true,
                acts: free,
                ..gone
            },
            RcState::Off => RowView {
                enabled: free,
                acts: free,
                ..gone
            },
            RcState::Connecting | RcState::Reconnecting => RowView {
                check: Check::Working,
                word: TURNING_ON,
                tone: Tone::Progress,
                ..gone
            },
            // Read from the screen but never measured: shown, not acted on (open issue in the spec).
            RcState::Failed => RowView {
                check: Check::Failed,
                word: FAILED,
                tone: Tone::Error,
                ..gone
            },
            RcState::Unknown => gone,
        }
    }

    /// A click on `id`'s row: cancels a job that waits for idle, else ticks an off session or unticks an on one. A
    /// job that is typing already is left alone (a second `/remote-control` is never typed).
    pub fn click(&mut self, id: &str, f: &RcFacts, now: u64) -> Vec<RcAct> {
        if let Some(j) = self.jobs.get(id) {
            if j.phase == Phase::Queued {
                let want = j.want;
                self.jobs.remove(id);
                self.done.push((id.to_string(), want, Outcome::Cancelled));
            }
            return Vec::new();
        }
        self.failed.remove(id);
        match self.reading(id, f) {
            RcState::Active => self.start(id, Want::Off, f, now),
            RcState::Off => self.start(id, Want::On, f, now),
            _ => Vec::new(),
        }
    }

    /// Starts a job that turns `id` `want`, when its reading allows it (Off for on, Active for off) and no job runs
    /// there. An idle tab is typed into at once (the returned keys).
    pub fn start(&mut self, id: &str, want: Want, f: &RcFacts, now: u64) -> Vec<RcAct> {
        if self.jobs.contains_key(id)
            || !f.tab.local
            || !f.tab.claude
            || f.tab.held
            || f.cols < MIN_COLS
        {
            return Vec::new();
        }
        let fits = match want {
            Want::On => RcState::Off,
            Want::Off => RcState::Active,
        };
        if self.reading(id, f) != fits {
            return Vec::new();
        }
        self.failed.remove(id);
        self.jobs.insert(
            id.to_string(),
            Job {
                want,
                phase: Phase::Queued,
            },
        );
        let one = f.clone();
        self.step_ids(now, vec![id.to_string()], &|_| Some(one.clone()))
    }

    /// An "End all" takes `id`: a job that only waits goes, with no key. True when a job past waiting still runs there
    /// (its command is typed or its panel is up): End must leave that tab alone, or it would find the command as a
    /// draft or the status panel in place of the box.
    pub fn cancel_queued(&mut self, id: &str) -> bool {
        match self.jobs.get(id) {
            Some(j) if j.phase == Phase::Queued => {
                let want = j.want;
                self.jobs.remove(id);
                self.done.push((id.to_string(), want, Outcome::Cancelled));
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Lets go of what was learnt in a session the tab is no longer in: `session_of` gives the Claude session each tab
    /// is in now (None once its agent left or the tab closed).
    pub fn sweep(&mut self, session_of: &dyn Fn(&str) -> Option<String>) {
        self.known
            .retain(|id, k| session_of(id).as_deref() == Some(k.session.as_str()));
        self.failed.retain(|id, (_, s)| {
            let now = session_of(id);
            now.is_some() && now == *s
        });
    }

    /// Moves every job on, with each tab's facts as they are now.
    pub fn step(&mut self, now: u64, facts: &dyn Fn(&str) -> Option<RcFacts>) -> Vec<RcAct> {
        let ids: Vec<String> = self.jobs.keys().cloned().collect();
        self.step_ids(now, ids, facts)
    }

    fn step_ids(
        &mut self,
        now: u64,
        ids: Vec<String>,
        facts: &dyn Fn(&str) -> Option<RcFacts>,
    ) -> Vec<RcAct> {
        let mut acts = Vec::new();
        for id in ids {
            let Some(job) = self.jobs.get(&id).cloned() else {
                continue;
            };
            let Some(f) = facts(&id).filter(|f| f.tab.local && f.tab.claude) else {
                self.finish(&id, Outcome::Gone, None);
                continue;
            };
            let press = |acts: &mut Vec<RcAct>, key: RcKey| {
                acts.push(RcAct {
                    tab: id.clone(),
                    key,
                })
            };
            match job.phase {
                Phase::Queued => {
                    // The shell's prompt is back: the agent mark is stale, Claude has exited (as the End runner reads
                    // it). Its last frame may still show an empty box above the shell prompt.
                    if f.tab.at_prompt {
                        self.finish(&id, Outcome::Gone, None);
                        continue;
                    }
                    if f.cols < MIN_COLS {
                        self.finish(&id, Outcome::Narrow, Some(&f));
                        continue;
                    }
                    if f.tab.busy {
                        continue;
                    }
                    match f.tab.prompt_box.as_deref() {
                        None => {
                            self.finish(&id, Outcome::NoPrompt, Some(&f));
                            continue;
                        }
                        Some(t) if !t.is_empty() => {
                            self.finish(&id, Outcome::KeptDraft, Some(&f));
                            continue;
                        }
                        Some(_) => {}
                    }
                    let reading = self.reading(&id, &f);
                    let (fits, already) = match job.want {
                        Want::On => (RcState::Off, [RcState::Active, RcState::Connecting]),
                        Want::Off => (RcState::Active, [RcState::Off, RcState::Off]),
                    };
                    if already.contains(&reading) {
                        self.finish(&id, Outcome::Already, Some(&f));
                        continue;
                    }
                    if reading != fits {
                        self.finish(&id, Outcome::Unsure, Some(&f));
                        continue;
                    }
                    press(&mut acts, RcKey::Command);
                    self.set_phase(
                        &id,
                        Phase::Typed {
                            at: now + ENTER_AFTER_MS,
                            until: now + ENTER_AFTER_MS + ECHO_WAIT_MS,
                        },
                    );
                }
                Phase::Typed { at, until } => {
                    if f.tab.at_prompt {
                        self.finish(&id, Outcome::LeftAtShell, None);
                        continue;
                    }
                    if now < at {
                        continue;
                    }
                    // Checked again: a question that came up since would take the Enter as its answer, and a tab made
                    // narrower since may have wrapped the rows the walk needs.
                    if f.tab.busy || f.cols < MIN_COLS {
                        self.finish(&id, Outcome::LeftInBox, Some(&f));
                        continue;
                    }
                    let echoed =
                        f.tab.prompt_box.as_deref() == Some(flare_agent::remote_control::COMMAND);
                    let row = if echoed { slash_row(&f.rows) } else { None };
                    match (job.want, row) {
                        (Want::On, Some(SlashRow::Connect)) => {
                            press(&mut acts, RcKey::Enter);
                            self.set_phase(
                                &id,
                                Phase::Watch {
                                    until: now + CONNECT_WAIT_MS,
                                },
                            );
                        }
                        (Want::Off, Some(SlashRow::Disconnect)) => {
                            press(&mut acts, RcKey::Enter);
                            self.set_phase(&id, panel(Walk::Disconnect, now));
                        }
                        // Connected after all: the Enter opens the status panel, which is closed on "Continue".
                        (Want::On, Some(SlashRow::Disconnect)) => {
                            press(&mut acts, RcKey::Enter);
                            self.set_phase(&id, panel(Walk::Close, now));
                        }
                        // Off already: its Enter would connect. Nothing more is pressed; the command stays in the box
                        // for the person.
                        (Want::Off, Some(SlashRow::Connect)) => {
                            self.remember(&id, false, &f);
                            self.finish(&id, Outcome::LeftInBox, Some(&f));
                        }
                        (_, None) => {
                            if now >= until {
                                self.finish(&id, Outcome::LeftInBox, Some(&f));
                            }
                        }
                    }
                }
                Phase::Panel {
                    walk,
                    expect,
                    not_before,
                    until,
                } => {
                    if now < not_before {
                        continue;
                    }
                    let up = panel_step(&f.rows);
                    if up != Some(expect) {
                        // No exit key: the screen did not show what a key would act on, and after an Up that key may
                        // still be on its way (an Enter then would land on an unmeasured choice). The panel may stay
                        // up for the person.
                        if now >= until {
                            self.finish(&id, Outcome::GaveUp, Some(&f));
                        }
                        continue;
                    }
                    let next = |expect| Phase::Panel {
                        walk,
                        expect,
                        not_before: now + KEY_GAP_MS,
                        until: now + PANEL_WAIT_MS,
                    };
                    match (walk, expect) {
                        (Walk::Close, _) => {
                            press(&mut acts, RcKey::Enter);
                            self.remember(&id, true, &f);
                            self.finish(&id, Outcome::Already, Some(&f));
                        }
                        (Walk::Disconnect, PanelStep::OnContinue) => {
                            press(&mut acts, RcKey::Up);
                            self.set_phase(&id, next(PanelStep::OnShowQr));
                        }
                        (Walk::Disconnect, PanelStep::OnShowQr) => {
                            press(&mut acts, RcKey::Up);
                            self.set_phase(&id, next(PanelStep::OnDisconnect));
                        }
                        (Walk::Disconnect, PanelStep::OnDisconnect) => {
                            press(&mut acts, RcKey::Enter);
                            self.set_phase(
                                &id,
                                Phase::Watch {
                                    until: now + OFF_WAIT_MS,
                                },
                            );
                        }
                    }
                }
                Phase::Watch { until } => {
                    let live = header(&f);
                    let result = last_result(&f.rows);
                    let reached = match job.want {
                        Want::On => live == RcState::Active || result == Some(true),
                        Want::Off => live == RcState::Off || result == Some(false),
                    };
                    if reached {
                        self.remember(&id, job.want == Want::On, &f);
                        self.finish(&id, Outcome::Done, Some(&f));
                    } else if job.want == Want::On && first_use_dialog(&f.rows) {
                        self.finish(&id, Outcome::Dialog, Some(&f));
                    } else if now >= until || (job.want == Want::On && live == RcState::Failed) {
                        self.finish(&id, Outcome::GaveUp, Some(&f));
                    }
                }
            }
        }
        acts
    }

    /// A measured result, kept for the session it was read in (none known: nothing kept).
    fn remember(&mut self, id: &str, on: bool, f: &RcFacts) {
        if let Some(session) = f.session.clone() {
            self.known.insert(
                id.to_string(),
                Known {
                    on,
                    seq: f.hook.map(|h| h.1),
                    session,
                },
            );
        }
    }

    fn set_phase(&mut self, id: &str, phase: Phase) {
        if let Some(j) = self.jobs.get_mut(id) {
            j.phase = phase;
        }
    }

    fn finish(&mut self, id: &str, why: Outcome, f: Option<&RcFacts>) {
        let Some(j) = self.jobs.remove(id) else {
            return;
        };
        if why.failed()
            && let Some(f) = f
        {
            let reading = self.reading(id, f);
            self.failed
                .insert(id.to_string(), (reading, f.session.clone()));
        }
        self.done.push((id.to_string(), j.want, why));
    }

    /// The next time a job is due on its own (an Enter, a panel key, a deadline), never one already past; a job that
    /// waits for idle adds none: the window steps it on every drained batch of terminal events.
    pub fn next_due(&self, now: u64) -> Option<u64> {
        let next = |a: u64, b: u64| if now < a { a } else { b };
        self.jobs
            .values()
            .filter_map(|j| match j.phase {
                Phase::Queued => None,
                Phase::Typed { at, until } => Some(next(at, until)),
                Phase::Panel {
                    not_before, until, ..
                } => Some(next(not_before, until)),
                Phase::Watch { until } => Some(until),
            })
            .min()
    }

    /// The jobs let go since the last take: tab, direction, why.
    pub fn take_done(&mut self) -> Vec<(String, Want, Outcome)> {
        std::mem::take(&mut self.done)
    }

    /// A tab closed: everything about it goes, its job in any phase (no key is typed into a closed tab).
    pub fn forget(&mut self, id: &str) {
        if let Some(j) = self.jobs.remove(id) {
            self.done.push((id.to_string(), j.want, Outcome::Cancelled));
        }
        self.known.remove(id);
        self.failed.remove(id);
    }
}

/// The fullscreen header's state: read on the alternate screen only. In Claude's normal view the header is printed
/// once into the scrollback and keeps the state it had then (NOT MEASURED there), so it is no reading.
fn header(f: &RcFacts) -> RcState {
    if f.alt_screen {
        rc_state(&f.rows, f.cols)
    } else {
        RcState::Unknown
    }
}

fn on_off(on: bool) -> RcState {
    if on { RcState::Active } else { RcState::Off }
}

fn panel(walk: Walk, now: u64) -> Phase {
    Phase::Panel {
        walk,
        expect: PanelStep::OnContinue,
        not_before: now + KEY_GAP_MS,
        until: now + PANEL_WAIT_MS,
    }
}

/// The "All sessions" row (spec 3.3, rule 1525): its box, and N and M of "N of M on".
pub fn all_view(views: &[RowView]) -> (Check, usize, usize) {
    let n = views.iter().filter(|v| v.on).count();
    let acting: Vec<&RowView> = views.iter().filter(|v| v.acts).collect();
    let on = acting.iter().filter(|v| v.on).count();
    let check = if !acting.is_empty() && on == acting.len() {
        Check::Ticked
    } else if n > 0 {
        Check::Half
    } else {
        Check::Empty
    };
    (check, n, views.len())
}

/// What a click on "All sessions" does: tick every acting row that is off, or untick them all when every acting row
/// is on. None when no row can act.
pub fn all_target(views: &[RowView]) -> Option<Want> {
    let acting: Vec<&RowView> = views.iter().filter(|v| v.acts).collect();
    if acting.is_empty() {
        None
    } else if acting.iter().all(|v| v.on) {
        Some(Want::Off)
    } else {
        Some(Want::On)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn fixture(name: &str) -> Vec<String> {
        let all: serde_json::Value = serde_json::from_str(include_str!(
            "../../flare-agent/tests/fixtures/remote_control_screens.json"
        ))
        .expect("fixture");
        all[name]
            .as_array()
            .unwrap_or_else(|| panic!("case {name}"))
            .iter()
            .map(|v| v.as_str().expect("row").to_string())
            .collect()
    }

    fn claude(id: &str, screen: &str) -> RcFacts {
        RcFacts {
            tab: TabFacts {
                id: id.into(),
                local: true,
                polled: true,
                claude: true,
                prompt_box: Some(String::new()),
                shell: Some("pwsh".into()),
                ..TabFacts::default()
            },
            rows: fixture(screen),
            cols: 140,
            hook: None,
            session: Some(SESSION.into()),
            alt_screen: true,
        }
    }

    const SESSION: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

    fn key(tab: &str, key: RcKey) -> RcAct {
        RcAct {
            tab: tab.into(),
            key,
        }
    }

    /// A world the test moves between steps: each key shows the measured screen that followed it.
    struct World(RefCell<Vec<RcFacts>>);

    impl World {
        fn new(tabs: Vec<RcFacts>) -> Self {
            World(RefCell::new(tabs))
        }
        fn set(&self, id: &str, f: impl FnOnce(&mut RcFacts)) {
            let mut v = self.0.borrow_mut();
            f(v.iter_mut().find(|t| t.tab.id == id).expect("a tab"));
        }
        fn screen(&self, id: &str, name: &str, prompt: Option<&str>) {
            self.set(id, |t| {
                t.rows = fixture(name);
                t.tab.prompt_box = prompt.map(str::to_string);
            });
        }
        fn get(&self, id: &str) -> RcFacts {
            self.0
                .borrow()
                .iter()
                .find(|t| t.tab.id == id)
                .cloned()
                .expect("a tab")
        }
        fn step(&self, r: &mut RcRunner, now: u64) -> Vec<RcAct> {
            let tabs = self.0.borrow().clone();
            r.step(now, &|id| tabs.iter().find(|t| t.tab.id == id).cloned())
        }
        fn click(&self, r: &mut RcRunner, id: &str, now: u64) -> Vec<RcAct> {
            r.click(id, &self.get(id), now)
        }
    }

    /// Rule 1522: a tick types only into a session read off, then the Enter after the echo with the "Control this
    /// session" slash row, and is done when the header reads active.
    #[test]
    fn a_tick_types_only_into_a_known_off_session() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).word, TURNING_ON);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        assert!(w.step(&mut r, ENTER_AFTER_MS - 1).is_empty());
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [key("a", RcKey::Enter)]);
        assert!(w.step(&mut r, 1_000).is_empty(), "still connecting");
        w.screen("a", "r2AfterReconnect", Some(""));
        assert!(w.step(&mut r, 2_000).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Want::On, Outcome::Done)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
    }

    /// Rule 1521: with no header, no screen text and no hook, the row is greyed and a click types nothing.
    #[test]
    fn unknown_state_types_nothing() {
        let w = World::new(vec![claude("a", "fsAfter120Lines")]);
        let mut r = RcRunner::default();
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!((v.check, v.word, v.enabled), (Check::Empty, "", false));
        assert!(w.click(&mut r, "a", 0).is_empty());
        assert!(!r.active());
        // The hook says on: the row ticks and an untick may start.
        w.set("a", |t| t.hook = Some((true, 1)));
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
    }

    /// Rule 1522: "All sessions" ticking an on session types nothing into it.
    #[test]
    fn an_active_session_is_never_typed_into_by_a_tick() {
        let w = World::new(vec![claude("a", "fsActiveIdle")]);
        let mut r = RcRunner::default();
        assert!(r.start("a", Want::On, &w.get("a"), 0).is_empty());
        assert!(!r.active());
    }

    /// Rules 1522 and 1523: the Enter waits for the echo and its slash row; given up with no Enter when they never
    /// show.
    #[test]
    fn the_enter_waits_for_the_echo() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        // The box shows the command but the slash row is not up yet.
        w.set("a", |t| t.tab.prompt_box = Some("/remote-control".into()));
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        // The slash row, but the box holds more than the command.
        w.screen("a", "r2SlashMenuOff", Some("/remote-control x"));
        assert!(w.step(&mut r, ENTER_AFTER_MS + 100).is_empty());
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        assert_eq!(
            r.take_done(),
            [("a".to_string(), Want::On, Outcome::LeftInBox)]
        );
        assert_eq!(r.row_view("a", Some(&w.get("a"))).word, FAILED);
    }

    /// Rule 1522: a question that came up after the command holds the Enter back.
    #[test]
    fn a_question_after_the_command_holds_the_enter_back() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        w.set("a", |t| t.tab.busy = true);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::LeftInBox);
    }

    /// Rule 1524: a busy session waits until idle, however long, with no key; then it is typed into.
    #[test]
    fn a_busy_session_waits_until_idle_with_no_interrupt() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        assert!(w.click(&mut r, "a", 0).is_empty());
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!((v.check, v.word, v.enabled), (Check::Working, WAITS, true));
        assert!(w.step(&mut r, 3_600_000).is_empty());
        assert_eq!(r.next_due(3_600_000), None, "no deadline of its own");
        w.set("a", |t| t.tab.busy = false);
        assert_eq!(w.step(&mut r, 3_600_100), [key("a", RcKey::Command)]);
    }

    /// Rule 1524: a click on a waiting row cancels it, and nothing is ever typed for it.
    #[test]
    fn a_second_click_cancels_a_queued_job_and_types_nothing() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        assert!(w.click(&mut r, "a", 10).is_empty());
        assert!(!r.active());
        w.set("a", |t| t.tab.busy = false);
        assert!(w.step(&mut r, 20).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Cancelled);
    }

    /// Rule 1524: a click while the command is typed does not type it again.
    #[test]
    fn a_second_click_never_types_twice() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        assert_eq!(w.click(&mut r, "a", 0).len(), 1);
        assert!(w.click(&mut r, "a", 50).is_empty());
        assert!(r.start("a", Want::On, &w.get("a"), 60).is_empty());
        assert!(r.has_job("a"));
        assert!(!r.row_view("a", Some(&w.get("a"))).enabled);
    }

    /// Rule 1522: a draft or no box types nothing and shows "Failed".
    #[test]
    fn a_draft_or_no_box_types_nothing_and_shows_failed() {
        let mut a = claude("a", "r2OffAfterReply");
        a.tab.prompt_box = Some("half a thought".into());
        let mut b = claude("b", "r2OffAfterReply");
        b.tab.prompt_box = None;
        let w = World::new(vec![a, b]);
        let mut r = RcRunner::default();
        assert!(w.click(&mut r, "a", 0).is_empty());
        assert!(w.click(&mut r, "b", 0).is_empty());
        let done = r.take_done();
        assert!(done.contains(&("a".into(), Want::On, Outcome::KeptDraft)));
        assert!(done.contains(&("b".into(), Want::On, Outcome::NoPrompt)));
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!(
            (v.check, v.word, v.tone),
            (Check::Failed, FAILED, Tone::Error)
        );
        assert!(v.enabled, "a click retries");
        // The reading changed (Max turned it on by hand): the failure is gone.
        w.screen("a", "fsActiveIdle", Some(""));
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
    }

    /// Rule 1522: the state changed while the job waited: nothing is typed.
    #[test]
    fn the_state_changed_while_queued_so_nothing_is_typed() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "fsActiveIdle", Some(""));
        w.set("a", |t| t.tab.busy = false);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Already);
        // And an unreadable state: nothing either, and "Failed".
        let w = World::new(vec![claude("b", "r2OffAfterReply")]);
        w.set("b", |t| t.tab.busy = true);
        w.click(&mut r, "b", 0);
        w.screen("b", "fsAfter120Lines", Some(""));
        w.set("b", |t| t.tab.busy = false);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Unsure);
    }

    /// Rule 1522: the connect is watched until it reads active, or given up at the limit.
    #[test]
    fn the_connect_is_watched_until_active_or_failed_or_timeout() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        w.step(&mut r, ENTER_AFTER_MS);
        w.screen("a", "fsConnecting", Some(""));
        assert!(w.step(&mut r, 5_000).is_empty());
        assert!(r.has_job("a"));
        assert_eq!(r.next_due(5_000), Some(ENTER_AFTER_MS + CONNECT_WAIT_MS));
        w.step(&mut r, ENTER_AFTER_MS + CONNECT_WAIT_MS);
        assert_eq!(r.take_done()[0].2, Outcome::GaveUp);
    }

    /// Rule 1522: a tick into a session that was connected after all opens the panel, which is closed with Enter on
    /// "Continue" only (the measured exit that changes nothing).
    #[test]
    fn the_connected_panel_after_a_tick_is_closed_with_the_measured_key() {
        // The hook said off, but the session is connected (the header scrolled away).
        let mut a = claude("a", "fsAfter120Lines");
        a.hook = Some((false, 3));
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        w.screen("a", "fsSlashMenuConnected", Some("/remote-control"));
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [key("a", RcKey::Enter)]);
        w.screen("a", "fsPanelConnected", None);
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS + KEY_GAP_MS),
            [key("a", RcKey::Enter)]
        );
        assert_eq!(r.take_done()[0].2, Outcome::Already);
        w.screen("a", "fsAfterPanelContinue", Some(""));
        assert_eq!(
            r.reading("a", &w.get("a")),
            RcState::Active,
            "the measured result stands until the next hook report"
        );
        w.set("a", |t| t.hook = Some((false, 4)));
        assert_eq!(r.reading("a", &w.get("a")), RcState::Off);
    }

    /// Rule 1522: the first-use question gets no key: the job ends "Failed" and leaves it to the person.
    #[test]
    fn the_first_use_dialog_gets_no_key() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        w.step(&mut r, ENTER_AFTER_MS);
        w.set("a", |t| {
            t.rows[30] = "  Enable Remote Control?".into();
            t.rows[31] = "  ❯ Enable Remote Control".into();
            t.rows[32] = "    Never mind".into();
        });
        assert!(w.step(&mut r, 1_000).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Dialog);
    }

    /// Rule 1523: an untick presses each measured key only once its measured screen is up: Up, Up, Enter.
    #[test]
    fn an_untick_presses_each_panel_key_only_after_its_screen() {
        let w = World::new(vec![claude("a", "r2ActiveAfterReply")]);
        let mut r = RcRunner::default();
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).word, TURNING_OFF);
        w.screen("a", "r2SlashMenuConnected", Some("/remote-control"));
        let mut t = ENTER_AFTER_MS;
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Enter)]);
        // The panel is not drawn yet: no key.
        t += KEY_GAP_MS;
        assert!(w.step(&mut r, t).is_empty());
        w.screen("a", "r2PanelOnContinue", None);
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Up)]);
        // The screen still shows "Continue" (not redrawn yet): no second Up.
        t += KEY_GAP_MS;
        assert!(w.step(&mut r, t).is_empty());
        w.screen("a", "r2PanelOnShowQr", None);
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Up)]);
        t += KEY_GAP_MS;
        assert!(
            w.step(&mut r, t).is_empty(),
            "Show QR code is not Disconnect"
        );
        w.screen("a", "r2PanelOnDisconnect", None);
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Enter)]);
        // Watched until off.
        w.screen("a", "r2AfterDisconnect", Some(""));
        assert!(w.step(&mut r, t + 100).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Want::Off, Outcome::Done)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Empty);
    }

    /// Rule 1523: a panel that does not match gets no key at all. After an Up the screen may still show "Continue"
    /// while the Up is on its way: an Enter then would land on "Show QR code", so nothing is pressed (the panel may
    /// stay up for the person).
    #[test]
    fn a_panel_that_does_not_match_gets_no_disconnect_key() {
        for (odd_row, after_up) in [
            (
                Some("  ↑/↓ to navigate · enter to select · esc to close"),
                false,
            ),
            (None, true),
        ] {
            let w = World::new(vec![claude("a", "r2ActiveAfterReply")]);
            let mut r = RcRunner::default();
            w.click(&mut r, "a", 0);
            w.screen("a", "r2SlashMenuConnected", Some("/remote-control"));
            w.step(&mut r, ENTER_AFTER_MS);
            // The panel changed: an unknown footer, or it stays on "Continue" when "Show QR code" is due.
            w.screen("a", "r2PanelOnContinue", None);
            if let Some(odd) = odd_row {
                w.set("a", |t| t.rows[39] = odd.into());
            }
            let t = ENTER_AFTER_MS + KEY_GAP_MS;
            let first = w.step(&mut r, t);
            if after_up {
                assert_eq!(first, [key("a", RcKey::Up)]);
                w.screen("a", "r2PanelOnContinue", None);
            } else {
                assert!(first.is_empty());
            }
            let end = w.step(&mut r, t + PANEL_WAIT_MS);
            assert!(end.is_empty(), "no exit key: {end:?}");
            assert_eq!(r.take_done()[0].2, Outcome::GaveUp);
        }
    }

    /// Rule 1523: an untick whose slash row says off already never presses its Enter (it would connect).
    #[test]
    fn an_untick_never_presses_enter_on_the_connect_row() {
        let mut a = claude("a", "fsAfter120Lines");
        a.hook = Some((true, 1));
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::LeftInBox);
        assert_eq!(Outcome::LeftInBox.word(), "left-in-box");
    }

    /// Rule 1523: the untick is watched until off, or given up at the limit.
    #[test]
    fn the_untick_is_watched_until_off() {
        let w = World::new(vec![claude("a", "r2ActiveAfterReply")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "r2SlashMenuConnected", Some("/remote-control"));
        let mut t = ENTER_AFTER_MS;
        w.step(&mut r, t);
        for screen in [
            "r2PanelOnContinue",
            "r2PanelOnShowQr",
            "r2PanelOnDisconnect",
        ] {
            t += KEY_GAP_MS;
            w.screen("a", screen, None);
            assert_eq!(w.step(&mut r, t).len(), 1);
        }
        w.screen("a", "r2ActiveAfterReply", Some(""));
        assert!(w.step(&mut r, t + OFF_WAIT_MS - 1).is_empty());
        assert!(r.has_job("a"));
        w.step(&mut r, t + OFF_WAIT_MS);
        assert_eq!(r.take_done()[0].2, Outcome::GaveUp);
    }

    /// Rule 1524: a tab that closes or stops running Claude drops its job; nothing is typed into it.
    #[test]
    fn a_closed_tab_drops_its_job() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.set("a", |t| t.tab.claude = false);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Gone);
        assert!(r.step(20, &|_| None).is_empty());
        assert!(!r.row_view("a", None).enabled);
    }

    /// Spec 4.3: each situation's box, word, ink and whether a click acts.
    #[test]
    fn row_view_follows_the_table_in_the_spec() {
        let r = RcRunner::default();
        let view = |screen: &str| r.row_view("a", Some(&claude("a", screen)));
        let v = view("fsActiveIdle");
        assert_eq!(
            (v.check, v.word, v.enabled, v.on),
            (Check::Ticked, "", true, true)
        );
        let v = view("r2OffAfterReply");
        assert_eq!(
            (v.check, v.word, v.enabled, v.on),
            (Check::Empty, "", true, false)
        );
        let v = view("fsConnecting");
        assert_eq!(
            (v.check, v.word, v.tone, v.enabled),
            (Check::Working, TURNING_ON, Tone::Progress, false)
        );
        let v = view("fsAfter120Lines");
        assert_eq!((v.check, v.word, v.enabled), (Check::Empty, "", false));
        // The words carry no em-dash.
        for w in [TURNING_ON, TURNING_OFF, WAITS, FAILED] {
            assert!(!w.contains('\u{2014}'));
        }
    }

    /// Spec 4.5: the screen first, then the newest of this runner's result and the hook.
    #[test]
    fn the_reading_takes_the_screen_then_the_newest_report() {
        let r = RcRunner::default();
        let mut f = claude("a", "fsActiveIdle");
        f.hook = Some((false, 9));
        assert_eq!(r.reading("a", &f), RcState::Active, "the header wins");
        f.rows = fixture("r2AfterDisconnect");
        f.rows[3] = String::new(); // header gone, the result row stays
        f.hook = Some((true, 9));
        assert_eq!(r.reading("a", &f), RcState::Off, "the result row is newer");
        f.rows = fixture("fsAfter120Lines");
        assert_eq!(r.reading("a", &f), RcState::Active, "then the hook");
        f.hook = None;
        assert_eq!(r.reading("a", &f), RcState::Unknown);
        f.tab.claude = false;
        f.hook = Some((true, 9));
        assert_eq!(r.reading("a", &f), RcState::Unknown, "not Claude");
    }

    /// Rule 1525: "All sessions" ticks the off rows, unticks when every acting row is on, and never counts on greyed
    /// rows to decide.
    #[test]
    fn all_sessions_ticks_the_off_ones_or_unticks_when_all_are_on() {
        let r = RcRunner::default();
        let on = r.row_view("a", Some(&claude("a", "fsActiveIdle")));
        let off = r.row_view("b", Some(&claude("b", "r2OffAfterReply")));
        let grey = r.row_view("c", Some(&claude("c", "fsAfter120Lines")));
        assert_eq!(all_view(&[on, off, grey]), (Check::Half, 1, 3));
        assert_eq!(all_target(&[on, off, grey]), Some(Want::On));
        assert_eq!(all_view(&[on, on, grey]), (Check::Ticked, 2, 3));
        assert_eq!(all_target(&[on, on, grey]), Some(Want::Off));
        assert_eq!(all_view(&[off, grey]), (Check::Empty, 0, 2));
        assert_eq!(all_target(&[grey]), None);
        assert_eq!(all_view(&[grey]), (Check::Empty, 0, 1));
    }

    /// Only 140 columns were measured: a narrower tab is greyed (its state still shows), a click and "All sessions"
    /// type nothing, and a job queued before the tab narrowed ends with no key.
    #[test]
    fn a_narrow_tab_types_nothing() {
        for cols in [100, 70] {
            for screen in ["r2OffAfterReply", "r2ActiveAfterReply"] {
                let mut a = claude("a", screen);
                a.cols = cols;
                let w = World::new(vec![a]);
                let mut r = RcRunner::default();
                let v = r.row_view("a", Some(&w.get("a")));
                assert!(!v.enabled && !v.acts, "{cols} {screen}: greyed");
                assert_eq!(
                    v.check,
                    if screen == "r2ActiveAfterReply" {
                        Check::Ticked
                    } else {
                        Check::Empty
                    }
                );
                assert!(w.click(&mut r, "a", 0).is_empty());
                assert!(r.start("a", Want::On, &w.get("a"), 0).is_empty());
                assert!(r.start("a", Want::Off, &w.get("a"), 0).is_empty());
                assert!(!r.active());
            }
            // Queued while wide and busy, narrowed before idle: no key, "Failed".
            let w = World::new(vec![claude("b", "r2OffAfterReply")]);
            w.set("b", |t| t.tab.busy = true);
            let mut r = RcRunner::default();
            assert!(w.click(&mut r, "b", 0).is_empty());
            w.set("b", |t| {
                t.tab.busy = false;
                t.cols = cols;
            });
            assert!(w.step(&mut r, 10).is_empty());
            assert_eq!(r.take_done()[0].2, Outcome::Narrow);
            // Narrowed after the command: no Enter.
            let w = World::new(vec![claude("c", "r2ActiveAfterReply")]);
            let mut r = RcRunner::default();
            assert_eq!(w.click(&mut r, "c", 0), [key("c", RcKey::Command)]);
            w.screen("c", "r2SlashMenuConnected", Some("/remote-control"));
            w.set("c", |t| t.cols = cols);
            assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
            assert_eq!(r.take_done()[0].2, Outcome::LeftInBox);
        }
    }

    /// A stale Claude mark: the shell reported its prompt (Claude exited, its last frame still on the screen). Nothing
    /// is typed, as the End runner does; after the command, no Enter.
    #[test]
    fn a_stale_claude_mark_with_the_shell_prompt_types_nothing() {
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.set("a", |t| {
            t.tab.busy = false;
            t.tab.at_prompt = true;
        });
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Gone);
        let w = World::new(vec![claude("b", "r2OffAfterReply")]);
        assert_eq!(w.click(&mut r, "b", 0), [key("b", RcKey::Command)]);
        w.screen("b", "r2SlashMenuOff", Some("/remote-control"));
        w.set("b", |t| t.tab.at_prompt = true);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::LeftAtShell);
    }

    /// Rule 1524: an "End all" drops a job that only waits; a job that typed already stays, and End leaves that tab.
    #[test]
    fn end_all_takes_only_a_waiting_job() {
        let w = World::new(vec![
            claude("a", "r2OffAfterReply"),
            claude("b", "r2OffAfterReply"),
        ]);
        w.set("a", |t| t.tab.busy = true);
        let mut r = RcRunner::default();
        assert!(w.click(&mut r, "a", 0).is_empty());
        assert_eq!(w.click(&mut r, "b", 0), [key("b", RcKey::Command)]);
        assert!(!r.cancel_queued("a"), "End may take a");
        assert!(!r.has_job("a"));
        assert!(r.cancel_queued("b"), "End leaves b");
        assert!(r.has_job("b"));
        assert!(!r.cancel_queued("c"));
        assert_eq!(
            r.take_done(),
            [("a".to_string(), Want::On, Outcome::Cancelled)]
        );
    }

    /// A measured result counts only in the Claude session it was read in, and goes when the agent leaves.
    #[test]
    fn a_result_counts_only_in_its_own_session() {
        let mut a = claude("a", "fsAfter120Lines");
        a.hook = Some((false, 3));
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "fsSlashMenuConnected", Some("/remote-control"));
        w.step(&mut r, ENTER_AFTER_MS);
        w.screen("a", "fsPanelConnected", None);
        w.step(&mut r, ENTER_AFTER_MS + KEY_GAP_MS);
        w.screen("a", "fsAfterPanelContinue", Some(""));
        assert_eq!(r.reading("a", &w.get("a")), RcState::Active);
        // Claude exited and a new one started in the tab: no report yet, so no reading.
        w.set("a", |t| {
            t.hook = None;
            t.session = Some("another".into());
        });
        let mut old = w.get("a");
        assert_eq!(r.reading("a", &old), RcState::Unknown);
        // The same seq by chance in a new session: still not the old result.
        old.hook = Some((false, 3));
        assert_eq!(r.reading("a", &old), RcState::Off);
        // The sweep lets it go once the agent left.
        r.sweep(&|_| None);
        w.set("a", |t| {
            t.session = Some(SESSION.into());
            t.hook = Some((false, 3));
        });
        assert_eq!(r.reading("a", &w.get("a")), RcState::Off, "forgotten");
    }

    /// A failure stands only in its own session.
    #[test]
    fn a_failure_goes_with_its_session() {
        let mut a = claude("a", "r2OffAfterReply");
        a.tab.prompt_box = Some("draft".into());
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Failed);
        w.set("a", |t| t.session = Some("another".into()));
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Empty);
        r.sweep(&|_| Some("another".into()));
        w.set("a", |t| t.session = Some(SESSION.into()));
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Empty);
    }

    /// Claude's normal view prints the header once into the transcript, with the state it had then: off the alternate
    /// screen the header is no reading, and the hook decides.
    #[test]
    fn a_header_off_the_alternate_screen_is_no_reading() {
        let r = RcRunner::default();
        let mut f = claude("a", "fsActiveIdle");
        f.alt_screen = false;
        assert_eq!(r.reading("a", &f), RcState::Unknown, "a stale ` · /rc`");
        f.hook = Some((false, 2));
        assert_eq!(r.reading("a", &f), RcState::Off, "the hook wins");
        let mut f = claude("a", "r2OffAfterReply");
        f.alt_screen = false;
        f.hook = Some((true, 2));
        assert_eq!(r.reading("a", &f), RcState::Active);
    }

    /// The bytes written for each runner key are the ones plan step 0 sent (fixture `r2Keys`).
    #[test]
    fn the_keys_written_are_the_measured_bytes() {
        let all: serde_json::Value = serde_json::from_str(include_str!(
            "../../flare-agent/tests/fixtures/remote_control_screens.json"
        ))
        .expect("fixture");
        let keys = all["r2Keys"].as_array().expect("r2Keys");
        assert!(!keys.is_empty());
        for k in keys {
            let send = k["send"].as_str().expect("send");
            let key = match send {
                "/remote-control" => RcKey::Command,
                "Enter" => RcKey::Enter,
                "Up" => RcKey::Up,
                other => panic!("a key the runner does not hold: {other}"),
            };
            let bytes = key.session_key().fixed_bytes().expect("a fixed key");
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(hex, k["hex"].as_str().expect("hex"), "{send}");
        }
    }
}
