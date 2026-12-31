//! Claude's plan in the side panel (issue #498): the hook's report brings the plan, the panel opens when the question
//! "Would you like to proceed?" shows, and Start or Change answers it with keys.
//!
//! Nothing is pressed unless the live rows show that question at that moment (`flare_agent::plan`). An answer is a few
//! keys, each pressed only when the screen shows what the one before it did:
//! - Start with every step: the number of Claude's first "Yes".
//! - Start with some: the number of "Tell Claude what to change", the words that name the steps, then Shift+Tab, which
//!   approves the plan with these words.
//! - Change: the number of "Tell Claude what to change", and the keys go to the terminal, where the person types.
//!
//! Any other typing in the tab stops it. The panel goes with the question, however it was answered, and what the panel
//! showed before is back. A tab whose panel shows a web page, an app or a device keeps it: the plan stays in the terminal
//! there, as it does for a plan with no list of steps and on a tab of another computer.

use std::rc::Rc;
use std::time::{Duration, Instant};

use flare_agent::form_widget::FormKey;
use flare_agent::plan::{Plan, PlanAsk, plan_ask, some_steps};
use flare_surfaces::TabPanel;
use flare_term::handle::{PluginInput, TermHandle};
use slint::{Model, ModelRc, VecModel};

use super::AppCtl;
use crate::agent_send::Typed;
use crate::{AppWindow, PlanRow};

/// The panel's number in `panel.slint`.
const KIND_PLAN: i32 = 8;
/// How long the question may take to show after the hook's report (ms).
const SHOW_MS: u64 = 5_000;
/// How long the question is off the screen before it counts as answered: a repaint shows half a screen (ms).
const GONE_MS: u64 = 400;
/// An answer that is not done by then stops.
const RUN: Duration = Duration::from_secs(4);

const STUCK: &str = "That did not work. Answer in the terminal.";
const TYPED: &str = "You typed in the terminal. Answer there.";

enum Goal {
    All,
    Some(String),
    Change,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Act {
    Press(u8),
    Up,
    Words(String),
    BackTab,
}

struct Run {
    goal: Goal,
    last: Option<Act>,
    /// When the last key was written: a later one is not ours.
    typed: Option<Instant>,
    until: Instant,
}

pub(super) struct PlanUi {
    plan: Plan,
    kept: Vec<bool>,
    at: i32,
    came: u64,
    /// The question was on the screen.
    asked: bool,
    gone: Option<u64>,
    /// What the tab's panel showed before; `Some(None)` is nothing. None: the plan did not take the panel.
    before: Option<Option<TabPanel>>,
    run: Option<Run>,
    /// Claude's first answer starts it in auto mode.
    auto: bool,
    note: &'static str,
}

/// What to press now for `goal`, or None to wait. The same key never goes twice in a row.
fn next_act(goal: &Goal, ask: &PlanAsk, last: Option<&Act>) -> Option<Act> {
    let at = ask.at?;
    let act = match goal {
        // A digit on that row would be typed as a word.
        Goal::All if at == ask.change => Act::Up,
        Goal::All => Act::Press(ask.start),
        _ if at != ask.change => Act::Press(ask.change),
        Goal::Change => return None,
        Goal::Some(words) => match &ask.typed {
            None => Act::Words(words.clone()),
            Some(t) if same_words(t, words) => Act::BackTab,
            Some(_) => return None,
        },
    };
    (last != Some(&act)).then_some(act)
}

/// The screen may break a line inside the words.
fn same_words(a: &str, b: &str) -> bool {
    let bare = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    bare(a) == bare(b)
}

fn key_of(act: &Act) -> Typed<'_> {
    Typed::Plugin(match act {
        Act::Press(n) => PluginInput::Choose(*n),
        Act::Up => PluginInput::Key(FormKey::Up),
        Act::Words(w) => PluginInput::Type(w),
        Act::BackTab => PluginInput::Key(FormKey::BackTab),
    })
}

impl PlanUi {
    fn count(&self) -> usize {
        self.kept.iter().filter(|k| **k).count()
    }

    fn start_label(&self) -> String {
        match self.count() {
            n if n == self.kept.len() => "Start".to_string(),
            0 => "Start".to_string(),
            1 => "Start 1 step".to_string(),
            n => format!("Start {n} steps"),
        }
    }
}

impl AppCtl {
    /// The hook of a tab here said which plan Claude is about to ask about. An earlier plan of the tab ends first, also
    /// when this one cannot be shown: the question that comes is not about the old one.
    pub(crate) fn plan_came(&mut self, tab: &str, plan: Plan) {
        self.plan_end(tab);
        // A chat asks about its plan by itself.
        if plan.steps.is_empty() || !self.is_shell_tab(tab) || self.is_chat(tab) {
            return;
        }
        let kept = vec![true; plan.steps.len()];
        self.plans.insert(
            tab.to_string(),
            PlanUi {
                plan,
                kept,
                at: -1,
                came: self.now(),
                asked: false,
                gone: None,
                before: None,
                run: None,
                auto: false,
                note: "",
            },
        );
        self.kick();
    }

    /// The plan of `tab` is over: the panel shows what it showed before.
    pub(super) fn plan_end(&mut self, tab: &str) {
        let Some(ui) = self.plans.remove(tab) else {
            return;
        };
        if let Some(before) = ui.before
            && self.panels.end_plan(tab, before)
        {
            self.refresh();
            self.panel_changed(tab);
        }
    }

    /// Something is waited for: the question to show or to go, or a key's result.
    pub(super) fn plan_due(&self) -> Option<u64> {
        self.plans
            .values()
            .any(|p| !p.asked || p.gone.is_some() || p.run.is_some())
            .then(|| self.now())
    }

    /// Looks at the tabs that have a plan (after output, and on the timer while something is due).
    pub(super) fn plan_step(&mut self) {
        if self.plans.is_empty() {
            return;
        }
        let tabs: Vec<String> = self.plans.keys().cloned().collect();
        for tab in tabs {
            self.plan_look(&tab);
        }
        self.kick();
    }

    fn plan_look(&mut self, tab: &str) {
        let now = self.now();
        let Some(h) = self.handle_of(tab) else {
            return self.plan_end(tab);
        };
        let ask = plan_ask(&h.question_rows());
        let Some(ui) = self.plans.get_mut(tab) else {
            return;
        };
        let Some(ask) = ask else {
            let since = if ui.asked {
                *ui.gone.get_or_insert(now)
            } else {
                ui.came
            };
            let wait = if ui.asked { GONE_MS } else { SHOW_MS };
            if now.saturating_sub(since) >= wait {
                self.plan_end(tab);
            }
            return;
        };
        ui.gone = None;
        ui.auto = ask.start_words.to_lowercase().contains("auto mode");
        if !ui.asked {
            ui.asked = true;
            if let Some(before) = self.panels.show_plan(tab) {
                if let Some(ui) = self.plans.get_mut(tab) {
                    ui.before = Some(before);
                }
                self.refresh();
                self.panel_changed(tab);
            }
            return;
        }
        self.plan_run(tab, &h, &ask);
    }

    /// The next key of the answer under way.
    fn plan_run(&mut self, tab: &str, h: &TermHandle, ask: &PlanAsk) {
        let Some(run) = self.plans.get(tab).and_then(|ui| ui.run.as_ref()) else {
            return;
        };
        let mine = run
            .typed
            .is_none_or(|t| h.last_typed().is_none_or(|l| l <= t));
        let stop = if !mine {
            Some(TYPED)
        } else if Instant::now() > run.until {
            Some(STUCK)
        } else if matches!(run.goal, Goal::Change) && ask.at == Some(ask.change) {
            self.plan_stop(tab, "");
            return self.focus_terminal();
        } else if let Some(act) = next_act(&run.goal, ask, run.last.as_ref()) {
            if self.send_to_agent(tab, None, key_of(&act)) == Ok(true) {
                if let Some(run) = self.plans.get_mut(tab).and_then(|ui| ui.run.as_mut()) {
                    run.last = Some(act);
                    run.typed = Some(Instant::now());
                }
                None
            } else {
                Some(STUCK)
            }
        } else {
            None
        };
        if let Some(why) = stop {
            self.plan_stop(tab, why);
        }
    }

    fn plan_stop(&mut self, tab: &str, why: &'static str) {
        if let Some(ui) = self.plans.get_mut(tab) {
            ui.run = None;
            ui.note = why;
        }
        self.refresh();
    }

    /// The front tab, when its panel shows its plan.
    fn plan_tab(&self) -> Option<String> {
        let tab = self.front_id()?;
        (self.plans.contains_key(&tab) && self.panels.plan_open(&tab)).then_some(tab)
    }

    fn plan_answer(&mut self, goal: Goal) {
        let Some(tab) = self.plan_tab() else { return };
        if self.flare_not_typing(&tab).is_err() || self.form_not_running(&tab).is_err() {
            return self.plan_stop(&tab, STUCK);
        }
        if let Some(ui) = self.plans.get_mut(&tab)
            && ui.run.is_none()
            && ui.gone.is_none()
        {
            ui.note = "";
            ui.run = Some(Run {
                goal,
                last: None,
                typed: None,
                until: Instant::now() + RUN,
            });
            self.plan_step();
            self.refresh();
        }
    }

    pub(super) fn plan_start(&mut self) {
        let Some(ui) = self.plan_tab().and_then(|t| self.plans.get(&t)) else {
            return;
        };
        let goal = match (ui.count(), some_steps(&ui.plan.steps, &ui.kept)) {
            (0, _) => return,
            (_, Some(words)) => Goal::Some(words),
            _ => Goal::All,
        };
        self.plan_answer(goal);
    }

    pub(super) fn plan_change(&mut self) {
        self.plan_answer(Goal::Change);
    }

    pub(super) fn plan_toggled(&mut self, i: i32) {
        let Some(tab) = self.plan_tab() else { return };
        if let (Some(ui), Ok(i)) = (self.plans.get_mut(&tab), usize::try_from(i))
            && ui.run.is_none()
            && let Some(k) = ui.kept.get_mut(i)
        {
            *k = !*k;
            ui.at = i32::try_from(i).unwrap_or(-1);
            self.refresh();
        }
    }

    /// Up, Down and Space while the panel has the keys.
    pub(super) fn plan_key(&mut self, key: &str) {
        let Some(tab) = self.plan_tab() else { return };
        let Some(ui) = self.plans.get_mut(&tab) else {
            return;
        };
        let last = i32::try_from(ui.kept.len()).unwrap_or(1) - 1;
        match key {
            "up" => ui.at = (ui.at - 1).max(0),
            "down" => ui.at = (ui.at + 1).min(last),
            _ => {
                let at = ui.at;
                return self.plan_toggled(at);
            }
        }
        self.refresh();
    }

    /// The plan of the front tab on the window (every refresh, after the other panels).
    pub(super) fn sync_plan(&mut self, app: &AppWindow) {
        let ui = self.plan_tab().and_then(|t| self.plans.get(&t));
        let Some(ui) = ui else {
            if app.get_panel_kind() == KIND_PLAN {
                app.set_panel_kind(0);
                app.set_panel_title("".into());
                app.set_panel_sub("".into());
                app.set_panel_plan_rows(ModelRc::default());
                app.set_panel_plan_name("".into());
            }
            return;
        };
        let rows: Vec<PlanRow> = ui
            .plan
            .steps
            .iter()
            .zip(&ui.kept)
            .map(|(text, kept)| PlanRow {
                text: text.as_str().into(),
                kept: *kept,
            })
            .collect();
        let (n, all) = (ui.count(), ui.kept.len());
        app.set_panel_kind(KIND_PLAN);
        app.set_panel_title("Plan".into());
        app.set_panel_sub(
            match (n == all, all) {
                (true, 1) => "1 step".to_string(),
                (true, _) => format!("{all} steps"),
                _ => format!("{n} of {all} steps"),
            }
            .into(),
        );
        app.set_panel_note("".into());
        app.set_panel_plan_name(ui.plan.title.as_str().into());
        // Changed in place: new rows would drop the hover and the keys' mark on every tick.
        let old = app.get_panel_plan_rows();
        let same =
            old.row_count() == rows.len() && old.iter().zip(&rows).all(|(a, b)| a.text == b.text);
        if same {
            for (i, r) in rows.into_iter().enumerate() {
                if old.row_data(i).as_ref() != Some(&r) {
                    old.set_row_data(i, r);
                }
            }
        } else {
            app.set_panel_plan_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
        }
        app.set_panel_plan_at(ui.at);
        app.set_panel_plan_live(ui.run.is_none());
        app.set_panel_plan_can_start(n > 0);
        app.set_panel_plan_start_label(ui.start_label().into());
        app.set_panel_plan_hint_warns(!ui.note.is_empty());
        app.set_panel_plan_hint(
            if !ui.note.is_empty() {
                ui.note
            } else if ui.auto {
                "Claude starts in auto mode"
            } else {
                ""
            }
            .into(),
        );
    }
}
