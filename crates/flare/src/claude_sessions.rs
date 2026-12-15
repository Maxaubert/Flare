//! The tab menu's "Claude sessions" rows (rules 1380 to 1382; Max, 2026-11-28: "some way for me to close all sessions
//! without closing the tabs ... in one place"): which tabs each row touches, the rows and their counts, the question
//! for busy agents, and the runner that ends and starts Claude tab by tab.
//!
//! Pure: the window hands in each tab's facts and the time, and carries out the acts the runner returns (keys typed
//! through `TermHandle::session_key`). Nothing here closes a tab or touches a shell's process.

use std::collections::BTreeMap;

use crate::menus_ui::MenuRowData;

/// What the window knows of one tab, read fresh at every step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabFacts {
    pub id: String,
    /// A local shell tab of this window (not hidden, not remote) whose shell is live. Every other field is ignored
    /// when false.
    pub local: bool,
    /// The process poll has answered for the tab at least once: only then does "no agent" mean none.
    pub polled: bool,
    /// Claude Code is the agent here.
    pub claude: bool,
    /// Another agent (Codex, agy, one not known), or an agent armed by its title before the poll said which.
    pub other_agent: bool,
    /// Claude works, or a question is up (an Enter there would answer it).
    pub busy: bool,
    /// Of `busy`: a question is up (the log tells the two apart, rule 1584).
    pub question: bool,
    /// An End the person asked for is under way here. Set for the account moves only (rule 1545).
    pub held: bool,
    /// The text in Claude's prompt box (`flare_agent::question::prompt_text`): None when no box is on the screen (a
    /// picker, a menu, the transcript view, an editor: "/exit" is typed only into an empty box). Read for Claude only.
    pub prompt_box: Option<String>,
    /// Claude shows its "This session belongs to another account" dialog (`n to exit`), with no prompt box.
    pub account_dialog: bool,
    /// The shell reported its prompt after the last key typed in the tab.
    pub at_prompt: bool,
    /// The tab's shell (`pwsh`, `cmd`, `zsh`...), when known.
    pub shell: Option<String>,
    /// The tab's last Claude session id, when known.
    pub session: Option<String>,
    /// How many prompt reports the shell has made.
    pub prompts: u64,
    /// How full Claude's context is, 0 to 100 (100: it compacts next), from the tab's own status line (rule 1531).
    /// None: not known (no report yet, or the last said null, as just after a compact).
    pub context: Option<u8>,
    /// A remote tab whose host runs Claude there and answers `remote.compact` (rule 1581): it gets the Compact row, and
    /// a pick asks the host. `busy` and `context` are then the host's. Every other field is unset.
    pub remote_compact: bool,
}

impl TabFacts {
    /// Claude's prompt box holds unsent text (the tests read it; the runner matches the box itself).
    #[cfg(test)]
    pub fn draft(&self) -> bool {
        self.prompt_box.as_deref().is_some_and(|t| !t.is_empty())
    }

    /// The start line is made for this tab's shell.
    fn can_start(&self) -> bool {
        self.shell
            .as_deref()
            .is_some_and(|s| flare_shells::resume::typed_start_line_prior(s, None, None).is_some())
    }

    /// "End Claude session" acts here.
    pub fn can_end(&self) -> bool {
        self.local && self.claude
    }

    /// "Start Claude" acts here: a polled local shell at its prompt, no agent of any kind, a shell the line is made for.
    pub fn can_start_here(&self) -> bool {
        self.local
            && self.polled
            && !self.claude
            && !self.other_agent
            && self.at_prompt
            && self.can_start()
    }
}

/// The tabs "End all Claude sessions" touches, in the order given (strip order).
pub fn end_targets(tabs: &[TabFacts]) -> Vec<String> {
    ids(tabs, TabFacts::can_end)
}

/// The tabs "Start Claude in all tabs" touches.
pub fn start_targets(tabs: &[TabFacts]) -> Vec<String> {
    ids(tabs, TabFacts::can_start_here)
}

fn ids(tabs: &[TabFacts], keep: fn(&TabFacts) -> bool) -> Vec<String> {
    tabs.iter()
        .filter(|t| keep(t))
        .map(|t| t.id.clone())
        .collect()
}

/// The busy ones among `ids`.
pub fn busy_among(ids: &[String], tabs: &[TabFacts]) -> Vec<String> {
    ids.iter()
        .filter(|id| tabs.iter().any(|t| &t.id == *id && t.busy))
        .cloned()
        .collect()
}

/// What a row of the tab menu does; its path carries it ([`ROW`] then the word).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    CompactTab,
    EndTab,
    StartTab,
    EndAll,
    StartAll,
}

/// The mark a "Claude sessions" row's path starts with: a NUL first, so no folder or plugin action reads as one.
pub const ROW: &str = "\u{0}claude:";

impl Pick {
    fn word(self) -> &'static str {
        match self {
            Pick::CompactTab => "compact-tab",
            Pick::EndTab => "end-tab",
            Pick::StartTab => "start-tab",
            Pick::EndAll => "end-all",
            Pick::StartAll => "start-all",
        }
    }

    pub fn path(self) -> String {
        format!("{ROW}{}", self.word())
    }

    /// The pick a row's path names, for a "Claude sessions" row.
    pub fn of_path(path: &str) -> Option<Pick> {
        let w = path.strip_prefix(ROW)?;
        [
            Pick::CompactTab,
            Pick::EndTab,
            Pick::StartTab,
            Pick::EndAll,
            Pick::StartAll,
        ]
        .into_iter()
        .find(|p| p.word() == w)
    }
}

pub const COMPACT_TAB: &str = "Compact";
/// The Compact row's hint while Claude works or asks (rule 1531).
pub const COMPACT_LATER: &str = "After this turn";
pub const END_TAB: &str = "End Claude session";
pub const START_TAB: &str = "Start Claude";
pub const GROUP: &str = "Claude sessions";

/// This tab's "Compact" row (rule 1531; Max, 2026-12-12: "the top compact and on the right side it says a percentage
/// which is the context"): for a local Claude tab only (never Codex, agy or a plain shell), to go right above its
/// "End Claude session" row. The hint is the context in use ("62%"), empty while not known; while Claude works or a
/// question is up the row is greyed with "After this turn". It acts on this tab only: there is no "Compact all".
pub fn compact_row(this: Option<&TabFacts>) -> Option<(MenuRowData, String)> {
    let t = this.filter(|t| t.can_end() || t.remote_compact)?;
    let mut r = MenuRowData::labelled(COMPACT_TAB);
    r.group = true;
    if t.busy {
        r.disabled = true;
        r.hint = COMPACT_LATER.to_string();
    } else if let Some(c) = t.context {
        r.hint = format!("{c}%");
    }
    Some((r, Pick::CompactTab.path()))
}

/// The tab menu's rows (rule 1380), to go after its own: this tab's row ("End Claude session" while Claude runs here,
/// "Start Claude" while the shell waits at its prompt with no agent), then the "Claude sessions" flyout with the rows
/// that have something to act on, each with its count. A row with nothing to act on is left out, and the flyout too
/// when both are. `this` is None for a tab that is no shell tab (Settings). `first_index` is the index the first
/// returned row will have in the whole menu (the flyout's children name their parent by index).
pub fn menu_rows(
    this: Option<&TabFacts>,
    all: &[TabFacts],
    first_index: usize,
) -> Vec<(MenuRowData, String)> {
    let mut rows = Vec::new();
    if let Some(t) = this {
        let pick = if t.can_end() {
            Some((END_TAB, Pick::EndTab))
        } else if t.can_start_here() {
            Some((START_TAB, Pick::StartTab))
        } else {
            None
        };
        if let Some((label, pick)) = pick {
            let mut r = MenuRowData::labelled(label);
            r.group = true;
            rows.push((r, pick.path()));
        }
    }
    let counted = [
        (
            "End all Claude sessions",
            end_targets(all).len(),
            Pick::EndAll,
        ),
        (
            "Start Claude in all tabs",
            start_targets(all).len(),
            Pick::StartAll,
        ),
    ];
    let children: Vec<(MenuRowData, String)> = counted
        .into_iter()
        .filter(|(_, n, _)| *n > 0)
        .map(|(label, n, pick)| {
            (
                MenuRowData::labelled(&format!("{label} ({n})")),
                pick.path(),
            )
        })
        .collect();
    if !children.is_empty() {
        let parent = i32::try_from(first_index + rows.len()).unwrap_or(i32::MAX);
        let mut head = MenuRowData::labelled(GROUP);
        head.flyout = true;
        // Its own group unless this tab's row just opened one.
        head.group = rows.is_empty();
        rows.push((head, String::new()));
        for (mut r, path) in children {
            r.parent = parent;
            rows.push((r, path));
        }
    }
    rows
}

/// The busy question's words (rule 1382): title, body, the primary (interrupt first) and the alternative (wait).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskWords {
    pub title: String,
    pub body: &'static str,
    pub primary: &'static str,
    pub alt: &'static str,
}

pub fn ask_words(busy: usize) -> AskWords {
    let title = if busy == 1 {
        "1 session is working".to_string()
    } else {
        format!("{busy} sessions are working")
    };
    AskWords {
        title,
        body: "End now stops their work first. Wait ends each one as soon as it is idle.",
        primary: "End now",
        alt: "Wait",
    }
}

/// A key the runner presses, as `flare_term::handle::SessionKey` types it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Exit,
    Compact,
    AccountExit,
    Enter,
    Interrupt,
}

/// What the window does for the runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Press {
        tab: String,
        key: Press,
    },
    /// Types the start line (`claude` or `claude --resume <id>`) and its Enter.
    Start {
        tab: String,
        shell: String,
        resume: Option<String>,
    },
    /// Asks the process poll to look soon.
    LookSoon,
}

/// "/exit" and its Enter this far apart, as every other typed send (`SEND_ENTER_MS`).
pub const ENTER_AFTER_MS: u64 = flare_dictation::route::SEND_ENTER_MS;
/// After an interrupt, the tab is looked at again only after this long (the title and hooks say the stop).
pub const INTERRUPT_SETTLE_MS: u64 = 800;
/// An interrupted turn has this long to come to rest; then the tab is given up (left running).
pub const INTERRUPT_WAIT_MS: u64 = 60_000;
/// After the Enter, the shell has this long to show its prompt again.
pub const LEAVE_WAIT_MS: u64 = 15_000;
/// "/exit" has this long to show in Claude's prompt box; the Enter is pressed only once it does.
pub const ECHO_WAIT_MS: u64 = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits until Claude is idle; `until` None waits as long as it takes (Wait).
    Idle { not_before: u64, until: Option<u64> },
    /// "/exit" is typed; the Enter is due at `at`, once the box shows exactly "/exit", and given up at `until`.
    Enter { at: u64, until: u64 },
    /// The Enter was pressed; waits for the shell's next prompt report.
    Leaving { after: u64, until: u64 },
}

/// The command a job types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    /// "/exit", then waits for the shell's prompt (the "End" rows).
    Exit,
    /// "/compact", and done once its Enter is pressed (the "Compact" row, rule 1531). Never waits for idle and never
    /// interrupts.
    Compact,
}

impl Cmd {
    fn word(self) -> &'static str {
        match self {
            Cmd::Exit => "/exit",
            Cmd::Compact => "/compact",
        }
    }

    fn press(self) -> Press {
        match self {
            Cmd::Exit => Press::Exit,
            Cmd::Compact => Press::Compact,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    phase: Phase,
    cmd: Cmd,
}

/// What became of a tab the runner let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Ended: the shell is back at its prompt.
    Done,
    /// Left alone: Claude's prompt box held unsent text.
    KeptDraft,
    /// Left alone: Claude's prompt box was not on the screen (a picker, a menu, an editor).
    NoPrompt,
    /// Given up: it did not come to rest, or "/exit" never showed in the box (no Enter was pressed).
    GaveUp,
    /// "/exit" and its Enter went to Claude, but the shell did not show its prompt in time (a slow exit, a long
    /// SessionEnd hook): Claude is most likely on its way out (rule 1544 waits for the prompt).
    NotBack,
    /// The tab closed or stopped being a local shell.
    Gone,
    /// "/compact" and its Enter went in (rule 1531).
    Sent,
}

/// The ends under way, one job a tab.
#[derive(Debug, Default)]
pub struct Runner {
    jobs: BTreeMap<String, Job>,
    /// Every tab let go since the last take, and why.
    done: Vec<(String, Outcome)>,
    /// The same for the "Compact" jobs (rule 1531).
    compacts_done: Vec<(String, Outcome)>,
}

impl Runner {
    /// Starts ending `tabs`. `interrupt`: a busy tab gets Escape first and has
    /// [`INTERRUPT_WAIT_MS`] to come to rest; without it a busy tab waits as long as it takes. A tab still waiting for
    /// idle starts over; one whose "/exit" is typed already keeps its job (a second "/exit" would join the first). The
    /// tabs that are idle are acted on at once (the returned acts); other tabs' jobs are not touched.
    pub fn end(&mut self, tabs: &[TabFacts], interrupt: bool, now: u64) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut fresh = Vec::new();
        for t in tabs.iter().filter(|t| t.can_end()) {
            if self
                .jobs
                .get(&t.id)
                .is_some_and(|j| !matches!(j.phase, Phase::Idle { .. }))
            {
                continue;
            }
            fresh.push(t.id.clone());
            let phase = if interrupt && t.busy {
                acts.push(Act::Press {
                    tab: t.id.clone(),
                    key: Press::Interrupt,
                });
                Phase::Idle {
                    not_before: now + INTERRUPT_SETTLE_MS,
                    until: Some(now + INTERRUPT_WAIT_MS),
                }
            } else {
                Phase::Idle {
                    not_before: now,
                    until: None,
                }
            };
            self.jobs.insert(
                t.id.clone(),
                Job {
                    phase,
                    cmd: Cmd::Exit,
                },
            );
        }
        let facts = |id: &str| tabs.iter().find(|t| t.id == id).cloned();
        acts.extend(self.step_ids(now, fresh, &facts));
        acts
    }

    /// Types "/compact" in `tab` (rule 1531), only if Claude is idle there with an empty prompt box: never waits for a
    /// turn to end and never interrupts one. The Enter follows only once the box reads exactly "/compact"; anything else
    /// gives up. Nothing for a tab that already has a job (an End under way) or is no local Claude tab.
    pub fn compact(&mut self, tab: &TabFacts, now: u64) -> Vec<Act> {
        if !tab.can_end() || self.jobs.contains_key(&tab.id) {
            return Vec::new();
        }
        self.jobs.insert(
            tab.id.clone(),
            Job {
                phase: Phase::Idle {
                    not_before: now,
                    until: Some(now),
                },
                cmd: Cmd::Compact,
            },
        );
        let t = tab.clone();
        self.step_ids(now, vec![tab.id.clone()], &move |id| {
            (id == t.id).then(|| t.clone())
        })
    }

    /// Starts Claude in `tabs` that can take it now (no job: nothing waits after the line).
    pub fn start(tabs: &[TabFacts]) -> Vec<Act> {
        let mut acts: Vec<Act> = tabs
            .iter()
            .filter(|t| t.can_start_here())
            .filter_map(|t| {
                Some(Act::Start {
                    tab: t.id.clone(),
                    shell: t.shell.clone()?,
                    resume: t.session.clone(),
                })
            })
            .collect();
        if !acts.is_empty() {
            acts.push(Act::LookSoon);
        }
        acts
    }

    /// Moves every job on, with each tab's facts as they are now.
    pub fn step(&mut self, now: u64, facts: &dyn Fn(&str) -> Option<TabFacts>) -> Vec<Act> {
        let ids: Vec<String> = self.jobs.keys().cloned().collect();
        self.step_ids(now, ids, facts)
    }

    /// Moves the jobs of `ids` on.
    fn step_ids(
        &mut self,
        now: u64,
        ids: Vec<String>,
        facts: &dyn Fn(&str) -> Option<TabFacts>,
    ) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut look = false;
        for id in ids {
            let Some(job) = self.jobs.get(&id).cloned() else {
                continue;
            };
            let f = facts(&id).filter(|f| f.local);
            let Some(f) = f else {
                self.finish(&id, Outcome::Gone);
                continue;
            };
            match job.phase {
                Phase::Idle { not_before, until } => {
                    if now < not_before {
                        continue;
                    }
                    // The shell reported its prompt after the last key: it is in front, not Claude (a stale
                    // agent mark), so nothing is typed. Claude is gone (the person ended it): the end is done, and
                    // there is nothing to compact.
                    if !f.claude || f.at_prompt {
                        let why = match job.cmd {
                            Cmd::Exit => Outcome::Done,
                            Cmd::Compact => Outcome::GaveUp,
                        };
                        self.finish(&id, why);
                        continue;
                    }
                    if f.busy {
                        if until.is_some_and(|u| now >= u) {
                            self.finish(&id, Outcome::GaveUp);
                        }
                        continue;
                    }
                    match f.prompt_box.as_deref() {
                        // Claude's account-mismatch dialog has no prompt box, and `n` exits it cleanly without
                        // confirming any account move or copy.
                        None if f.account_dialog => {
                            acts.push(Act::Press {
                                tab: id.clone(),
                                key: Press::AccountExit,
                            });
                            look = true;
                            self.set_phase(
                                &id,
                                Phase::Leaving {
                                    after: f.prompts,
                                    until: now + LEAVE_WAIT_MS,
                                },
                            );
                            continue;
                        }
                        // No box: Claude shows something else, where "/exit" would be keys of its own.
                        None => {
                            self.finish(&id, Outcome::NoPrompt);
                            continue;
                        }
                        // "/exit" would join the draft and the Enter would send it.
                        Some(t) if !t.is_empty() => {
                            self.finish(&id, Outcome::KeptDraft);
                            continue;
                        }
                        Some(_) => {}
                    }
                    acts.push(Act::Press {
                        tab: id.clone(),
                        key: job.cmd.press(),
                    });
                    self.set_phase(
                        &id,
                        Phase::Enter {
                            at: now + ENTER_AFTER_MS,
                            until: now + ENTER_AFTER_MS + ECHO_WAIT_MS,
                        },
                    );
                }
                Phase::Enter { at, until } => {
                    if now < at {
                        continue;
                    }
                    // Checked again: a question that came up since would take the Enter as its answer.
                    if !f.claude || f.busy || f.at_prompt {
                        self.finish(&id, Outcome::GaveUp);
                        continue;
                    }
                    // Only once the box shows the command and nothing else: the Enter must not send words the
                    // person typed meanwhile, nor reach anything but Claude's prompt.
                    if f.prompt_box.as_deref() != Some(job.cmd.word()) {
                        if now >= until {
                            self.finish(&id, Outcome::GaveUp);
                        }
                        continue;
                    }
                    acts.push(Act::Press {
                        tab: id.clone(),
                        key: Press::Enter,
                    });
                    if job.cmd == Cmd::Compact {
                        // The shell stays behind Claude: nothing to wait for.
                        self.finish(&id, Outcome::Sent);
                        continue;
                    }
                    look = true;
                    self.set_phase(
                        &id,
                        Phase::Leaving {
                            after: f.prompts,
                            until: now + LEAVE_WAIT_MS,
                        },
                    );
                }
                Phase::Leaving { after, until } => {
                    if f.prompts > after && f.at_prompt {
                        self.finish(&id, Outcome::Done);
                        look = true;
                    } else if now >= until {
                        self.finish(&id, Outcome::NotBack);
                    }
                }
            }
        }
        if look {
            acts.push(Act::LookSoon);
        }
        acts
    }

    fn set_phase(&mut self, id: &str, phase: Phase) {
        if let Some(j) = self.jobs.get_mut(id) {
            j.phase = phase;
        }
    }

    fn finish(&mut self, id: &str, why: Outcome) {
        match self.jobs.remove(id).map(|j| j.cmd) {
            Some(Cmd::Exit) => self.done.push((id.to_string(), why)),
            Some(Cmd::Compact) => self.compacts_done.push((id.to_string(), why)),
            None => {}
        }
    }

    /// Jobs under way.
    pub fn active(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// A job is under way for tab `id` (an End the person asked for, or a move's).
    pub fn holds(&self, id: &str) -> bool {
        self.jobs.contains_key(id)
    }

    /// The tabs with a "Compact" job under way (rule 1581: a hidden session's is stepped with its own facts).
    pub fn compact_tabs(&self) -> Vec<String> {
        self.jobs
            .iter()
            .filter(|(_, j)| j.cmd == Cmd::Compact)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The tabs under way.
    #[cfg(test)]
    pub fn tabs(&self) -> Vec<String> {
        self.jobs.keys().cloned().collect()
    }

    /// The next time a job is due on its own (an Enter, a settle, a deadline), never one already past; a job that only
    /// waits for the tab's state (a Wait for idle, the echo of "/exit") adds none before its deadline: the window steps
    /// it on every drained batch of terminal events.
    pub fn next_due(&self, now: u64) -> Option<u64> {
        let next = |a: u64, b: u64| if now < a { a } else { b };
        self.jobs
            .values()
            .filter_map(|j| match j.phase {
                Phase::Idle { not_before, until } => until.map(|u| next(not_before, u)),
                Phase::Enter { at, until } => Some(next(at, until)),
                Phase::Leaving { until, .. } => Some(until),
            })
            .min()
    }

    /// The tabs let go since the last take, and why.
    pub fn take_done(&mut self) -> Vec<(String, Outcome)> {
        std::mem::take(&mut self.done)
    }

    /// The "Compact" jobs let go since the last take, and why (rule 1531).
    pub fn take_compacts_done(&mut self) -> Vec<(String, Outcome)> {
        std::mem::take(&mut self.compacts_done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

    fn claude(id: &str) -> TabFacts {
        TabFacts {
            id: id.into(),
            local: true,
            polled: true,
            claude: true,
            prompt_box: Some(String::new()),
            shell: Some("pwsh".into()),
            session: Some(SID.into()),
            ..TabFacts::default()
        }
    }

    fn shell(id: &str) -> TabFacts {
        TabFacts {
            id: id.into(),
            local: true,
            polled: true,
            at_prompt: true,
            shell: Some("pwsh".into()),
            ..TabFacts::default()
        }
    }

    fn labels(rows: &[(MenuRowData, String)]) -> Vec<String> {
        rows.iter().map(|(r, _)| r.label.clone()).collect()
    }

    /// Rule 1380: End touches the local Claude tabs only; Start the polled local shells at their prompt with no agent.
    #[test]
    fn each_row_touches_only_its_own_tabs() {
        let mut remote = claude("remote");
        remote.local = false;
        let mut codex = shell("codex");
        codex.other_agent = true;
        codex.at_prompt = false;
        let mut armed = shell("armed");
        armed.other_agent = true;
        let mut unpolled = shell("unpolled");
        unpolled.polled = false;
        let mut running = shell("running");
        running.at_prompt = false;
        let mut wsl = shell("wsl");
        wsl.shell = Some("wsl-Arch".into());
        let mut wsl_claude = claude("wslc");
        wsl_claude.shell = Some("wsl-Arch".into());
        let mut busy = claude("busy");
        busy.busy = true;
        let tabs = vec![
            claude("a"),
            busy,
            remote,
            codex,
            armed,
            unpolled,
            running,
            wsl,
            wsl_claude,
            shell("b"),
        ];
        assert_eq!(end_targets(&tabs), ["a", "busy", "wslc"]);
        assert_eq!(start_targets(&tabs), ["b"]);
        assert_eq!(
            busy_among(&end_targets(&tabs), &tabs),
            ["busy"],
            "only the busy one asks"
        );
    }

    /// Rule 1380: the rows show their counts, a row with nothing to act on is left out, and the flyout with them.
    #[test]
    fn the_rows_show_counts_and_nothing_acts_on_zero_tabs() {
        let tabs = vec![claude("a"), claude("b"), shell("c")];
        let rows = menu_rows(Some(&tabs[0]), &tabs, 2);
        assert_eq!(
            labels(&rows),
            [
                END_TAB,
                GROUP,
                "End all Claude sessions (2)",
                "Start Claude in all tabs (1)"
            ]
        );
        assert!(rows[0].0.group, "this tab's row opens a group");
        assert!(rows[1].0.flyout && !rows[1].0.group);
        assert!(
            rows[2..].iter().all(|(r, _)| r.parent == 3),
            "under the flyout at index 3"
        );
        assert_eq!(Pick::of_path(&rows[0].1), Some(Pick::EndTab));
        assert_eq!(Pick::of_path(&rows[3].1), Some(Pick::StartAll));
        // A plain shell's own menu: Start Claude.
        let rows = menu_rows(Some(&tabs[2]), &tabs, 2);
        assert_eq!(labels(&rows)[0], START_TAB);
        // Only plain shells: the end row is left out.
        let shells = vec![shell("c"), shell("d")];
        assert_eq!(
            labels(&menu_rows(None, &shells, 1)),
            [GROUP, "Start Claude in all tabs (2)"]
        );
        assert!(menu_rows(None, &shells, 1)[0].0.group, "its own group");
        // Nothing to act on anywhere: no row at all.
        let mut busy_shell = shell("e");
        busy_shell.at_prompt = false;
        assert!(menu_rows(Some(&busy_shell), &[busy_shell.clone()], 2).is_empty());
        assert_eq!(Pick::of_path("C:\\claude:end-all"), None);
        assert_eq!(Pick::of_path(&format!("{ROW}nope")), None);
    }

    /// Rule 1531: a local Claude tab's menu gets "Compact" with its context as the hint ("62%"), none while not known,
    /// greyed with "After this turn" while it works or asks; no other tab gets one (a Codex or agy tab, a plain shell, a
    /// remote one whose host does not answer `remote.compact`, no shell tab). Rule 1581 has the remote Claude tab.
    #[test]
    fn the_compact_row_shows_the_tabs_own_context() {
        let mut a = claude("a");
        a.context = Some(62);
        let (r, path) = compact_row(Some(&a)).unwrap();
        assert_eq!((r.label.as_str(), r.hint.as_str()), (COMPACT_TAB, "62%"));
        assert!(r.group && !r.disabled && !r.flyout);
        assert_eq!(Pick::of_path(&path), Some(Pick::CompactTab));
        let (r, _) = compact_row(Some(&claude("b"))).unwrap();
        assert_eq!(
            (r.hint.as_str(), r.disabled),
            ("", false),
            "not known: no %"
        );
        a.busy = true;
        let (r, _) = compact_row(Some(&a)).unwrap();
        assert_eq!((r.hint.as_str(), r.disabled), (COMPACT_LATER, true));
        let mut codex = shell("codex");
        codex.other_agent = true;
        codex.at_prompt = false;
        let mut remote = claude("remote");
        remote.local = false;
        for t in [&codex, &shell("c"), &remote] {
            assert_eq!(compact_row(Some(t)), None, "{}", t.id);
        }
        assert_eq!(compact_row(None), None);
        assert!(!COMPACT_LATER.contains('\u{2014}'));
    }

    /// Rule 1581: a remote Claude tab whose host answers `remote.compact` gets the row with the host's context and is
    /// greyed while the host says it works or asks. It is never ended, started or typed into from this end: the runner
    /// refuses it, and End and Start leave it out.
    #[test]
    fn a_remote_claude_tab_gets_compact_through_its_host_only() {
        let mut r = TabFacts {
            id: "r".into(),
            remote_compact: true,
            context: Some(41),
            ..TabFacts::default()
        };
        let (row, path) = compact_row(Some(&r)).unwrap();
        assert_eq!(
            (row.label.as_str(), row.hint.as_str()),
            (COMPACT_TAB, "41%")
        );
        assert_eq!(Pick::of_path(&path), Some(Pick::CompactTab));
        r.busy = true;
        let (row, _) = compact_row(Some(&r)).unwrap();
        assert_eq!((row.hint.as_str(), row.disabled), (COMPACT_LATER, true));
        r.busy = false;
        assert!(!r.can_end() && !r.can_start_here());
        let mut run = Runner::default();
        assert!(run.compact(&r, 0).is_empty(), "nothing typed from this end");
        assert!(!run.active());
        assert!(end_targets(std::slice::from_ref(&r)).is_empty());
        assert!(start_targets(std::slice::from_ref(&r)).is_empty());
        assert!(menu_rows(Some(&r), std::slice::from_ref(&r), 2).is_empty());
    }

    #[test]
    fn the_question_counts_the_busy_sessions() {
        assert_eq!(ask_words(1).title, "1 session is working");
        let w = ask_words(3);
        assert_eq!(w.title, "3 sessions are working");
        assert_eq!((w.primary, w.alt), ("End now", "Wait"));
        assert!(!w.body.contains('\u{2014}') && !w.title.contains('\u{2014}'));
    }

    fn press(tab: &str, key: Press) -> Act {
        Act::Press {
            tab: tab.into(),
            key,
        }
    }

    /// A world of facts the test changes between steps.
    struct World(std::cell::RefCell<Vec<TabFacts>>);

    impl World {
        fn new(tabs: Vec<TabFacts>) -> Self {
            World(std::cell::RefCell::new(tabs))
        }
        fn set(&self, id: &str, f: impl FnOnce(&mut TabFacts)) {
            let mut v = self.0.borrow_mut();
            f(v.iter_mut().find(|t| t.id == id).expect("a tab"));
        }
        /// Claude's box shows what the keys typed: "/exit" after the exit, empty after the Enter.
        fn echo(&self, acts: &[Act]) {
            for a in acts {
                if let Act::Press { tab, key } = a {
                    match key {
                        Press::Exit => self.set(tab, |t| t.prompt_box = Some("/exit".into())),
                        Press::Compact => self.set(tab, |t| t.prompt_box = Some("/compact".into())),
                        Press::Enter => self.set(tab, |t| t.prompt_box = Some(String::new())),
                        Press::AccountExit | Press::Interrupt => {}
                    }
                }
            }
        }
        fn step(&self, r: &mut Runner, now: u64) -> Vec<Act> {
            let tabs = self.0.borrow().clone();
            let acts = r.step(now, &|id| tabs.iter().find(|t| t.id == id).cloned());
            self.echo(&acts);
            acts
        }
        fn end(&self, r: &mut Runner, interrupt: bool, now: u64) -> Vec<Act> {
            let acts = r.end(&self.all(), interrupt, now);
            self.echo(&acts);
            acts
        }
        fn all(&self) -> Vec<TabFacts> {
            self.0.borrow().clone()
        }
        /// Claude left the tab and the shell printed its prompt.
        fn left(&self, id: &str) {
            self.set(id, |t| {
                t.claude = false;
                t.prompts += 1;
                t.at_prompt = true;
            });
        }
    }

    /// Rule 1381: an idle Claude gets "/exit", then the Enter 300 ms later, and is done at the shell's next prompt.
    #[test]
    fn an_idle_claude_gets_exit_then_enter_and_the_tab_stays() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, false, 1000), [press("a", Press::Exit)]);
        assert_eq!(r.next_due(1000), Some(1000 + ENTER_AFTER_MS));
        assert!(w.step(&mut r, 1000 + ENTER_AFTER_MS - 1).is_empty());
        assert_eq!(
            w.step(&mut r, 1000 + ENTER_AFTER_MS),
            [press("a", Press::Enter), Act::LookSoon]
        );
        // The prompt that was there before the Enter is not the shell coming back.
        assert!(w.step(&mut r, 1400).is_empty());
        w.left("a");
        assert_eq!(w.step(&mut r, 1500), [Act::LookSoon]);
        assert!(!r.active());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }

    /// Rule 1382: Wait ends a busy Claude once it is idle, however long that takes; the idle ones end at once.
    #[test]
    fn wait_ends_each_busy_claude_when_it_next_goes_idle() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![claude("a"), b]);
        let mut r = Runner::default();
        assert_eq!(
            w.end(&mut r, false, 0),
            [press("a", Press::Exit)],
            "no key for the busy one"
        );
        // Hours later it still works: nothing is pressed, and nothing is given up.
        assert!(
            !w.step(&mut r, 3_600_000)
                .iter()
                .any(|a| matches!(a, Act::Press { tab, .. } if tab == "b"))
        );
        assert!(r.tabs().contains(&"b".to_string()));
        w.set("b", |t| t.busy = false);
        let acts = w.step(&mut r, 3_600_100);
        assert!(acts.contains(&press("b", Press::Exit)), "{acts:?}");
    }

    /// Rule 1382: End now sends Escape to each busy Claude, waits for it to rest, then ends it; a turn that never rests
    /// is given up and left running.
    #[test]
    fn end_now_interrupts_first_and_gives_up_on_a_turn_that_never_rests() {
        let mut b = claude("b");
        b.busy = true;
        let mut c = claude("c");
        c.busy = true;
        let w = World::new(vec![claude("a"), b, c]);
        let mut r = Runner::default();
        let acts = w.end(&mut r, true, 0);
        assert_eq!(
            acts,
            [
                press("b", Press::Interrupt),
                press("c", Press::Interrupt),
                press("a", Press::Exit)
            ]
        );
        // Escape stops b at once, but it is looked at only after the settle.
        w.set("b", |t| t.busy = false);
        assert!(
            !w.step(&mut r, INTERRUPT_SETTLE_MS - 1)
                .contains(&press("b", Press::Exit))
        );
        assert!(
            w.step(&mut r, INTERRUPT_SETTLE_MS)
                .contains(&press("b", Press::Exit))
        );
        // c never rests: given up at the limit, never typed into.
        let acts = w.step(&mut r, INTERRUPT_WAIT_MS);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Act::Press { tab, .. } if tab == "c"))
        );
        assert!(r.take_done().contains(&("c".to_string(), Outcome::GaveUp)));
    }

    /// Rule 1381: a draft in Claude's prompt box keeps the tab (the Enter would send it), and an interrupted turn that
    /// put its words back is kept too.
    #[test]
    fn a_draft_keeps_the_tab() {
        let mut a = claude("a");
        a.prompt_box = Some("half a thought".into());
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![a, b]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, true, 0), [press("b", Press::Interrupt)]);
        w.set("b", |t| {
            t.busy = false;
            t.prompt_box = Some("the words it put back".into());
        });
        assert!(w.step(&mut r, INTERRUPT_SETTLE_MS).is_empty());
        let done = r.take_done();
        assert!(done.contains(&("a".to_string(), Outcome::KeptDraft)));
        assert!(done.contains(&("b".to_string(), Outcome::KeptDraft)));
    }

    /// Rule 1381: the Enter is checked again: a question that came up after "/exit" is never answered by it.
    #[test]
    fn a_question_after_exit_holds_the_enter_back() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.set("a", |t| t.busy = true);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::GaveUp)]);
    }

    /// Rule 1381: a shell that does not show its prompt again after the Enter is let go, as not back (the Enter went
    /// to Claude: rule 1544 still waits for the prompt).
    #[test]
    fn a_shell_that_never_comes_back_is_given_up() {
        let w = World::new(vec![claude("b")]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.step(&mut r, ENTER_AFTER_MS);
        assert!(w.step(&mut r, ENTER_AFTER_MS + LEAVE_WAIT_MS).is_empty());
        assert_eq!(r.take_done(), [("b".to_string(), Outcome::NotBack)]);
    }
    /// Rule 1380: a tab that closes, or turns remote, drops its job; nothing is typed into it.
    #[test]
    fn a_closed_tab_drops_its_job() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![b]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.set("b", |t| t.local = false);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done(), [("b".to_string(), Outcome::Gone)]);
        assert!(r.step(20, &|_| None).is_empty());
    }

    /// Rule 1381: Start types the line in each tab that can take it, with its last session; none on zero tabs.
    #[test]
    fn start_types_the_line_in_each_free_shell() {
        let mut b = shell("b");
        b.session = Some(SID.into());
        let tabs = vec![shell("a"), b, claude("c")];
        assert_eq!(
            Runner::start(&tabs),
            [
                Act::Start {
                    tab: "a".into(),
                    shell: "pwsh".into(),
                    resume: None
                },
                Act::Start {
                    tab: "b".into(),
                    shell: "pwsh".into(),
                    resume: Some(SID.into())
                },
                Act::LookSoon
            ]
        );
        assert!(Runner::start(&[claude("c")]).is_empty());
    }

    /// A Wait for idle adds no deadline of its own (the window steps it as the tab's state moves); every timed phase
    /// does.
    #[test]
    fn only_timed_phases_are_due() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![b]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        assert_eq!(r.next_due(0), None);
        let mut r = Runner::default();
        w.end(&mut r, true, 0);
        assert_eq!(r.next_due(0), Some(INTERRUPT_SETTLE_MS));
        // Past the settle, the deadline is next: a time already gone would wake the timer on every tick.
        assert_eq!(r.next_due(INTERRUPT_SETTLE_MS + 1), Some(INTERRUPT_WAIT_MS));
        // "/exit" typed: the Enter, then the echo's deadline.
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        r.end(&w.all(), false, 0);
        assert_eq!(r.next_due(0), Some(ENTER_AFTER_MS));
        assert_eq!(
            r.next_due(ENTER_AFTER_MS + 1),
            Some(ENTER_AFTER_MS + ECHO_WAIT_MS)
        );
    }

    /// Review: a second pick acts on its own tabs only; the jobs already under way go on.
    #[test]
    fn a_second_pick_leaves_the_other_jobs_alone() {
        let w = World::new(vec![claude("a"), claude("b")]);
        let mut r = Runner::default();
        let only_a: Vec<TabFacts> = w.all().into_iter().filter(|t| t.id == "a").collect();
        let acts = r.end(&only_a, false, 0);
        w.echo(&acts);
        w.step(&mut r, ENTER_AFTER_MS);
        let only_b: Vec<TabFacts> = w.all().into_iter().filter(|t| t.id == "b").collect();
        let acts = r.end(&only_b, false, 400);
        assert_eq!(acts, [press("b", Press::Exit)]);
        assert!(r.take_done().is_empty(), "a is not dropped");
        w.left("a");
        w.step(&mut r, 500);
        assert!(r.take_done().contains(&("a".to_string(), Outcome::Done)));
        assert_eq!(r.tabs(), ["b"]);
    }

    /// Review: picking again while "/exit" waits for its Enter types no second "/exit".
    #[test]
    fn a_pick_again_never_types_exit_twice() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, false, 0), [press("a", Press::Exit)]);
        assert!(w.end(&mut r, false, 100).is_empty());
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS),
            [press("a", Press::Enter), Act::LookSoon]
        );
        assert!(w.end(&mut r, true, 400).is_empty());
    }

    /// Review: the shell's prompt came after the last key, so the shell is in front, not Claude (a stale agent
    /// mark): nothing is typed.
    #[test]
    fn a_shell_at_its_prompt_gets_no_exit() {
        let mut a = claude("a");
        a.at_prompt = true;
        a.prompts = 1;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert!(w.end(&mut r, false, 0).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }

    /// Review: no prompt box on the screen (a picker, a menu, an editor): "/exit" is never typed.
    #[test]
    fn no_prompt_box_gets_no_exit() {
        let mut a = claude("a");
        a.prompt_box = None;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert!(w.end(&mut r, false, 0).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::NoPrompt)]);
    }

    /// Review: the Enter waits for "/exit" to show in the box, and is never pressed when the box shows anything
    /// else (the person typed meanwhile) or is gone.
    #[test]
    fn the_enter_waits_for_the_echo_and_never_sends_other_words() {
        let w = World::new(vec![claude("a"), claude("b"), claude("c")]);
        let mut r = Runner::default();
        r.end(&w.all(), false, 0);
        // a: the echo is late; b: the person typed too; c: the box went.
        w.set("b", |t| t.prompt_box = Some("/exit and more".into()));
        w.set("c", |t| t.prompt_box = None);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        w.set("a", |t| t.prompt_box = Some("/exit".into()));
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS + 100),
            [press("a", Press::Enter), Act::LookSoon]
        );
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        let done = r.take_done();
        assert!(
            done.contains(&("b".to_string(), Outcome::GaveUp)),
            "{done:?}"
        );
        assert!(
            done.contains(&("c".to_string(), Outcome::GaveUp)),
            "{done:?}"
        );
    }

    /// Rule 1531: "/compact" is typed only into an idle Claude's empty box; its Enter only once the box reads exactly
    /// "/compact"; then the job is done at once (no wait for the shell). Its outcome is kept apart from the ends'.
    #[test]
    fn compact_types_its_command_and_its_enter_once_echoed() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        let acts = r.compact(&w.all()[0], 0);
        assert_eq!(acts, [press("a", Press::Compact)]);
        w.echo(&acts);
        assert!(w.step(&mut r, ENTER_AFTER_MS - 1).is_empty());
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS),
            [press("a", Press::Enter)],
            "no LookSoon: the shell stays behind Claude"
        );
        assert!(!r.active());
        assert!(r.take_done().is_empty(), "no end was under way");
        assert_eq!(r.take_compacts_done(), [("a".to_string(), Outcome::Sent)]);
    }

    /// Rule 1531: Compact never waits and never interrupts: a busy tab, a draft, no box, the shell in front or another
    /// agent types nothing; a box that changed before the Enter gives up; a tab with an End under way is left alone.
    #[test]
    fn compact_gives_up_rather_than_wait_or_send_a_draft() {
        let mut busy = claude("busy");
        busy.busy = true;
        let mut draft = claude("draft");
        draft.prompt_box = Some("half a thought".into());
        let mut nobox = claude("nobox");
        nobox.prompt_box = None;
        let mut front = claude("front");
        front.at_prompt = true;
        let mut codex = shell("codex");
        codex.other_agent = true;
        let mut r = Runner::default();
        for t in [&busy, &draft, &nobox, &front, &codex] {
            assert!(r.compact(t, 0).is_empty(), "{}", t.id);
        }
        assert!(!r.active());
        assert_eq!(
            r.take_compacts_done(),
            [
                ("busy".to_string(), Outcome::GaveUp),
                ("draft".to_string(), Outcome::KeptDraft),
                ("nobox".to_string(), Outcome::NoPrompt),
                ("front".to_string(), Outcome::GaveUp),
            ]
        );
        // The person typed a key before the Enter: the box is not "/compact", so no Enter.
        let w = World::new(vec![claude("a")]);
        let acts = r.compact(&w.all()[0], 0);
        w.echo(&acts);
        w.set("a", |t| t.prompt_box = Some("/compactx".into()));
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        assert_eq!(r.take_compacts_done(), [("a".to_string(), Outcome::GaveUp)]);
        // An End typing "/exit" in a tab: Compact leaves it alone.
        let w = World::new(vec![claude("e")]);
        w.end(&mut r, false, 0);
        assert!(r.compact(&w.all()[0], 1).is_empty());
        assert_eq!(r.tabs(), ["e"]);
        assert!(r.take_compacts_done().is_empty());
    }

    /// A tab sitting on Claude's "This session belongs to another account" dialog exits with `n` (`Press::AccountExit`)
    /// instead of "/exit", and finishes Done once the shell prompt returns.
    #[test]
    fn the_account_mismatch_dialog_exits_with_n() {
        let mut a = claude("a");
        a.prompt_box = None;
        a.account_dialog = true;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert_eq!(
            w.end(&mut r, false, 0),
            [press("a", Press::AccountExit), Act::LookSoon]
        );
        assert!(r.take_done().is_empty());
        w.set("a", |t| {
            t.claude = false;
            t.account_dialog = false;
            t.at_prompt = true;
            t.prompts = 1;
        });
        assert_eq!(w.step(&mut r, 200), [Act::LookSoon]);
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }
}
