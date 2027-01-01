//! The "Remote Control" rows of the Flare mark's menu and of a tab's "Manage session" (rules 1520 to 1525; spec
//! `docs/superpowers/specs/2026-12-11-remote-control-flyout-design.md`): what each session's row shows, and the runner
//! that turns Remote Control on (a tick) or off (an untick) by typing `/remote-control` (and ` off`) into an idle Claude,
//! each key after its screen check.
//!
//! Pure, as `claude_sessions`: the window hands in each tab's facts and the time, and types the keys the runner returns
//! through `TermHandle::session_key`. The screen text is read by `flare_agent::remote_control`.
//!
//! Safety (rules 1522, 1523 and 1812): the box must read exactly `/remote-control` and the selected slash row, measured
//! both ways, says which way its Enter goes. Off: a tick presses Enter. On: an untick types ` off` and presses Enter only
//! once the box reads exactly `/remote-control off`. A session that is so already gets no Enter, and the command is
//! cleared from the box. The status panel is never opened: its rows changed between Claude versions. On any other screen
//! nothing is pressed and the row shows "Failed". Nothing is typed into a tab narrower than the measured [`MIN_COLS`],
//! whose rows may wrap; only a command that Flare typed by itself before is taken out of its box there.

use std::collections::BTreeMap;

use flare_agent::remote_control::{
    COMMAND, COMMAND_OFF, RcState, SlashRow, first_use_dialog, last_result, panel_step, rc_state,
    slash_row,
};

use crate::claude_sessions::TabFacts;
use crate::rc_back::Seen;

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
    /// ` off`, after the command.
    Off,
    /// Ctrl+U: takes the typed command out of the box again.
    Clear,
}

impl RcKey {
    /// The session intent that types it.
    pub fn session_key(self) -> flare_term::handle::SessionKey<'static> {
        use flare_term::handle::SessionKey;
        match self {
            RcKey::Command => SessionKey::RemoteControl,
            RcKey::Enter => SessionKey::Enter,
            RcKey::Off => SessionKey::RemoteControlOff,
            RcKey::Clear => SessionKey::RemoteControlClear,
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
/// The command has this long to show in the box (with its slash row) after `ENTER_AFTER_MS`; a cleared box this long to
/// read empty.
pub const ECHO_WAIT_MS: u64 = 2_000;
/// A tick has this long to read connected.
pub const CONNECT_WAIT_MS: u64 = 30_000;
/// An untick has this long to read off.
pub const OFF_WAIT_MS: u64 = 10_000;
/// After an account switch the row that said "is active" before can be the last one again right after the Enter: it
/// counts as the answer only this long after it.
pub const OLD_ROW_MS: u64 = 2_000;
/// The width plan step 0 measured at (140 x 40). In a narrower tab the slash row (92 columns) and the result row may
/// wrap and match nothing, so no job types there: the row is greyed and says [`NARROW`].
pub const MIN_COLS: usize = 140;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits until Claude is idle, as long as the tab lives; a click cancels it.
    Queued,
    /// `/remote-control` is typed; the Enter is due at `at`, once the box and its slash row show, given up at `until`.
    Typed { at: u64, until: u64 },
    /// ` off` is typed after the command: the Enter is due at `at`, once the box shows all of it, given up at `until`.
    TypedOff { at: u64, until: u64 },
    /// The wanted state was so already and the command is cleared: waits for the empty box, so nothing else that types
    /// joins what may still stand in it. Or a job that Flare started by itself was given up (`why`).
    Cleared { until: u64, why: Outcome },
    /// The Enter is pressed: waits for the result.
    Watch { until: u64 },
    /// A job that Flare started by itself got no Enter, since Claude got busy or the tab narrow: the command is cleared
    /// once Claude rests. `until`: how long a box that does not read exactly the command is waited for; None while
    /// Claude works, however long.
    TakeBack { until: Option<u64> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    want: Want,
    phase: Phase,
    /// Flare started it, not the person: the command never stays behind in the box.
    by_itself: bool,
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
    /// The state could not be read when it was time to turn it off: nothing typed.
    Unsure,
    /// `/remote-control` was typed but its Enter was not pressed: the command may stand in Claude's box, where the
    /// person's next Enter would run it.
    LeftInBox,
    /// The result did not show in time.
    GaveUp,
    /// No Enter could go in, and the command is out of the box again.
    TakenBack,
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
            Outcome::TakenBack => "taken-back",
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
    /// One of several where another is ticked (the web bar's sizes and colours, rule 1389): the slot stays empty, so
    /// the labels line up.
    Unpicked,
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
            Check::Unpicked => 6,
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
pub const NARROW: &str = "Tab too narrow";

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
    /// None: a Claude that named no session (Flare's hooks are off).
    session: Option<String>,
    /// The result row on the screen that the slash row proved wrong: this result stands over it.
    over: Option<bool>,
}

/// What said "on" before the account was switched (rule 2232): it says nothing any more.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Old {
    /// The number of the last hook report.
    seq: Option<u64>,
    /// The result row that was the last thing in the transcript.
    row: Option<bool>,
    session: Option<String>,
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
    /// Since an account switch, until a job reads the state anew.
    old: BTreeMap<String, Old>,
    done: Vec<(String, Want, Outcome)>,
}

impl RcRunner {
    /// The state a row goes by (spec 4.5: the screen while it shows the state, then the hook, then nothing).
    /// In order: the live fullscreen header (on the alternate screen only); the slash row or the status panel, whose
    /// words name the state; the result row of a `/remote-control` that is the last thing in the transcript, unless the
    /// slash row proved it wrong since; this runner's own measured result while no newer hook report came, in the same
    /// Claude session; the last hook report. With none of them, `Unknown`.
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
        let old = self.old.get(id).filter(|o| o.session == f.session);
        let result =
            last_result(&f.rows).filter(|on| !(*on && old.is_some_and(|o| o.row == Some(true))));
        if let Some(k) = self.known.get(id)
            && k.seq == f.hook.map(|h| h.1)
            && f.session == k.session
            && (result.is_none() || result == k.over)
        {
            return on_off(k.on);
        }
        if let Some(on) = result {
            return on_off(on);
        }
        match f.hook {
            Some((_, seq)) if old.is_some_and(|o| o.seq == Some(seq)) => RcState::Unknown,
            Some((on, _)) => on_off(on),
            None => RcState::Unknown,
        }
    }

    /// The computer signed in to another account (rule 2232): Claude stops Remote Control in `id` within seconds, so what
    /// was read there before says nothing any more. Only the live header, the slash row and what is newer count.
    pub fn account_switched(&mut self, id: &str, f: &RcFacts) {
        self.known.remove(id);
        self.failed.remove(id);
        let old = Old {
            seq: f.hook.map(|h| h.1),
            row: last_result(&f.rows),
            session: f.session.clone(),
        };
        self.old.insert(id.to_string(), old);
    }

    /// `session` starts again in a new shell of the tab after an account switch: an "is active" row at the end of what it
    /// shows again is from before.
    pub fn resumed(&mut self, id: &str, session: &str) {
        let old = Old {
            seq: None,
            row: Some(true),
            session: Some(session.to_string()),
        };
        self.old.insert(id.to_string(), old);
    }

    /// A hook that still says "on" right after the switch can be from before Claude stopped it: it does not count.
    pub fn too_early(&mut self, id: &str, f: &RcFacts) {
        if let Some((true, seq)) = f.hook
            && let Some(o) = self.old.get_mut(id)
        {
            o.seq = Some(seq);
        }
    }

    /// What `id` says since the account switch.
    pub fn seen(&self, id: &str, f: &RcFacts) -> Seen {
        let live = header(f);
        let off_row = self.old.get(id).is_some_and(|o| o.row == Some(false));
        if live != RcState::Active && !off_row && last_result(&f.rows) == Some(false) {
            return Seen::TurnedOff;
        }
        match self.reading(id, f) {
            RcState::Active => Seen::On,
            RcState::Off => Seen::Off,
            RcState::Unknown => Seen::Unread,
            RcState::Connecting | RcState::Reconnecting | RcState::Failed => Seen::Busy,
        }
    }

    /// A job runs or waits in the tab.
    pub fn has_job(&self, id: &str) -> bool {
        self.jobs.contains_key(id)
    }

    /// A job has typed its command in the tab and goes on with it. Not one that only waits to take it back: that can be
    /// for hours, or for a question that the person answers through Flare (its plan panel, a plugin).
    pub fn typing(&self, id: &str) -> bool {
        (self.jobs.get(id))
            .is_some_and(|j| !matches!(j.phase, Phase::Queued | Phase::TakeBack { .. }))
    }

    /// The job in the tab is one that Flare started by itself: its keys are no use of the session.
    pub fn by_itself(&self, id: &str) -> bool {
        self.jobs.get(id).is_some_and(|j| j.by_itself)
    }

    /// The job in the tab only waits to take its command out of the box again.
    pub fn takes_back(&self, id: &str) -> bool {
        (self.jobs.get(id)).is_some_and(|j| matches!(j.phase, Phase::TakeBack { .. }))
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
            // A click on the last one types nothing: it only says that the person does not want it back.
            let waits = matches!(j.phase, Phase::Queued | Phase::TakeBack { .. });
            let waiting = waits && f.tab.busy;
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
                enabled: waits,
                on: reading == RcState::Active && j.want == Want::On,
                acts: false,
            };
        }
        // Nothing is typed into a tab narrower than the measured width, nor where an End or a Compact has the tab
        // (rule 1799): the row shows its state, greyed, and a narrow tab the reason.
        let narrow = f.cols < MIN_COLS;
        let free = !narrow && !f.tab.held;
        // An unread state may be ticked: the slash row then says which way it is (rule 1812).
        let can = matches!(reading, RcState::Active | RcState::Off | RcState::Unknown) && free;
        let gone = RowView {
            word: if narrow { NARROW } else { "" },
            ..gone
        };
        if !narrow
            && self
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
                enabled: can,
                on: true,
                acts: can,
                ..gone
            },
            RcState::Off | RcState::Unknown => RowView {
                enabled: can,
                acts: can,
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
        }
    }

    /// A click on `id`'s row: cancels a job that waits for idle, else ticks an off or unread session or unticks an on
    /// one. A job that is typing already is left alone (a second `/remote-control` is never typed).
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
            RcState::Off | RcState::Unknown => self.start(id, Want::On, f, now),
            _ => Vec::new(),
        }
    }

    /// Starts a job that turns `id` `want`, when its reading allows it ([`fits`]) and no job runs there. An idle tab is
    /// typed into at once (the returned keys).
    pub fn start(&mut self, id: &str, want: Want, f: &RcFacts, now: u64) -> Vec<RcAct> {
        self.start_job(id, want, false, f, now)
    }

    /// [`RcRunner::start`] to turn `id` on with no click of the person (rule 2232). Same keys, same checks; a command
    /// whose slash row does not show is taken out of the box again.
    pub fn start_by_itself(&mut self, id: &str, f: &RcFacts, now: u64) -> Vec<RcAct> {
        self.start_job(id, Want::On, true, f, now)
    }

    fn start_job(
        &mut self,
        id: &str,
        want: Want,
        by_itself: bool,
        f: &RcFacts,
        now: u64,
    ) -> Vec<RcAct> {
        if self.jobs.contains_key(id)
            || !f.tab.local
            || !f.tab.claude
            || f.tab.held
            || f.cols < MIN_COLS
        {
            return Vec::new();
        }
        if !fits(want, self.reading(id, f)) {
            return Vec::new();
        }
        self.failed.remove(id);
        self.jobs.insert(
            id.to_string(),
            Job {
                want,
                phase: Phase::Queued,
                by_itself,
            },
        );
        let one = f.clone();
        self.step_ids(now, vec![id.to_string()], &|_| Some(one.clone()))
    }

    /// An "End all" takes `id`: a job that only waits goes, with no key. True when a job past waiting still runs there
    /// (its command is typed): End must leave that tab alone, or it would find the command as a draft.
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
    /// is in now (None once its agent left or the tab closed, `Some(None)` for an agent that named no session).
    pub fn sweep(&mut self, session_of: &dyn Fn(&str) -> Option<Option<String>>) {
        self.known
            .retain(|id, k| session_of(id).as_ref() == Some(&k.session));
        self.failed
            .retain(|id, (_, s)| session_of(id).as_ref() == Some(s));
        // Kept while no Claude is there: the same session can come back in a new shell (rule 1544).
        self.old.retain(|id, o| {
            session_of(id)
                .flatten()
                .is_none_or(|s| Some(s) == o.session)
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
                    let already = match job.want {
                        Want::On => matches!(reading, RcState::Active | RcState::Connecting),
                        Want::Off => reading == RcState::Off,
                    };
                    if already {
                        self.finish(&id, Outcome::Already, Some(&f));
                        continue;
                    }
                    if !fits(job.want, reading) {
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
                    // narrower since may have wrapped the rows read here.
                    if f.tab.busy || f.cols < MIN_COLS {
                        if job.by_itself {
                            let until = (!f.tab.busy).then_some(now + ECHO_WAIT_MS);
                            self.set_phase(&id, Phase::TakeBack { until });
                        } else {
                            self.finish(&id, Outcome::LeftInBox, Some(&f));
                        }
                        continue;
                    }
                    let echoed = f.tab.prompt_box.as_deref() == Some(COMMAND);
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
                        // The Enter here would open the status panel: the argument turns it off without one.
                        (Want::Off, Some(SlashRow::Disconnect)) => {
                            press(&mut acts, RcKey::Off);
                            self.set_phase(
                                &id,
                                Phase::TypedOff {
                                    at: now + ENTER_AFTER_MS,
                                    until: now + ENTER_AFTER_MS + ECHO_WAIT_MS,
                                },
                            );
                        }
                        // So already: an Enter would open the status panel, or connect. The box, which holds the
                        // command and nothing else, is cleared.
                        (Want::On, Some(SlashRow::Disconnect))
                        | (Want::Off, Some(SlashRow::Connect)) => {
                            self.remember(&id, job.want == Want::On, &f);
                            press(&mut acts, RcKey::Clear);
                            self.set_phase(
                                &id,
                                Phase::Cleared {
                                    until: now + ECHO_WAIT_MS,
                                    why: Outcome::Already,
                                },
                            );
                        }
                        (_, None) => {
                            if now >= until && echoed && job.by_itself {
                                press(&mut acts, RcKey::Clear);
                                self.set_phase(
                                    &id,
                                    Phase::Cleared {
                                        until: now + ECHO_WAIT_MS,
                                        why: Outcome::GaveUp,
                                    },
                                );
                            } else if now >= until {
                                self.finish(&id, Outcome::LeftInBox, Some(&f));
                            }
                        }
                    }
                }
                Phase::TypedOff { at, until } => {
                    if f.tab.at_prompt {
                        self.finish(&id, Outcome::LeftAtShell, None);
                        continue;
                    }
                    if now < at {
                        continue;
                    }
                    // No slash row is asked for: the menu with an argument typed was never measured on a login. The box
                    // alone decides, and a bare `/remote-control` in it gets no Enter (it would open the panel).
                    if f.tab.busy || f.cols < MIN_COLS {
                        self.finish(&id, Outcome::LeftInBox, Some(&f));
                    } else if f.tab.prompt_box.as_deref() == Some(COMMAND_OFF) {
                        press(&mut acts, RcKey::Enter);
                        self.set_phase(
                            &id,
                            Phase::Watch {
                                until: now + OFF_WAIT_MS,
                            },
                        );
                    } else if now >= until {
                        self.finish(&id, Outcome::LeftInBox, Some(&f));
                    }
                }
                Phase::Cleared { until, why } => {
                    if f.tab.at_prompt {
                        self.finish(&id, Outcome::LeftAtShell, None);
                    } else if f.tab.prompt_box.as_deref() == Some("") {
                        // The slash menu is gone: a result row that shows again is older than what it said.
                        if let Some(k) = self.known.get_mut(&id) {
                            k.over = last_result(&f.rows);
                        }
                        self.finish(&id, why, Some(&f));
                    } else if now >= until {
                        self.finish(&id, Outcome::LeftInBox, Some(&f));
                    }
                }
                Phase::TakeBack { until } => {
                    let text = f.tab.prompt_box.as_deref();
                    if f.tab.at_prompt {
                        self.finish(&id, Outcome::LeftAtShell, None);
                    } else if f.tab.busy {
                        self.set_phase(&id, Phase::TakeBack { until: None });
                    } else if text == Some(COMMAND) {
                        press(&mut acts, RcKey::Clear);
                        self.set_phase(
                            &id,
                            Phase::Cleared {
                                until: now + ECHO_WAIT_MS,
                                why: Outcome::TakenBack,
                            },
                        );
                    } else if until.is_some_and(|t| now >= t) {
                        // The person took it out, or wrote more: theirs now.
                        let out = text == Some("");
                        let why = if out {
                            Outcome::GaveUp
                        } else {
                            Outcome::LeftInBox
                        };
                        self.finish(&id, why, Some(&f));
                    } else if until.is_none() {
                        let until = Some(now + ECHO_WAIT_MS);
                        self.set_phase(&id, Phase::TakeBack { until });
                    }
                }
                Phase::Watch { until } => {
                    let live = header(&f);
                    let old = self.old_row_until(&id, until);
                    let result =
                        last_result(&f.rows).filter(|on| !(*on && old.is_some_and(|t| now < t)));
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

    /// Until when an "is active" row under the Enter of a tick can be the one from before an account switch. `until`:
    /// the end of its watch.
    fn old_row_until(&self, id: &str, until: u64) -> Option<u64> {
        let old = self.old.get(id).filter(|o| o.row == Some(true));
        old.map(|_| until.saturating_sub(CONNECT_WAIT_MS) + OLD_ROW_MS)
    }

    /// A result read on the screen, kept for the session it was read in.
    fn remember(&mut self, id: &str, on: bool, f: &RcFacts) {
        self.old.remove(id);
        self.known.insert(
            id.to_string(),
            Known {
                on,
                seq: f.hook.map(|h| h.1),
                session: f.session.clone(),
                over: None,
            },
        );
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

    /// The next time a job is due on its own (an Enter, a deadline), never one already past; a job that
    /// waits for idle adds none: the window steps it on every drained batch of terminal events.
    pub fn next_due(&self, now: u64) -> Option<u64> {
        let next = |a: u64, b: u64| if now < a { a } else { b };
        self.jobs
            .iter()
            .filter_map(|(id, j)| match j.phase {
                Phase::Queued => None,
                Phase::TakeBack { until } => until,
                Phase::Typed { at, until } | Phase::TypedOff { at, until } => Some(next(at, until)),
                Phase::Cleared { until, .. } => Some(until),
                Phase::Watch { until } => {
                    let row = self.old_row_until(id, until).filter(|t| now < *t);
                    Some(row.unwrap_or(until))
                }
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
        self.old.remove(id);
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

/// A job may start, and type, on this reading. An unread state may be turned on only: the slash row then names the
/// direction before any Enter (rule 1812).
fn fits(want: Want, reading: RcState) -> bool {
    match want {
        Want::On => matches!(reading, RcState::Off | RcState::Unknown),
        Want::Off => reading == RcState::Active,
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

    /// The box once ` off` is typed after the command (MEASURED, 2.1.354 without a login; rule 1812).
    const OFF_TYPED: &str = "/remote-control off";

    /// Rule 1522: a tick types into a session read off, then the Enter after the echo with the "Control this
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

    /// Rule 1812: with no header, no screen text and no hook the row is an empty box that may be ticked. The slash row
    /// says off: Enter, and it connects.
    #[test]
    fn an_unread_state_that_is_off_connects() {
        let w = World::new(vec![claude("a", "fsAfter120Lines")]);
        let mut r = RcRunner::default();
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!((v.check, v.word, v.enabled), (Check::Empty, "", true));
        assert!(v.acts && !v.on);
        assert!(
            r.start("a", Want::Off, &w.get("a"), 0).is_empty() && !r.active(),
            "never an untick on an unread state"
        );
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [key("a", RcKey::Enter)]);
        w.screen("a", "r2AfterReconnect", Some(""));
        assert!(w.step(&mut r, 2_000).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Done);
        // The hook says on: the row ticks and an untick may start.
        let mut b = claude("b", "fsAfter120Lines");
        b.hook = Some((true, 1));
        assert_eq!(r.row_view("b", Some(&b)).check, Check::Ticked);
    }

    /// Rule 1812: an unread state with neither slash row gets no Enter, and the row that says "Failed" may be clicked
    /// again.
    #[test]
    fn an_unread_state_with_no_slash_row_gets_no_enter() {
        let w = World::new(vec![claude("a", "fsAfter120Lines")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.set("a", |t| t.tab.prompt_box = Some("/remote-control".into()));
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::LeftInBox);
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!((v.check, v.word, v.enabled), (Check::Failed, FAILED, true));
        // The command still stands in the box: a click types nothing until the person clears it.
        assert!(w.click(&mut r, "a", 10_000).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::KeptDraft);
        w.set("a", |t| t.tab.prompt_box = Some(String::new()));
        assert_eq!(w.click(&mut r, "a", 20_000), [key("a", RcKey::Command)]);
    }

    /// Rule 1812: the slash row is newer than a result row still last in the transcript (the connection dropped, or came
    /// back, with no command). What it said stands until a newer hook
    /// report, so the next click goes the other way.
    #[test]
    fn the_slash_row_corrects_an_old_result_row() {
        for (result, slash, was) in [
            ("r2AfterReconnect", "r2SlashMenuOff", RcState::Active),
            ("r2AfterDisconnect", "r2SlashMenuConnected", RcState::Off),
        ] {
            // The header scrolled away: only the result row is left of the screen's state.
            let gone = |name: &str| {
                let mut rows = fixture(name);
                rows[1..4].fill(String::new());
                rows
            };
            let mut a = claude("a", result);
            a.rows = gone(result);
            let w = World::new(vec![a]);
            let mut r = RcRunner::default();
            assert_eq!(r.reading("a", &w.get("a")), was, "{result}");
            w.click(&mut r, "a", 0);
            w.set("a", |t| {
                t.rows[33] = fixture(slash)[33].clone();
                t.tab.prompt_box = Some("/remote-control".into());
            });
            assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [key("a", RcKey::Clear)]);
            w.set("a", |t| {
                t.rows = gone(result);
                t.tab.prompt_box = Some(String::new());
            });
            w.step(&mut r, ENTER_AFTER_MS + 10);
            assert_eq!(r.take_done()[0].2, Outcome::Already);
            let now = if was == RcState::Active {
                RcState::Off
            } else {
                RcState::Active
            };
            assert_eq!(r.reading("a", &w.get("a")), now, "{result}: corrected");
            w.set("a", |t| t.hook = Some((was == RcState::Active, 1)));
            w.set("a", |t| t.rows = gone("fsAfterPanelContinue"));
            assert_eq!(r.reading("a", &w.get("a")), was, "a newer hook report");
        }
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

    /// Rule 2232: a command that Flare typed by itself does not stay in the box when Claude gets busy before the Enter:
    /// no key and no deadline while it works, and the box is cleared once it rests.
    #[test]
    fn a_command_of_flares_own_is_taken_back_when_claude_rests_again() {
        let typed = |w: &World| {
            let mut r = RcRunner::default();
            let acts = r.start_by_itself("a", &w.get("a"), 0);
            assert_eq!(acts, [key("a", RcKey::Command)]);
            w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
            r
        };
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = typed(&w);
        w.set("a", |t| t.tab.busy = true);
        let hours = 3 * 3_600_000;
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert!(w.step(&mut r, hours).is_empty());
        assert!(r.has_job("a"), "the command is still in the box");
        assert!(!r.typing("a"), "an answer through Flare still goes in");
        // A click may say that the person does not want it back; it types nothing.
        let v = r.row_view("a", Some(&w.get("a")));
        assert_eq!((v.word, v.enabled), (WAITS, true));
        assert!(w.click(&mut r, "a", hours).is_empty() && r.has_job("a"));
        assert_eq!(r.next_due(hours), None);
        // At rest again, with the box drawn a moment later.
        w.set("a", |t| {
            t.tab.busy = false;
            t.tab.prompt_box = None;
        });
        assert!(w.step(&mut r, hours + 100).is_empty());
        assert!(r.next_due(hours + 100).is_some());
        w.set("a", |t| t.tab.prompt_box = Some("/remote-control".into()));
        assert_eq!(w.step(&mut r, hours + 200), [key("a", RcKey::Clear)]);
        w.screen("a", "r2OffAfterReply", Some(""));
        assert!(w.step(&mut r, hours + 300).is_empty());
        assert!(!r.has_job("a"));
        assert_ne!(r.take_done()[0].2, Outcome::LeftInBox);

        // The tab got narrow: no Enter, and the box alone says whether it may be cleared.
        let w = World::new(vec![claude("a", "r2OffAfterReply")]);
        let mut r = typed(&w);
        w.set("a", |t| t.cols = MIN_COLS - 1);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS + 50),
            [key("a", RcKey::Clear)]
        );

        // The person wrote more, or took it out: no key.
        for text in ["/remote-control and more", ""] {
            let w = World::new(vec![claude("a", "r2OffAfterReply")]);
            let mut r = typed(&w);
            w.set("a", |t| t.tab.busy = true);
            w.step(&mut r, ENTER_AFTER_MS);
            w.set("a", |t| {
                t.tab.busy = false;
                t.tab.prompt_box = Some(text.into());
            });
            assert!(w.step(&mut r, 10_000).is_empty());
            assert!(w.step(&mut r, 10_000 + ECHO_WAIT_MS).is_empty());
            assert!(!r.has_job("a"), "{text:?}");
        }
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
        // And an untick whose state is unread by then: nothing either, and "Failed".
        let w = World::new(vec![claude("b", "r2ActiveAfterReply")]);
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

    /// Rules 1522 and 1812: a tick into a session that was connected after all gets no Enter (it would open the status
    /// panel). The command is cleared, the job stands until the box reads empty, and the row shows ticked.
    #[test]
    fn a_tick_on_a_connected_session_clears_the_command() {
        // The hook said off, but the session is connected (the header scrolled away); or nothing was read. Then a
        // Claude that never named its session (Flare's hooks are off).
        for (hook, session) in [
            (Some((false, 3)), Some(SESSION)),
            (None, Some(SESSION)),
            (None, None),
        ] {
            let mut a = claude("a", "fsAfter120Lines");
            a.hook = hook;
            a.session = session.map(str::to_string);
            let w = World::new(vec![a]);
            let mut r = RcRunner::default();
            assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
            w.screen("a", "fsSlashMenuConnected", Some("/remote-control"));
            let t = ENTER_AFTER_MS;
            assert_eq!(w.step(&mut r, t), [key("a", RcKey::Clear)]);
            assert!(w.step(&mut r, t + 10).is_empty(), "pressed once");
            assert!(r.typing("a"), "the box may still hold the command");
            assert_eq!(r.next_due(t + 10), Some(t + ECHO_WAIT_MS));
            w.screen("a", "fsAfter120Lines", Some(""));
            assert!(w.step(&mut r, t + 20).is_empty());
            assert_eq!(r.take_done()[0].2, Outcome::Already);
            r.sweep(&|_| Some(session.map(str::to_string)));
            assert_eq!(
                r.reading("a", &w.get("a")),
                RcState::Active,
                "the result stands until the next hook report"
            );
            assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
            // So the next click turns it off.
            assert_eq!(w.click(&mut r, "a", 5_000), [key("a", RcKey::Command)]);
            assert_eq!(r.row_view("a", Some(&w.get("a"))).word, TURNING_OFF);
            w.set("a", |t| t.hook = Some((false, 4)));
            assert_eq!(r.reading("a", &w.get("a")), RcState::Off);
        }
    }

    /// Rule 1812: a box that does not read empty after the clear ends the job as "Failed", with no other key.
    #[test]
    fn a_box_that_does_not_clear_is_told() {
        let w = World::new(vec![claude("a", "fsAfter120Lines")]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "fsSlashMenuConnected", Some("/remote-control"));
        w.step(&mut r, ENTER_AFTER_MS);
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::LeftInBox);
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

    /// Rule 1523: an untick types the command, ` off` on the "Disconnect" slash row, and the Enter once the box reads all
    /// of it: a box that still reads the bare command, whose Enter would open the panel, gets none.
    #[test]
    fn an_untick_types_off_and_enters_only_the_whole_command() {
        let w = World::new(vec![claude("a", "r2ActiveAfterReply")]);
        let mut r = RcRunner::default();
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Ticked);
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).word, TURNING_OFF);
        w.screen("a", "r2SlashMenuConnected", Some("/remote-control"));
        let mut t = ENTER_AFTER_MS;
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Off)]);
        assert_eq!(r.next_due(t), Some(t + ENTER_AFTER_MS));
        w.set("a", |f| f.tab.prompt_box = Some(OFF_TYPED.into()));
        assert!(w.step(&mut r, t + ENTER_AFTER_MS - 1).is_empty(), "early");
        t += ENTER_AFTER_MS;
        for text in ["/remote-control", "/remote-control of", "x"] {
            w.set("a", |f| f.tab.prompt_box = Some(text.into()));
            assert!(w.step(&mut r, t).is_empty(), "{text}");
        }
        w.set("a", |f| f.tab.prompt_box = Some(OFF_TYPED.into()));
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Enter)]);
        // Watched until off.
        w.screen("a", "r2AfterDisconnect", Some(""));
        assert!(w.step(&mut r, t + 100).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Want::Off, Outcome::Done)]);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Empty);
    }

    /// Rule 1523: after ` off`, a question, a narrower tab or a box that never reads the whole command gets no Enter.
    #[test]
    fn an_untick_gives_up_with_no_enter() {
        for (case, change) in [
            (
                "a question",
                (|f: &mut RcFacts| f.tab.busy = true) as fn(&mut RcFacts),
            ),
            ("narrower", |f| f.cols = 100),
            ("no echo", |_| {}),
        ] {
            let w = World::new(vec![claude("a", "r2ActiveAfterReply")]);
            let mut r = RcRunner::default();
            w.click(&mut r, "a", 0);
            w.screen("a", "r2SlashMenuConnected", Some("/remote-control"));
            w.step(&mut r, ENTER_AFTER_MS);
            if case != "no echo" {
                w.set("a", |f| f.tab.prompt_box = Some(OFF_TYPED.into()));
            }
            w.set("a", change);
            let t = 2 * ENTER_AFTER_MS;
            assert!(w.step(&mut r, t).is_empty(), "{case}");
            assert!(w.step(&mut r, t + ECHO_WAIT_MS).is_empty(), "{case}");
            assert_eq!(r.take_done()[0].2, Outcome::LeftInBox, "{case}");
        }
    }

    /// Rule 1523: an untick whose slash row says off already never presses its Enter (it would connect): the command is
    /// cleared.
    #[test]
    fn an_untick_never_presses_enter_on_the_connect_row() {
        let mut a = claude("a", "fsAfter120Lines");
        a.hook = Some((true, 1));
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        assert_eq!(w.click(&mut r, "a", 0), [key("a", RcKey::Command)]);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [key("a", RcKey::Clear)]);
        w.screen("a", "fsAfter120Lines", Some(""));
        assert!(w.step(&mut r, ENTER_AFTER_MS + 10).is_empty());
        assert_eq!(r.take_done()[0].2, Outcome::Already);
        assert_eq!(r.reading("a", &w.get("a")), RcState::Off, "not the hook");
    }

    /// Rule 1523: the untick is watched until off, or given up at the limit. If it did turn off, in words Flare does not
    /// know, the next click finds that out from the slash row.
    #[test]
    fn the_untick_is_watched_until_off() {
        let mut a = claude("a", "fsAfter120Lines");
        a.hook = Some((true, 1));
        let w = World::new(vec![a]);
        let mut r = RcRunner::default();
        w.click(&mut r, "a", 0);
        w.screen("a", "fsSlashMenuConnected", Some("/remote-control"));
        w.step(&mut r, ENTER_AFTER_MS);
        w.set("a", |f| f.tab.prompt_box = Some(OFF_TYPED.into()));
        let t = 2 * ENTER_AFTER_MS;
        assert_eq!(w.step(&mut r, t), [key("a", RcKey::Enter)]);
        w.screen("a", "fsAfter120Lines", Some(""));
        assert!(w.step(&mut r, t + OFF_WAIT_MS - 1).is_empty());
        assert!(r.has_job("a"));
        w.step(&mut r, t + OFF_WAIT_MS);
        assert_eq!(r.take_done()[0].2, Outcome::GaveUp);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).word, FAILED);
        let t = 60_000;
        assert_eq!(w.click(&mut r, "a", t), [key("a", RcKey::Command)]);
        w.screen("a", "r2SlashMenuOff", Some("/remote-control"));
        assert_eq!(w.step(&mut r, t + ENTER_AFTER_MS), [key("a", RcKey::Clear)]);
        w.screen("a", "fsAfter120Lines", Some(""));
        w.step(&mut r, t + 1_000);
        assert_eq!(r.take_done()[0].2, Outcome::Already);
        assert_eq!(r.row_view("a", Some(&w.get("a"))).check, Check::Empty);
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
        assert_eq!((v.check, v.word, v.enabled), (Check::Empty, "", true));
        // The words carry no em-dash.
        for w in [TURNING_ON, TURNING_OFF, WAITS, FAILED, NARROW] {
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
        let grey = r.row_view("c", Some(&claude("c", "fsConnecting")));
        assert_eq!(all_view(&[on, off, grey]), (Check::Half, 1, 3));
        assert_eq!(all_target(&[on, off, grey]), Some(Want::On));
        assert_eq!(all_view(&[on, on, grey]), (Check::Ticked, 2, 3));
        assert_eq!(all_target(&[on, on, grey]), Some(Want::Off));
        assert_eq!(all_view(&[off, grey]), (Check::Empty, 0, 2));
        assert_eq!(all_target(&[grey]), None);
        assert_eq!(all_view(&[grey]), (Check::Empty, 0, 1));
    }

    /// Only 140 columns were measured: a narrower tab is greyed with the reason (its state still shows), a click and
    /// "All sessions" type nothing, and a job queued before the tab narrowed ends with no key.
    #[test]
    fn a_narrow_tab_types_nothing() {
        for cols in [100, 70] {
            for screen in ["r2OffAfterReply", "r2ActiveAfterReply", "fsAfter120Lines"] {
                let mut a = claude("a", screen);
                a.cols = cols;
                let w = World::new(vec![a]);
                let mut r = RcRunner::default();
                let v = r.row_view("a", Some(&w.get("a")));
                assert!(!v.enabled && !v.acts, "{cols} {screen}: greyed");
                assert_eq!((v.word, v.tone), (NARROW, Tone::Plain));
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
            // Queued while wide and busy, narrowed before idle: no key, and the reason.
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
            assert_eq!(r.row_view("b", Some(&w.get("b"))).word, NARROW);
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
        w.screen("a", "fsAfter120Lines", Some(""));
        w.step(&mut r, ENTER_AFTER_MS + 10);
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
        r.sweep(&|_| Some(Some("another".into())));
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

    /// The bytes written for each runner key are the ones plan step 0 sent (fixture `r2Keys`). The Up of its panel walk is
    /// no longer typed (rule 1523). ` off` and Ctrl+U were measured later (rule 1812).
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
                "Up" => continue,
                other => panic!("a key the runner does not hold: {other}"),
            };
            let bytes = key.session_key().fixed_bytes().expect("a fixed key");
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(hex, k["hex"].as_str().expect("hex"), "{send}");
        }
        let bytes = |k: RcKey| k.session_key().fixed_bytes().expect("a fixed key");
        assert_eq!(
            [bytes(RcKey::Command), bytes(RcKey::Off)].concat(),
            COMMAND_OFF.as_bytes()
        );
        assert_eq!(bytes(RcKey::Clear), b"\x15");
    }
}
