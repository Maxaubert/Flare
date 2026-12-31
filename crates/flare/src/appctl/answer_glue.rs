//! A plugin answers a tab's question or sends a message (`tabs.answer`, `tabs.send`, session bridge phase 3), in the
//! window. The call's thread checked the params and the rate (`ctl_app`); here everything that can have changed is
//! checked again, just before a key is written, and every outcome is logged (`plugin_answer`).
//!
//! - **Answer.** The tab is a strip shell tab where Claude runs (on a linked machine too, see below), the plugin is still on in the
//!   generation that was checked and holds `input`, `tabs` and `sessions`, and this run keeps an actions log. The tab's
//!   pending question still has the id the caller names, and is of the kind it names. The live rows show a prompt of
//!   that kind whose digest is the one `tabs.list` gave (`flare_agent::live_prompt`), with the same words. That prompt
//!   was not answered before, and nothing was typed into the tab in the last [`ANSWER_QUIET_MS`] (the screen may not
//!   show the last key's result yet). A permission prompt must have the hooks' tool, the one the caller names; a
//!   question the hooks report as taking several answers is refused. Only then is the key chosen, from the words of the
//!   choices on screen: "allow once" is the plain "Yes", "deny" the "No"; an AskUserQuestion's option must be one the
//!   hooks reported, with the same options first on screen. The log line (key, label, digest, the box's rows) is
//!   written first; if it cannot be written, nothing is pressed. Then one digit is written as a key
//!   (`PluginInput::Choose`) and the prompt is remembered as answered. A digit is pressed only while the cursor stands
//!   on a reported option (on the "Type something" row it would be typed as text).
//! - **Form answers** (several ticks, a typed answer, the review's Submit or Cancel; rules 1500 to 1506). The same
//!   checks, then a plan of keys from one reading of the page (`flare_agent::form_widget`), each with what the screen
//!   must show after it. The whole plan is logged before its first key, the prompt remembered as answered, and the
//!   first key pressed; the call's thread then asks for each next step ([`AppCtl::ctl_tab_answer_step`]): the tab,
//!   the plugin and Claude checked again, nobody else typed since the last key, the screen shows that key's result,
//!   then the next key. Anything else stops the plan with nothing more pressed, logged as refused. While a plan runs
//!   the tab takes no other answer, message or input from a plugin.
//! - **A linked machine** (rule 2111). Its Flare reports the question in `remote.status`; the digest, the plan and every
//!   key's result are read off this window's copy of the screen, with longer waits. Each key goes once over the link,
//!   never kept for later, and its host types it only while the question still shows there ([`AppCtl::still_asks`]). A permission prompt there is never
//!   answered from here, and no key is written while the link is down or silent.
//! - **Send.** The tab is a Claude tab, here or on a linked machine (rule 2041), that asks nothing, with Claude's prompt
//!   box on screen and empty (a grey suggestion is empty, rule 2040). The
//!   log line is written first, then the text goes as a paste; its Enter follows after [`ENTER_AFTER_MS`] only if
//!   Claude still runs there and neither works nor asks, and the box now holds that text
//!   ([`plugin_answer::box_holds`]). The Enter is logged pressed or not.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flare_agent::form_widget::{
    Expect, FormCursor, FormInput, FormPage, FormPlan, FormScreen, StepCheck, check_step,
    plan_multi, plan_review, plan_text, read_form,
};
use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_agent::live_prompt::{
    PermissionAnswer, PromptKind, choice_key, live_prompt, permission_key,
};
use flare_agent::question::{looks_like_question, prompt_text};
use flare_ctl::text::clean_text;
use flare_ctl::{CtlError, Permission, code};
use flare_term::handle::PluginInput;
use flare_term::remote_pty::{Errand, LinkState};
use serde_json::{Value, json};

use super::{AppCtl, UiMsg};
use crate::agent_send::{ChatSend, Typed};
use crate::mods_ctl::{ModsMsg, ModsMsgBox};
use crate::pending_question::{DETAIL_MAX, TEXT_MAX};
use crate::plugin_answer::{
    self, ANSWER_QUIET_MS, ANSWERED_KEPT, AnswerReq, FORM_RUN_MS, FORM_WAITS, FarKeys, FormRun,
    KeyFate, REMOTE_FORM_RUN_MS, REMOTE_FORM_WAITS, REMOTE_QUIET_MS,
};
use crate::plugin_sessions::ENTER_AFTER_MS;

fn refuse(code: &str, why: &str) -> CtlError {
    CtlError::new(code, why.to_string())
}

/// An answer that passed every check: what will be pressed and what the log keeps of it.
enum Planned {
    /// One digit.
    Key {
        key: u8,
        label: String,
        detail: Option<String>,
        rows: Vec<String>,
        /// The form's page, for a question's option.
        page: Option<FormScreen>,
    },
    /// A form answer's keys.
    Form { plan: FormPlan, rows: Vec<String> },
}

/// The reported options' words of a pending question.
fn reported_of(pending: &Value) -> Vec<String> {
    pending["options"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|o| o["label"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Where a form's page is now, for the reply.
fn page_of(now: Option<&FormScreen>) -> Value {
    match now.map(|s| &s.page) {
        Some(FormPage::Question(t)) => json!({"page": "question", "text": clean_text(t, TEXT_MAX)}),
        Some(FormPage::Review { .. }) => json!({"page": "review"}),
        None => json!({"page": "none"}),
    }
}

impl AppCtl {
    /// `tabs.answer` on the UI thread (see the module's notes). Logged, done or refused; the line of a done answer is
    /// written before its key.
    pub(super) fn ctl_tab_answer(
        &mut self,
        plugin: String,
        tab: String,
        id: String,
        digest: String,
        answer: AnswerReq,
        generation: u64,
    ) -> Result<Value, CtlError> {
        self.sweep_form_runs(None);
        let what = format!("{} {} to {id}", answer.kind(), answer.describe());
        if self.is_chat(&tab) && self.action_scope(&plugin, &tab, generation).is_ok() {
            let send = ChatSend::Answer {
                id: &id,
                digest: &digest,
                answer: &answer,
            };
            return self.chat_action(
                &plugin,
                &tab,
                "answer",
                &what,
                send,
                json!({"answered": true}),
            );
        }
        let plan = match self.tab_answer_checked(&plugin, &tab, &id, &digest, &answer, generation) {
            Ok(p) => p,
            Err(e) => {
                let r = Err(e);
                let _ = self.log_plugin_action(
                    &plugin,
                    &tab,
                    "answer",
                    &what,
                    &json!({"digest": digest}),
                    &r,
                );
                return r;
            }
        };
        let (key, label, detail, rows, page) = match plan {
            Planned::Key {
                key,
                label,
                detail,
                rows,
                page,
            } => (key, label, detail, rows, page),
            Planned::Form { plan, rows } => {
                return self.start_form_run(plugin, tab, id, digest, what, plan, rows, generation);
            }
        };
        let done = Ok(json!({"answered": true, "key": key, "label": label}));
        let extra = json!({
            "key": key,
            "label": label,
            "digest": digest,
            "detail": detail,
            "screen": rows,
        });
        if let Err(why) = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &done) {
            log::warn!("a plugin's answer was refused: its log line could not be written: {why}");
            return Err(refuse(
                code::UNAVAILABLE,
                "the actions log could not be written, so nothing was pressed",
            ));
        }
        if self.hub.is_remote(&tab) {
            return self.start_far_digit(
                plugin, tab, id, digest, what, key, page, extra, done, generation,
            );
        }
        let pressed = self.plugin_types(&tab, PluginInput::Choose(key));
        if !pressed {
            let r = Err(refuse(code::UNAVAILABLE, "the key could not be written"));
            let _ = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &r);
            return r;
        }
        self.remember_answered(tab, id, digest);
        done
    }

    /// One digit for a tab on a linked machine (rule 2111): sent once, and the answer is told only when its host typed it
    /// (`{"running": n}` till then).
    #[allow(clippy::too_many_arguments)]
    fn start_far_digit(
        &mut self,
        plugin: String,
        tab: String,
        id: String,
        digest: String,
        what: String,
        key: u8,
        page: Option<FormScreen>,
        extra: Value,
        done: Result<Value, CtlError>,
        generation: u64,
    ) -> Result<Value, CtlError> {
        let far = self.far_keys(&tab, done.ok());
        let sent = far
            .as_ref()
            .is_some_and(|far| self.press_far(&tab, far, &[b'0' + key]));
        let (Some(start), true, Some(m)) = (page, sent, self.mods.as_mut()) else {
            let r = Err(refuse(code::UNAVAILABLE, "the key could not be written"));
            let _ = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &r);
            return r;
        };
        m.form_seq += 1;
        let run = m.form_seq;
        let now = Instant::now();
        m.form_runs.insert(
            tab.clone(),
            FormRun {
                run,
                plugin,
                generation,
                what,
                digest: digest.clone(),
                plan: FormPlan {
                    steps: Vec::new(),
                    start,
                    text_row: None,
                    picked: Vec::new(),
                },
                next: 0,
                waits: 0,
                last_key: now,
                deadline: now + Duration::from_millis(REMOTE_FORM_RUN_MS),
                far,
            },
        );
        self.remember_answered(tab, id, digest);
        Ok(json!({"running": run}))
    }

    /// What the keys of an answer to `tab`'s question need when it runs on a linked machine; None for a tab here.
    fn far_keys(&self, tab: &str, digit: Option<Value>) -> Option<FarKeys> {
        if !self.hub.is_remote(tab) {
            return None;
        }
        let q = self.hub.pending_question(tab)?;
        Some(FarKeys {
            id: q["id"].as_str()?.to_string(),
            kind: q["kind"].as_str()?.to_string(),
            fate: KeyFate::default(),
            steady: 0,
            digit,
        })
    }

    /// Sends one key (or a text) of an answer to a linked machine: once, dropped when it is late, never kept for a link
    /// that comes back (rule 2111). What became of it lands in `far.fate`.
    fn press_far(&self, tab: &str, far: &FarKeys, bytes: &[u8]) -> bool {
        let mut keys = flare_term::remote_pty::decode_typing(bytes);
        let (Some(key), true) = (keys.pop(), keys.is_empty()) else {
            return false;
        };
        let (Some(live), Some(h)) = (self.model.remote_live(tab), self.handle_of(tab)) else {
            return false;
        };
        let lock = |f: &KeyFate, r| {
            *f.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = r;
        };
        lock(&far.fate, None);
        let fate = Arc::clone(&far.fate);
        h.plugin_types_far();
        live.send_errand(Errand::Answer {
            id: far.id.clone(),
            kind: far.kind.clone(),
            key,
            until: Instant::now() + Duration::from_millis(plugin_answer::REMOTE_KEY_MS),
            done: Box::new(move |r| {
                lock(&fate, Some(r));
            }),
        });
        true
    }

    /// Whether the question `id` of `kind` still shows in a tab here, for a key of an answer that came over a link
    /// (rule 2111): by the hub's pending question and by the screen now, which can be ahead of it.
    pub(super) fn still_asks(&self, tab: &str, id: &str, kind: &str) -> bool {
        let Some(q) = self.hub.pending_question(tab) else {
            return false;
        };
        let Some(live) = self
            .handle_of(tab)
            .and_then(|h| live_prompt(&h.question_rows()))
        else {
            return false;
        };
        q["id"] == id
            && q["kind"] == kind
            && live.kind.name() == kind
            && match live.kind {
                PromptKind::Choice => {
                    q["text"].as_str() == Some(clean_text(&live.text, TEXT_MAX).as_str())
                }
                PromptKind::Review => true,
                PromptKind::Permission => false,
            }
    }

    fn remember_answered(&mut self, tab: String, id: String, digest: String) {
        if let Some(m) = self.mods.as_mut() {
            if m.answered.len() >= ANSWERED_KEPT {
                m.answered.pop_front();
            }
            m.answered.push_back((tab, id, digest));
        }
    }

    /// The answer `r` to a linked machine's question surely did not settle it (rule 2111): it may be answered again.
    fn forget_answered(&mut self, tab: &str, r: &FormRun) {
        if let (Some(m), Some(far)) = (self.mods.as_mut(), &r.far) {
            m.answered
                .retain(|(t, q, d)| !(t == tab && *q == far.id && *d == r.digest));
        }
    }

    /// `busy` while a form answer is being typed into `tab` (and not past its time).
    pub(super) fn form_not_running(&self, tab: &str) -> Result<(), CtlError> {
        let running = self.mods.as_ref().is_some_and(|m| {
            m.form_runs
                .get(tab)
                .is_some_and(|r| Instant::now() <= r.deadline)
        });
        if running {
            Err(refuse(
                code::BUSY,
                "a form answer is being typed into that tab: wait for it",
            ))
        } else {
            Ok(())
        }
    }

    /// `busy` while Flare itself types in `tab` (a Remote Control tick, a Compact, an End; rule 1800): words would join
    /// its command, and an Enter would land on its panel.
    pub(super) fn flare_not_typing(&self, tab: &str) -> Result<(), CtlError> {
        if self.flare_types_in(tab) {
            return Err(refuse(
                code::BUSY,
                "Flare is typing a command of its own into that tab: try again in a moment",
            ));
        }
        Ok(())
    }

    /// A form answer that passed every check: its plan logged whole, the prompt remembered as answered, its first key
    /// pressed, and the run kept for the call's thread to step (`{"running": n}`).
    #[allow(clippy::too_many_arguments)]
    fn start_form_run(
        &mut self,
        plugin: String,
        tab: String,
        id: String,
        digest: String,
        what: String,
        plan: FormPlan,
        rows: Vec<String>,
        generation: u64,
    ) -> Result<Value, CtlError> {
        let extra = json!({
            "keys": plan.keys(),
            "picked": plan.picked,
            "digest": digest,
            "screen": rows,
        });
        let started = Ok(json!({"started": true, "keys": plan.steps.len()}));
        if let Err(why) = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &started) {
            log::warn!(
                "a plugin's form answer was refused: its log line could not be written: {why}"
            );
            return Err(refuse(
                code::UNAVAILABLE,
                "the actions log could not be written, so nothing was pressed",
            ));
        }
        let Some(first) = plan.steps.first().map(|s| s.input.clone()) else {
            return Err(refuse(code::BAD_PARAMS, "there is nothing to press"));
        };
        let far = self.far_keys(&tab, None);
        if !self.press_form_input(&tab, &first, far.as_ref()) {
            let r = Err(refuse(code::UNAVAILABLE, "the key could not be written"));
            let mut extra = extra;
            extra["pressed"] = json!(0);
            let _ = self.log_plugin_action(&plugin, &tab, "answer-stopped", &what, &extra, &r);
            return r;
        }
        self.remember_answered(tab.clone(), id, digest.clone());
        let Some(m) = self.mods.as_mut() else {
            return Err(refuse(code::UNAVAILABLE, "plugins are not running"));
        };
        m.form_seq += 1;
        let run = m.form_seq;
        let now = Instant::now();
        let time = if self.hub.is_remote(&tab) {
            REMOTE_FORM_RUN_MS
        } else {
            FORM_RUN_MS
        };
        m.form_runs.insert(
            tab,
            FormRun {
                run,
                plugin,
                generation,
                what,
                digest,
                plan,
                next: 0,
                waits: 0,
                last_key: now,
                deadline: now + Duration::from_millis(time),
                far,
            },
        );
        Ok(json!({"running": run}))
    }

    /// One key of a form answer, as a plugin's typing.
    fn press_form_input(&self, tab: &str, input: &FormInput, far: Option<&FarKeys>) -> bool {
        if self.hub.is_remote(tab) {
            let bytes = match input {
                FormInput::Key(k) => k.bytes(false),
                FormInput::Text(t) => t.as_bytes(),
            };
            return far.is_some_and(|far| self.press_far(tab, far, bytes));
        }
        let typed = match input {
            FormInput::Key(k) => PluginInput::Key(*k),
            FormInput::Text(t) => PluginInput::Type(t),
        };
        self.plugin_types(tab, typed)
    }

    /// One piece of a plugin's typing into the terminal of `tab`; false when nothing was written.
    fn plugin_types(&self, tab: &str, input: PluginInput<'_>) -> bool {
        matches!(
            self.send_to_agent(tab, None, Typed::Plugin(input)),
            Ok(true)
        )
    }

    /// The next step of the form answer `run` in `tab`, asked by the call's thread: `{"running": n}` while keys remain,
    /// the outcome when the last key's result shows, or why it stopped (logged, nothing more pressed).
    pub(super) fn ctl_tab_answer_step(
        &mut self,
        plugin: String,
        tab: String,
        run: u64,
    ) -> Result<Value, CtlError> {
        let Some(mut r) = self.mods.as_mut().and_then(|m| m.form_runs.remove(&tab)) else {
            return Err(refuse(code::NOT_FOUND, "that form answer is over"));
        };
        if r.run != run || r.plugin != plugin {
            let e = refuse(code::NOT_FOUND, "that form answer is over");
            if let Some(m) = self.mods.as_mut() {
                m.form_runs.insert(tab, r);
            }
            return Err(e);
        }
        // Every stop below comes after step `next`'s key was written: `next + 1` keys pressed.
        let pressed = r.next + 1;
        if Instant::now() > r.deadline {
            return Err(self.stop_form_run(&tab, &r, "it took too long", pressed));
        }
        if let Err(e) = self
            .answer_scope(&plugin, &tab, r.generation)
            .and_then(|()| self.claude_here(&tab))
        {
            return Err(self.stop_form_run(&tab, &r, &e.message, pressed));
        }
        let Some(h) = self.handle_of(&tab) else {
            return Err(self.stop_form_run(&tab, &r, "that tab's shell is not running", pressed));
        };
        if h.last_typed().is_some_and(|t| t > r.last_key) {
            return Err(self.stop_form_run(&tab, &r, "someone else typed into the tab", pressed));
        }
        // A key sent to a linked machine: first its host's word that it was typed (rule 2111).
        if let Some(far) = &r.far {
            let fate = far
                .fate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match (fate, &far.digit) {
                (Some(Err(fail)), _) => {
                    if !fail.unsure {
                        self.forget_answered(&tab, &r);
                    }
                    return Err(self.stop_form_run(&tab, &r, &fail.why, r.next));
                }
                (Some(Ok(())), Some(done)) => return Ok(done.clone()),
                (Some(Ok(())), None) => {}
                (None, _) => {
                    r.waits += 1;
                    if r.waits > REMOTE_FORM_WAITS {
                        let why = "the other machine did not say whether it typed the last key";
                        return Err(self.stop_form_run(&tab, &r, why, pressed));
                    }
                    if let Some(m) = self.mods.as_mut() {
                        m.form_runs.insert(tab, r);
                    }
                    return Ok(json!({"running": run}));
                }
            }
        }
        let rows = h.question_rows();
        let now = read_form(&rows);
        // The form is over only on a positive reading (rule 1510): Claude's prompt box is up under the transcript. Not
        // `prompt_text` (any two rules: a question page has them too), nor the indicator (another hook can move it).
        let gone = now.is_none() && flare_agent::question::prompt_box_up(&rows);
        let mut check = check_step(&r.plan, r.next, now.as_ref(), gone);
        if let Some(far) = r.far.as_mut() {
            // One look can find a page half drawn: only a reading that stays says that the page is wrong, or left.
            let left = r.plan.steps.get(r.next).map(|s| &s.expect) == Some(&Expect::Left);
            match check {
                StepCheck::Wrong(_) => far.steady += 1,
                StepCheck::Done if left && !gone => far.steady += 1,
                _ => far.steady = 0,
            }
            if (1..plugin_answer::REMOTE_STEADY_LOOKS).contains(&far.steady) {
                check = StepCheck::Wait;
            }
        }
        match check {
            StepCheck::Wait => {
                r.waits += 1;
                let most = if self.hub.is_remote(&tab) {
                    REMOTE_FORM_WAITS
                } else {
                    FORM_WAITS
                };
                if r.waits > most {
                    let why = if r.next + 1 == r.plan.steps.len() {
                        "the result of the last key is unknown (the screen showed neither the form nor Claude's \
                         prompt box)"
                            .to_string()
                    } else {
                        format!("the screen did not show the result of key {}", r.next + 1)
                    };
                    return Err(self.stop_form_run(&tab, &r, &why, pressed));
                }
            }
            StepCheck::Wrong(why) => {
                // Only keys that stay on the page were typed: the question there is still to be answered.
                if r.far.is_some() && r.next + 1 < r.plan.steps.len() {
                    self.forget_answered(&tab, &r);
                }
                return Err(self.stop_form_run(&tab, &r, &why, pressed));
            }
            StepCheck::Done => {
                if let Some(far) = r.far.as_mut() {
                    far.steady = 0;
                }
                r.next += 1;
                r.waits = 0;
                if r.next == r.plan.steps.len() {
                    let done = Ok(json!({
                        "answered": true,
                        "keys": r.plan.steps.len(),
                        "picked": r.plan.picked,
                        "now": page_of(now.as_ref()),
                    }));
                    let _ = self.log_plugin_action(
                        &plugin,
                        &tab,
                        "answer-done",
                        &r.what,
                        &json!({"digest": r.digest, "keys": r.plan.keys()}),
                        &done,
                    );
                    return done;
                }
                let input = r.plan.steps[r.next].input.clone();
                if !self.press_form_input(&tab, &input, r.far.as_ref()) {
                    // Keys 1 to `next` were written; this one was not.
                    let pressed = r.next;
                    return Err(self.stop_form_run(
                        &tab,
                        &r,
                        "the key could not be written",
                        pressed,
                    ));
                }
                r.last_key = Instant::now();
            }
        }
        if let Some(m) = self.mods.as_mut() {
            m.form_runs.insert(tab, r);
        }
        Ok(json!({"running": run}))
    }

    /// Form answers that can go no further, taken out and logged as stopped (rule 1511): past their time (the call's
    /// thread stopped asking for steps), in a tab that closed, or of a plugin that is off or is `off` now. Called from
    /// the window's entry points, so a dead run never stays without its "answer-stopped" line.
    pub(super) fn sweep_form_runs(&mut self, off: Option<&str>) {
        let Some(m) = self.mods.as_ref() else {
            return;
        };
        let now = Instant::now();
        let dead: Vec<(String, &'static str)> = m
            .form_runs
            .iter()
            .filter_map(|(tab, r)| {
                let why = if off == Some(r.plugin.as_str())
                    || self.plugin_still_on(&r.plugin, r.generation).is_err()
                {
                    "the plugin was turned off"
                } else if !self.is_shell_tab(tab) {
                    "that tab is closed"
                } else if now > r.deadline {
                    "it took too long"
                } else {
                    return None;
                };
                Some((tab.clone(), why))
            })
            .collect();
        for (tab, why) in dead {
            let Some(r) = self.mods.as_mut().and_then(|m| m.form_runs.remove(&tab)) else {
                continue;
            };
            let _ = self.stop_form_run(&tab, &r, why, r.next + 1);
        }
    }

    /// A form answer stops (the run was taken out already): logged as refused with how far it got, `pressed` keys.
    fn stop_form_run(&self, tab: &str, r: &FormRun, why: &str, pressed: usize) -> CtlError {
        let e = CtlError::new(
            code::NOT_FOUND,
            format!(
                "stopped after {pressed} of {} keys: {why}. Nothing more was pressed: list the sessions again to see \
                 where the form stands",
                r.plan.steps.len().max(1)
            ),
        );
        let _ = self.log_plugin_action(
            &r.plugin,
            tab,
            "answer-stopped",
            &r.what,
            &json!({"digest": r.digest, "keys": r.plan.keys(), "pressed": pressed}),
            &Err(e.clone()),
        );
        e
    }

    /// `tabs.send` on the UI thread (see the module's notes). Logged, done or refused; the line of a done send is
    /// written before the paste.
    pub(super) fn ctl_tab_send(
        &mut self,
        plugin: String,
        tab: String,
        text: String,
        generation: u64,
    ) -> Result<Value, CtlError> {
        self.sweep_form_runs(None);
        if self.is_chat(&tab) && self.action_scope(&plugin, &tab, generation).is_ok() {
            return self.chat_action(
                &plugin,
                &tab,
                "send",
                &text,
                ChatSend::Message(&text),
                json!({"typed": true, "enter": true}),
            );
        }
        let working = self.hub.indicator().working_ids().contains(&tab);
        let checked = self
            .tab_send_checked(&plugin, &tab, generation)
            .and_then(|()| {
                // A remote tab's state is its host's last word, which can be behind its screen.
                if (working || self.hub.is_remote(&tab)) && plugin_answer::could_be_a_key(&text) {
                    return Err(refuse(
                        code::BUSY,
                        "the agent works or runs on another machine, and a message this short could answer a prompt that comes up: use words, \
                         or send it when the agent waits",
                    ));
                }
                Ok(())
            });
        if let Err(e) = checked {
            let r = Err(e);
            let _ = self.log_plugin_action(&plugin, &tab, "send", &text, &Value::Null, &r);
            return r;
        }
        let typed = Ok(json!({"typed": true}));
        if let Err(why) = self.log_plugin_action(&plugin, &tab, "send", &text, &Value::Null, &typed)
        {
            log::warn!("a plugin's send was refused: its log line could not be written: {why}");
            return Err(refuse(
                code::UNAVAILABLE,
                "the actions log could not be written, so nothing was typed",
            ));
        }
        let pasted = self.plugin_types(&tab, PluginInput::Paste(&text));
        if !pasted {
            let r = Err(refuse(code::BAD_PARAMS, "there is nothing to type"));
            let _ = self.log_plugin_action(&plugin, &tab, "send", &text, &Value::Null, &r);
            return r;
        }
        let post = Arc::clone(&self.deps.post);
        // A remote tab's box shows the words only after a trip to its machine and back.
        let wait = if self.hub.is_remote(&tab) {
            REMOTE_ENTER_AFTER_MS
        } else {
            ENTER_AFTER_MS
        };
        let job = move || {
            std::thread::sleep(Duration::from_millis(wait)); // sync-ok: a worker of its own waits
            post(UiMsg::Mods(ModsMsgBox(ModsMsg::Enter {
                plugin,
                tab,
                generation,
                send: Some(text),
            })));
        };
        if let Err(e) = std::thread::Builder::new()
            .name("flare-plugin-send".into())
            .spawn(job)
        {
            log::warn!("a plugin's send could not schedule its Enter: {e}");
            return Ok(json!({"typed": true, "enter": false}));
        }
        let mut sent = json!({"typed": true, "enter": true});
        if working {
            // Claude reads it when it can, not at once.
            sent["queued"] = json!(true);
        }
        Ok(sent)
    }

    /// The actions logs folder of this run, or None (no control channel, so no plugin can call).
    fn actions_logs(&self) -> Option<std::path::PathBuf> {
        self.mods.as_ref().and_then(|m| m.actions_logs.clone())
    }

    /// [`AppCtl::plugin_scope`] for an answer. A remote tab's machine must answer on a live link now, before every key
    /// (rule 2111): a link that is down keeps what is typed and would press it later, on whatever shows then.
    fn answer_scope(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
        self.plugin_scope(plugin, tab, generation)?;
        if self.hub.is_remote(tab)
            && self
                .model
                .remote_live(tab)
                .is_none_or(|l| l.silent() || l.link() != LinkState::Live)
        {
            return Err(refuse(
                code::UNAVAILABLE,
                "the other machine does not answer now, so nothing was pressed",
            ));
        }
        Ok(())
    }

    /// Whether a plugin may answer the question `q` of `tab`. A remote tab's needs its host's report of it (an older
    /// Flare there sends none), and a permission prompt there is answered in its tab only (rule 2111).
    fn answerable(&self, tab: &str, q: &Value) -> Result<(), CtlError> {
        if !self.hub.is_remote(tab) {
            return Ok(());
        }
        if !self.hub.host_reports_question(tab) {
            return Err(refuse(
                code::UNAVAILABLE,
                "that tab runs on another machine whose Flare does not report its question: answer it in its tab, or \
                 update Flare there",
            ));
        }
        if !matches!(q["kind"].as_str(), Some("choice" | "review")) {
            return Err(refuse(
                code::UNAVAILABLE,
                "a permission prompt on another machine is answered in its tab only",
            ));
        }
        Ok(())
    }

    /// The tab and the plugin, as both methods need them: a strip shell tab, the plugin still on with `input`, `tabs`
    /// and `sessions`, and an actions log to write to.
    /// Never a chat: what was planned for the terminal's screen ends when the tab became one.
    fn plugin_scope(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
        self.action_scope(plugin, tab, generation)?;
        if self.is_chat(tab) {
            return Err(refuse(code::UNAVAILABLE, "that tab is a chat now"));
        }
        Ok(())
    }

    /// What a terminal and a chat both need for an answer or a message.
    fn action_scope(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
        if !self.is_shell_tab(tab) {
            return Err(refuse(code::NO_TAB, "that tab is closed"));
        }
        self.plugin_still_on(plugin, generation)?;
        if ![Permission::Input, Permission::Tabs, Permission::Sessions]
            .into_iter()
            .all(|p| self.plugin_holds(plugin, p))
        {
            return Err(refuse(
                code::FORBIDDEN,
                "answering and sending need the input, tabs and sessions permissions together",
            ));
        }
        if self.actions_logs().is_none() {
            return Err(refuse(
                code::UNAVAILABLE,
                "this run of Flare keeps no actions log, so nothing is answered or sent",
            ));
        }
        Ok(())
    }

    /// `bad_params` unless Claude runs in the tab now.
    pub(super) fn claude_here(&self, tab: &str) -> Result<(), CtlError> {
        if self.hub.agent_here(tab) && self.hub.agent_kind(tab) == Some(DetectedAgent::Claude) {
            Ok(())
        } else {
            Err(refuse(
                code::BAD_PARAMS,
                "only a tab where Claude runs is answered or takes a message",
            ))
        }
    }

    fn tab_answer_checked(
        &self,
        plugin: &str,
        tab: &str,
        id: &str,
        digest: &str,
        answer: &AnswerReq,
        generation: u64,
    ) -> Result<Planned, CtlError> {
        self.answer_scope(plugin, tab, generation)?;
        self.claude_here(tab)?;
        self.form_not_running(tab)?;
        let pending = self
            .hub
            .pending_question(tab)
            .ok_or_else(|| refuse(code::NOT_FOUND, "the tab asks nothing now"))?;
        self.answerable(tab, &pending)?;
        if pending["id"].as_str() != Some(id) {
            return Err(refuse(
                code::NOT_FOUND,
                "that question is no longer the one the tab shows: list the tabs again",
            ));
        }
        if pending["kind"].as_str() != Some(answer.kind()) {
            return Err(refuse(
                code::BAD_PARAMS,
                "the tab's question is of another kind",
            ));
        }
        let h = self
            .handle_of(tab)
            .ok_or_else(|| refuse(code::UNAVAILABLE, "that tab's shell is not running"))?;
        // One reading of the screen: the digest is checked and the keys planned on the same rows.
        let rows = h.question_rows();
        let live = live_prompt(&rows).ok_or_else(|| {
            refuse(
                code::NOT_FOUND,
                "the screen shows no prompt that can be answered now",
            )
        })?;
        let want_kind = match answer {
            AnswerReq::Permission { .. } => PromptKind::Permission,
            AnswerReq::Choice(_) | AnswerReq::Several(_) | AnswerReq::Typed(_) => {
                PromptKind::Choice
            }
            AnswerReq::Review { .. } => PromptKind::Review,
        };
        // A review has no words of its own in the pending question: its digest holds its rows.
        let words_match = want_kind == PromptKind::Review
            || pending["text"].as_str() == Some(clean_text(&live.text, TEXT_MAX).as_str());
        if live.kind != want_kind || live.digest != digest || !words_match {
            return Err(refuse(
                code::NOT_FOUND,
                "the prompt on screen is not the one tabs.list gave, so nothing was pressed",
            ));
        }
        let seen = self.mods.as_ref().is_some_and(|m| {
            m.answered
                .iter()
                .any(|(t, q, d)| t == tab && q == id && d == digest)
        });
        if seen {
            return Err(refuse(
                code::NOT_FOUND,
                "that prompt was answered already, so nothing was pressed: list the tabs again",
            ));
        }
        let quiet = if self.hub.is_remote(tab) {
            REMOTE_QUIET_MS
        } else {
            ANSWER_QUIET_MS
        };
        if h.last_typed()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(quiet))
        {
            return Err(refuse(
                code::BUSY,
                "the tab was typed into just now, so its screen may be behind: list the tabs again",
            ));
        }
        let bad = |why: String| CtlError::new(code::BAD_PARAMS, why);
        let form = || {
            read_form(&rows).ok_or_else(|| {
                refuse(
                    code::NOT_FOUND,
                    "the form on screen cannot be read whole, so nothing was pressed",
                )
            })
        };
        let several = pending["multi"].as_bool();
        let key = match answer {
            AnswerReq::Permission { answer, tool } => {
                if pending["tool"].as_str() != Some(tool.as_str()) {
                    return Err(refuse(
                        code::NOT_FOUND,
                        "the prompt is not about that tool (or Flare does not know its tool), so nothing was pressed",
                    ));
                }
                permission_key(&live.options, *answer).map_err(bad)?
            }
            AnswerReq::Choice(pick) => {
                if several == Some(true) {
                    return Err(refuse(
                        code::BAD_PARAMS,
                        "this question takes several answers: give the options to tick (labels)",
                    ));
                }
                let reported = reported_of(&pending);
                let key = choice_key(&live.options, &reported, pick).map_err(bad)?;
                // A digit is a key only while the cursor stands on an option: on the "Type something" row it would be
                // typed into the answer.
                let on_option = matches!(
                    form()?.cursor,
                    Some(FormCursor::Option(c)) if usize::from(c) <= reported.len()
                );
                if !on_option {
                    return Err(refuse(
                        code::BUSY,
                        "the cursor is not on one of the options (on the Type something row a digit would be typed \
                         into it), so nothing was pressed",
                    ));
                }
                key
            }
            AnswerReq::Several(labels) => {
                if several != Some(true) {
                    return Err(refuse(
                        code::BAD_PARAMS,
                        "this question takes one answer: give one option (index or label)",
                    ));
                }
                let plan = plan_multi(&form()?, &reported_of(&pending), labels).map_err(bad)?;
                return Ok(Planned::Form {
                    plan,
                    rows: live.rows,
                });
            }
            AnswerReq::Typed(text) => {
                if several != Some(false) {
                    return Err(refuse(
                        code::BAD_PARAMS,
                        "a typed answer is only for a question that takes one answer",
                    ));
                }
                let plan = plan_text(&form()?, &reported_of(&pending), text).map_err(bad)?;
                return Ok(Planned::Form {
                    plan,
                    rows: live.rows,
                });
            }
            AnswerReq::Review { action, form: key } => {
                let screen = form()?;
                if screen.form() != *key {
                    return Err(refuse(
                        code::NOT_FOUND,
                        "the review on screen belongs to another form, so nothing was pressed",
                    ));
                }
                // The review lists each answer by its question's words (2.1.301) or by its tab label (2.1.351).
                let asked: Vec<&str> = ["questions", "headers"]
                    .iter()
                    .filter_map(|k| pending[*k].as_array())
                    .flat_map(|a| a.iter().filter_map(Value::as_str))
                    .collect();
                let FormPage::Review { answers, .. } = &screen.page else {
                    return Err(refuse(code::NOT_FOUND, "the screen shows no review"));
                };
                let ours = !asked.is_empty()
                    && answers.iter().all(|(q, _)| {
                        asked.iter().any(|a| {
                            flare_agent::form_widget::norm(a) == flare_agent::form_widget::norm(q)
                        })
                    });
                if !ours {
                    return Err(refuse(
                        code::NOT_FOUND,
                        "the review lists a question this form's hooks did not report, so nothing was pressed",
                    ));
                }
                let plan = plan_review(&screen, *action).map_err(bad)?;
                return Ok(Planned::Form {
                    plan,
                    rows: live.rows,
                });
            }
        };
        let label = live
            .options
            .iter()
            .find(|o| o.number == key)
            .map(|o| clean_text(&o.label, 200))
            .unwrap_or_default();
        Ok(Planned::Key {
            key,
            label,
            detail: pending["detail"].as_str().map(str::to_string),
            page: read_form(&rows),
            rows: live.rows,
        })
    }

    fn tab_send_checked(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
        self.plugin_scope(plugin, tab, generation)?;
        self.machine_answers(tab)?;
        self.claude_here(tab)?;
        self.claude_does_not_ask(tab)?;
        self.form_not_running(tab)?;
        self.flare_not_typing(tab)?;
        if self.send_would_answer(tab) {
            return Err(refuse(
                code::BUSY,
                "Claude shows something that waits for an answer, so nothing was typed",
            ));
        }
        let h = self
            .handle_of(tab)
            .ok_or_else(|| refuse(code::UNAVAILABLE, "that tab's shell is not running"))?;
        let rows = h.question_rows();
        // Claude's suggestion stands in the box in grey: the plain rows have it as words, the prompt reader knows it is
        // not typed (rule 2040).
        let empty = prompt_text(&rows).is_some_and(|t| t.is_empty() || t == QUEUED_HINT)
            || super::review_glue::prompt_refusal(
                AgentKind::Claude,
                &h.with_emu_quiet(|em| em.prompt_screen()),
            )
            .is_none();
        if looks_like_question(&rows) || !empty {
            return Err(refuse(
                code::BUSY,
                "Claude's prompt box is not on screen and empty, so nothing was typed",
            ));
        }
        Ok(())
    }

    /// What `tabs.list` adds to a pending question from the live rows (session bridge, phase 3): the prompt's `digest`
    /// (a `tabs.answer` names it), `screen`, the rows the digest covers (the whole box: decide on these, not on the
    /// hooks' `detail`), `detail_cut` when the hooks' preview was cut, and for a permission prompt the `answers` its
    /// choices allow (`allow_once`, `deny`). Only when the live prompt is of the question's kind and has its words;
    /// for a tab on another machine only a question its host reports and that may be answered from here (rule 2111), read
    /// off this window's own copy of its screen.
    pub(super) fn add_live_prompt(&self, tab: &str, q: &mut Value) {
        if self.answerable(tab, q).is_err() {
            return;
        }
        let Some(rows) = self.handle_of(tab).map(|h| h.question_rows()) else {
            return;
        };
        let Some(live) = live_prompt(&rows) else {
            return;
        };
        let is_review = live.kind == PromptKind::Review;
        if q["kind"].as_str() != Some(live.kind.name())
            || (!is_review && q["text"].as_str() != Some(clean_text(&live.text, TEXT_MAX).as_str()))
        {
            return;
        }
        if live.kind != PromptKind::Permission {
            add_form(q, read_form(&rows).as_ref());
        }
        q["digest"] = json!(live.digest);
        q["screen"] = json!(
            live.rows
                .iter()
                .map(|r| clean_text(r, SCREEN_ROW_MAX))
                .collect::<Vec<_>>()
        );
        if let Some(d) = q["detail"].as_str() {
            q["detail_cut"] = json!(d.chars().count() > DETAIL_MAX);
        }
        if live.kind == PromptKind::Permission {
            q["answers"] = json!(permission_answers(&live.options));
        }
    }

    /// `unavailable` for a remote tab whose machine does not answer now (rule 2041): what is typed at it would land
    /// whenever it comes back, on whatever it shows then.
    fn machine_answers(&self, tab: &str) -> Result<(), CtlError> {
        if self
            .model
            .remote_live(tab)
            .is_some_and(flare_term::remote_pty::RemoteLive::silent)
        {
            return Err(refuse(
                code::UNAVAILABLE,
                "the other machine does not answer now, so nothing was typed",
            ));
        }
        Ok(())
    }

    /// Claude shows something the Enter of a message would answer. A remote tab is read off this window's copy of its
    /// screen too (rule 2041): its host's word can be behind.
    fn send_would_answer(&self, tab: &str) -> bool {
        self.claude_asks_on_screen(tab) || (self.hub.is_remote(tab) && self.claude_screen_asks(tab))
    }

    /// The workflows that run in this Claude tab now, as `tabs.list` gives them to a plugin that may read sessions
    /// (rule 2042): name, agents done and in all, and the time so far. Read off the screen, a remote tab's too.
    pub(super) fn running_workflows(&self, tab: &str) -> Option<Value> {
        if self.claude_here(tab).is_err() {
            return None;
        }
        let rows = self.handle_of(tab)?.question_rows();
        let all = flare_agent::background::workflows(&rows);
        (!all.is_empty()).then(|| {
            all.iter()
                .map(|w| {
                    json!({"name": clean_text(&w.name, 200), "done": w.done, "total": w.total, "time": w.time})
                })
                .collect()
        })
    }

    /// `busy` when the tab's agent asks a question. One that works is fine: Claude queues what is sent meanwhile and reads
    /// it when it can (rule 1802).
    fn claude_does_not_ask(&self, tab: &str) -> Result<(), CtlError> {
        let ind = self.hub.indicator();
        if ind.question_ids().contains(tab) {
            return Err(refuse(
                code::BUSY,
                "the tab asks a question: answer it with tabs.answer instead",
            ));
        }
        Ok(())
    }

    /// The Enter of a `tabs.send`, due now: pressed only when the tab and the plugin still pass, Claude still runs
    /// there and asks nothing, and the prompt box holds `text`. Logged, pressed or not.
    pub(super) fn plugin_send_enter(
        &mut self,
        plugin: &str,
        tab: &str,
        generation: u64,
        text: &str,
    ) {
        let pressed = self.plugin_scope(plugin, tab, generation).is_ok()
            && self.claude_here(tab).is_ok()
            && self.claude_does_not_ask(tab).is_ok()
            && self.form_not_running(tab).is_ok()
            && !self.send_would_answer(tab)
            && self.machine_answers(tab).is_ok()
            && self.handle_of(tab).is_some_and(|h| {
                let rows = h.question_rows();
                !looks_like_question(&rows)
                    && prompt_text(&rows).is_some_and(|b| plugin_answer::box_holds(&b, text))
            })
            && self.plugin_types(tab, PluginInput::Enter);
        let r = if pressed {
            Ok(json!({"enter": true}))
        } else {
            Err(refuse(
                code::BUSY,
                "the Enter after the message was not pressed: the tab changed",
            ))
        };
        let _ = self.log_plugin_action(plugin, tab, "send-enter", "", &Value::Null, &r);
    }

    /// A refusal on the call's thread (`ctl_app`), logged here with the window's: it goes to the refused log.
    pub(super) fn ctl_log_refused(
        &self,
        plugin: &str,
        tab: &str,
        action: &str,
        what: &str,
        err: CtlError,
    ) -> Result<Value, CtlError> {
        let _ = self.log_plugin_action(plugin, tab, action, what, &Value::Null, &Err(err));
        Ok(json!({}))
    }

    /// One line in the plugin's actions log (done) or refused log (`plugin_answer`). Err when there is no logs
    /// folder or the line could not be written; a done action is then not carried out.
    pub(super) fn log_plugin_action(
        &self,
        plugin: &str,
        tab: &str,
        action: &str,
        what: &str,
        extra: &Value,
        r: &Result<Value, CtlError>,
    ) -> Result<(), String> {
        let Some(logs) = self.actions_logs() else {
            return Err("this run keeps no actions log".into());
        };
        let title = self
            .tab_facts()
            .into_iter()
            .find(|f| f.id == tab)
            .map(|f| f.title)
            .unwrap_or_default();
        let line = plugin_answer::log_line(
            plugin_answer::now_ms(),
            plugin,
            tab,
            &title,
            action,
            what,
            extra,
            r,
        );
        let (file, max) = if r.is_ok() {
            (
                plugin_answer::log_file(&logs, plugin),
                plugin_answer::LOG_MAX,
            )
        } else {
            (
                plugin_answer::refused_file(&logs, plugin),
                plugin_answer::REFUSED_MAX,
            )
        };
        // A form answer that stopped after some of its keys pressed them: its line goes to the actions log too (with
        // `pressed`), beside the plan logged before its first key, where refused calls can never roll it away.
        if action == "answer-stopped" {
            let _ = plugin_answer::append(
                &plugin_answer::log_file(&logs, plugin),
                &line,
                plugin_answer::LOG_MAX,
            );
        }
        plugin_answer::append(&file, &line, max).map_err(|e| {
            log::warn!("the plugin actions log could not be written: {e}");
            e.to_string()
        })
    }
}

/// What Claude's empty prompt box shows while messages wait in its queue
/// (`flare-term/tests/fixtures/claude_box`, `queued-placeholder`).
/// How long the Enter of a message to a remote tab waits for the words to show in its box (rule 2041).
const REMOTE_ENTER_AFTER_MS: u64 = 1200;

const QUEUED_HINT: &str = "Press up to edit queued messages";

/// The longest row of a prompt's `screen` in `tabs.list` (characters).
const SCREEN_ROW_MAX: usize = 400;

/// What `tabs.list` adds to a form's question or review from its page on screen (rules 1504 and 1505): `form` (the
/// form's key, the same on every page of one form; a review answer names it), `tabs` (each question's tab label and
/// whether it has an answer), `index` and `total` kept only when the hooks' count of questions matches the tabs; for a
/// question with check boxes the options `ticked` now, for one that takes one answer `typed_answer` (its "Type
/// something" row is empty and takes text); for the review the `review_answers` listed, `complete`, and the `actions`
/// it allows. With no form read, `index` and `total` go too.
fn add_form(q: &mut Value, form: Option<&FormScreen>) {
    let Some(f) = form else {
        if let Value::Object(m) = q {
            m.remove("index");
            m.remove("total");
        }
        return;
    };
    q["form"] = json!(f.form());
    q["tabs"] = json!(
        f.tabs
            .iter()
            .map(|t| json!({"label": clean_text(&t.label, 100), "answered": t.answered}))
            .collect::<Vec<_>>()
    );
    if q["total"].as_u64() != Some(f.tabs.len() as u64)
        && let Value::Object(m) = q
    {
        m.remove("index");
        m.remove("total");
    }
    match &f.page {
        FormPage::Question(_) => {
            let reported = reported_of(q);
            if q["multi"].as_bool() == Some(true) {
                q["ticked"] = json!(f.ticked());
            } else if q["multi"].as_bool() == Some(false) {
                let free = f.options.get(reported.len()).is_some_and(|o| {
                    o.tick.is_none()
                        && o.more.is_empty()
                        && flare_agent::form_widget::is_type_row(&o.label)
                });
                q["typed_answer"] = json!(free);
            }
        }
        FormPage::Review { answers, complete } => {
            q["review_answers"] = json!(
                answers
                    .iter()
                    .map(|(question, answer)| json!({
                        "question": clean_text(question, TEXT_MAX),
                        "answer": clean_text(answer, TEXT_MAX),
                    }))
                    .collect::<Vec<_>>()
            );
            q["complete"] = json!(complete);
            q["actions"] = if *complete {
                json!(["submit", "cancel"])
            } else {
                json!(["cancel"])
            };
        }
    }
}

/// What a permission prompt on these rows may be answered with, for `tabs.list`: the answers whose key exists.
pub(super) fn permission_answers(
    options: &[flare_agent::live_prompt::LiveOption],
) -> Vec<&'static str> {
    [PermissionAnswer::AllowOnce, PermissionAnswer::Deny]
        .into_iter()
        .filter(|a| permission_key(options, *a).is_ok())
        .map(PermissionAnswer::name)
        .collect()
}
