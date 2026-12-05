//! A plugin answers a tab's question or sends a message (`tabs.answer`, `tabs.send`, session bridge phase 3), in the
//! window. The call's thread checked the params and the rate (`ctl_app`); here everything that can have changed is
//! checked again, just before a key is written, and every outcome is logged (`plugin_answer`).
//!
//! - **Answer.** The tab is a strip shell tab of this machine where Claude runs, the plugin is still on in the
//!   generation that was checked and holds `input`, `tabs` and `sessions`, and this run keeps an actions log. The tab's
//!   pending question still has the id the caller names, and is of the kind it names. The live rows show a prompt of
//!   that kind whose digest is the one `tabs.list` gave (`flare_agent::live_prompt`), with the same words. That prompt
//!   was not answered before, and nothing was typed into the tab in the last [`ANSWER_QUIET_MS`] (the screen may not
//!   show the last key's result yet). A permission prompt must have the hooks' tool, the one the caller names; a
//!   question the hooks report as taking several answers is refused. Only then is the key chosen, from the words of the
//!   choices on screen: "allow once" is the plain "Yes", "deny" the "No"; an AskUserQuestion's option must be one the
//!   hooks reported, with the same options first on screen. The log line (key, label, digest, the box's rows) is
//!   written first; if it cannot be written, nothing is pressed. Then one digit is written as a key
//!   (`PluginInput::Choose`) and the prompt is remembered as answered.
//! - **Send.** The tab is a Claude tab that neither works nor asks, with Claude's prompt box on screen and empty. The
//!   log line is written first, then the text goes as a paste; its Enter follows after [`ENTER_AFTER_MS`] only if
//!   Claude still runs there and neither works nor asks, and the box now holds that text
//!   ([`plugin_answer::box_holds`]). The Enter is logged pressed or not.

use std::sync::Arc;
use std::time::Duration;

use flare_agent::kinds::DetectedAgent;
use flare_agent::live_prompt::{
    PermissionAnswer, PromptKind, choice_key, live_prompt, permission_key,
};
use flare_agent::question::{looks_like_question, prompt_text};
use flare_ctl::text::clean_text;
use flare_ctl::{CtlError, Permission, code};
use flare_term::handle::PluginInput;
use serde_json::{Value, json};

use super::{AppCtl, UiMsg};
use crate::mods_ctl::{ModsMsg, ModsMsgBox};
use crate::pending_question::{DETAIL_MAX, TEXT_MAX};
use crate::plugin_answer::{self, ANSWER_QUIET_MS, ANSWERED_KEPT, AnswerReq};
use crate::plugin_sessions::ENTER_AFTER_MS;

fn refuse(code: &str, why: &str) -> CtlError {
    CtlError::new(code, why.to_string())
}

/// An answer that passed every check: what will be pressed and what the log keeps of it.
struct Planned {
    key: u8,
    label: String,
    detail: Option<String>,
    rows: Vec<String>,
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
        let what = format!("{} {} to {id}", answer.kind(), answer.describe());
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
        let done = Ok(json!({"answered": true, "key": plan.key, "label": plan.label}));
        let extra = json!({
            "key": plan.key,
            "label": plan.label,
            "digest": digest,
            "detail": plan.detail,
            "screen": plan.rows,
        });
        if let Err(why) = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &done) {
            log::warn!("a plugin's answer was refused: its log line could not be written: {why}");
            return Err(refuse(
                code::UNAVAILABLE,
                "the actions log could not be written, so nothing was pressed",
            ));
        }
        let pressed = self
            .handle_of(&tab)
            .is_some_and(|h| h.plugin_input(PluginInput::Choose(plan.key)));
        if !pressed {
            let r = Err(refuse(code::UNAVAILABLE, "the key could not be written"));
            let _ = self.log_plugin_action(&plugin, &tab, "answer", &what, &extra, &r);
            return r;
        }
        if let Some(m) = self.mods.as_mut() {
            if m.answered.len() >= ANSWERED_KEPT {
                m.answered.pop_front();
            }
            m.answered.push_back((tab, id, digest));
        }
        done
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
        if let Err(e) = self.tab_send_checked(&plugin, &tab, generation) {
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
        let pasted = self
            .handle_of(&tab)
            .is_some_and(|h| h.plugin_input(PluginInput::Paste(&text)));
        if !pasted {
            let r = Err(refuse(code::BAD_PARAMS, "there is nothing to type"));
            let _ = self.log_plugin_action(&plugin, &tab, "send", &text, &Value::Null, &r);
            return r;
        }
        let post = Arc::clone(&self.deps.post);
        let job = move || {
            std::thread::sleep(Duration::from_millis(ENTER_AFTER_MS)); // sync-ok: a worker of its own waits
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
        Ok(json!({"typed": true, "enter": true}))
    }

    /// The actions logs folder of this run, or None (no control channel, so no plugin can call).
    fn actions_logs(&self) -> Option<std::path::PathBuf> {
        self.mods.as_ref().and_then(|m| m.actions_logs.clone())
    }

    /// The tab and the plugin, as both methods need them: a strip shell tab of this machine, the plugin still on with
    /// `input`, `tabs` and `sessions`, and an actions log to write to.
    fn answer_scope(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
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
        if self.hub.is_remote(tab) {
            return Err(refuse(
                code::UNAVAILABLE,
                "that tab runs on another machine: answer it there",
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
    fn claude_here(&self, tab: &str) -> Result<(), CtlError> {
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
        let pending = self
            .hub
            .pending_question(tab)
            .ok_or_else(|| refuse(code::NOT_FOUND, "the tab asks nothing now"))?;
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
        let live = live_prompt(&h.question_rows()).ok_or_else(|| {
            refuse(
                code::NOT_FOUND,
                "the screen shows no prompt that can be answered now",
            )
        })?;
        let want_kind = match answer {
            AnswerReq::Permission { .. } => PromptKind::Permission,
            AnswerReq::Choice(_) => PromptKind::Choice,
        };
        if live.kind != want_kind
            || live.digest != digest
            || pending["text"].as_str() != Some(clean_text(&live.text, TEXT_MAX).as_str())
        {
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
        if h.last_typed()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(ANSWER_QUIET_MS))
        {
            return Err(refuse(
                code::BUSY,
                "the tab was typed into just now, so its screen may be behind: list the tabs again",
            ));
        }
        let key = match answer {
            AnswerReq::Permission { answer, tool } => {
                if pending["tool"].as_str() != Some(tool.as_str()) {
                    return Err(refuse(
                        code::NOT_FOUND,
                        "the prompt is not about that tool (or Flare does not know its tool), so nothing was pressed",
                    ));
                }
                permission_key(&live.options, *answer)
                    .map_err(|why| CtlError::new(code::BAD_PARAMS, why))?
            }
            AnswerReq::Choice(pick) => {
                if pending["multi"].as_bool() == Some(true) {
                    return Err(refuse(
                        code::BAD_PARAMS,
                        "this question takes several answers; only a single choice may be answered",
                    ));
                }
                let reported: Vec<String> = pending["options"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|o| o["label"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                choice_key(&live.options, &reported, pick)
                    .map_err(|why| CtlError::new(code::BAD_PARAMS, why))?
            }
        };
        let label = live
            .options
            .iter()
            .find(|o| o.number == key)
            .map(|o| clean_text(&o.label, 200))
            .unwrap_or_default();
        Ok(Planned {
            key,
            label,
            detail: pending["detail"].as_str().map(str::to_string),
            rows: live.rows,
        })
    }

    fn tab_send_checked(&self, plugin: &str, tab: &str, generation: u64) -> Result<(), CtlError> {
        self.answer_scope(plugin, tab, generation)?;
        self.claude_here(tab)?;
        self.claude_waits(tab)?;
        let h = self
            .handle_of(tab)
            .ok_or_else(|| refuse(code::UNAVAILABLE, "that tab's shell is not running"))?;
        let rows = h.question_rows();
        if looks_like_question(&rows) || prompt_text(&rows).as_deref() != Some("") {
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
    /// never for a tab on another machine.
    pub(super) fn add_live_prompt(&self, tab: &str, q: &mut Value) {
        if self.hub.is_remote(tab) {
            return;
        }
        let Some(live) = self
            .handle_of(tab)
            .and_then(|h| live_prompt(&h.question_rows()))
        else {
            return;
        };
        if q["kind"].as_str() != Some(live.kind.name())
            || q["text"].as_str() != Some(clean_text(&live.text, TEXT_MAX).as_str())
        {
            return;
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

    /// `busy` unless the tab's agent neither works nor asks.
    fn claude_waits(&self, tab: &str) -> Result<(), CtlError> {
        let ind = self.hub.indicator();
        if ind.question_ids().contains(tab) {
            return Err(refuse(
                code::BUSY,
                "the tab asks a question: answer it with tabs.answer instead",
            ));
        }
        if ind.working_ids().contains(tab) {
            return Err(refuse(
                code::BUSY,
                "the agent is working: send when it waits for a message",
            ));
        }
        Ok(())
    }

    /// The Enter of a `tabs.send`, due now: pressed only when the tab and the plugin still pass, Claude still runs
    /// there and neither works nor asks, and the prompt box holds `text`. Logged, pressed or not.
    pub(super) fn plugin_send_enter(
        &mut self,
        plugin: &str,
        tab: &str,
        generation: u64,
        text: &str,
    ) {
        let pressed = self.answer_scope(plugin, tab, generation).is_ok()
            && self.claude_here(tab).is_ok()
            && self.claude_waits(tab).is_ok()
            && self.handle_of(tab).is_some_and(|h| {
                let rows = h.question_rows();
                !looks_like_question(&rows)
                    && prompt_text(&rows).is_some_and(|b| plugin_answer::box_holds(&b, text))
                    && h.plugin_input(PluginInput::Enter)
            });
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
    fn log_plugin_action(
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
        plugin_answer::append(&file, &line, max).map_err(|e| {
            log::warn!("the plugin actions log could not be written: {e}");
            e.to_string()
        })
    }
}

/// The longest row of a prompt's `screen` in `tabs.list` (characters).
const SCREEN_ROW_MAX: usize = 400;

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
