//! A plugin answers a tab's question or sends a message (`tabs.answer`, `tabs.send`, session bridge phase 3), in the
//! window. The call's thread checked the params and the rate (`ctl_app`); here everything that can have changed is
//! checked again, just before a key is written, and every outcome is logged (`plugin_answer`).
//!
//! - **Answer.** The tab is a strip shell tab of this machine, the plugin is still on in the generation that was
//!   checked and holds `input`, `tabs` and `sessions`. The tab's pending question still has the id the caller names,
//!   and is of the kind it names. The live rows show a prompt of that kind whose digest is the one `tabs.list` gave
//!   (`flare_agent::live_prompt`), with the same words. A permission prompt must have the hooks' tool, the one the
//!   caller names. Only then is the key chosen, from the words of the choices on screen: "allow once" is the plain
//!   "Yes", "deny" the "No"; an AskUserQuestion's option must be one the hooks reported, with the same options first on
//!   screen. One digit is written as a key (`PluginInput::Choose`).
//! - **Send.** The tab is a Claude tab that neither works nor asks, with Claude's prompt box on screen and empty. The
//!   text goes as a paste; its Enter follows after [`ENTER_AFTER_MS`] only if the tab still neither works nor asks
//!   and the box now holds the text.

use std::sync::Arc;
use std::time::Duration;

use flare_agent::kinds::DetectedAgent;
use flare_agent::live_prompt::{
    PermissionAnswer, PromptKind, choice_key, live_prompt, permission_key,
};
use flare_agent::question::{looks_like_question, prompt_draft, prompt_text};
use flare_ctl::text::clean_text;
use flare_ctl::{CtlError, Permission, code};
use flare_term::handle::PluginInput;
use serde_json::{Value, json};

use super::{AppCtl, UiMsg};
use crate::mods_ctl::{ModsMsg, ModsMsgBox};
use crate::pending_question::TEXT_MAX;
use crate::plugin_answer::{self, AnswerReq};
use crate::plugin_sessions::ENTER_AFTER_MS;

fn refuse(code: &str, why: &str) -> CtlError {
    CtlError::new(code, why.to_string())
}

impl AppCtl {
    /// `tabs.answer` on the UI thread (see the module's notes). Logged, done or refused.
    pub(super) fn ctl_tab_answer(
        &mut self,
        plugin: String,
        tab: String,
        id: String,
        digest: String,
        answer: AnswerReq,
        generation: u64,
    ) -> Result<Value, CtlError> {
        let r = self.tab_answer_checked(&plugin, &tab, &id, &digest, &answer, generation);
        let what = format!("{} {} to {id}", answer.kind(), answer.describe());
        self.log_plugin_action(&plugin, &tab, "answer", &what, &r);
        r
    }

    /// `tabs.send` on the UI thread (see the module's notes). Logged, done or refused.
    pub(super) fn ctl_tab_send(
        &mut self,
        plugin: String,
        tab: String,
        text: String,
        generation: u64,
    ) -> Result<Value, CtlError> {
        let r = self.tab_send_checked(&plugin, &tab, &text, generation);
        self.log_plugin_action(&plugin, &tab, "send", &text, &r);
        r
    }

    /// The tab and the plugin, as both methods need them: a strip shell tab of this machine, the plugin still on with
    /// `input`, `tabs` and `sessions`.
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
        Ok(())
    }

    fn tab_answer_checked(
        &mut self,
        plugin: &str,
        tab: &str,
        id: &str,
        digest: &str,
        answer: &AnswerReq,
        generation: u64,
    ) -> Result<Value, CtlError> {
        self.answer_scope(plugin, tab, generation)?;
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
        if !h.plugin_input(PluginInput::Choose(key)) {
            return Err(refuse(code::UNAVAILABLE, "the key could not be written"));
        }
        Ok(json!({"answered": true, "key": key, "label": label}))
    }

    fn tab_send_checked(
        &mut self,
        plugin: &str,
        tab: &str,
        text: &str,
        generation: u64,
    ) -> Result<Value, CtlError> {
        self.answer_scope(plugin, tab, generation)?;
        if !self.hub.agent_here(tab) || self.hub.agent_kind(tab) != Some(DetectedAgent::Claude) {
            return Err(refuse(
                code::BAD_PARAMS,
                "only a tab where Claude runs takes a message",
            ));
        }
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
        if !h.plugin_input(PluginInput::Paste(text)) {
            return Err(refuse(code::BAD_PARAMS, "there is nothing to type"));
        }
        let post = Arc::clone(&self.deps.post);
        let (plugin, tab) = (plugin.to_string(), tab.to_string());
        let job = move || {
            std::thread::sleep(Duration::from_millis(ENTER_AFTER_MS)); // sync-ok: a worker of its own waits
            post(UiMsg::Mods(ModsMsgBox(ModsMsg::Enter {
                plugin,
                tab,
                generation,
                send: true,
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

    /// What `tabs.list` adds to a pending question from the live rows (session bridge, phase 3): the prompt's `digest`
    /// (a `tabs.answer` names it), and for a permission prompt the `answers` its choices allow (`allow_once`, `deny`).
    /// Only when the live prompt is of the question's kind and has its words; never for a tab on another machine.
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

    /// The Enter of a `tabs.send`, due now: pressed only when the tab and the plugin still pass, the agent still
    /// neither works nor asks, and the prompt box holds the text. Logged when it is not pressed.
    pub(super) fn plugin_send_enter(&mut self, plugin: &str, tab: &str, generation: u64) {
        let pressed = self.answer_scope(plugin, tab, generation).is_ok()
            && self.hub.agent_here(tab)
            && self.claude_waits(tab).is_ok()
            && self.handle_of(tab).is_some_and(|h| {
                let rows = h.question_rows();
                !looks_like_question(&rows)
                    && prompt_draft(&rows) == Some(true)
                    && h.plugin_input(PluginInput::Enter)
            });
        if !pressed {
            let r = Err(refuse(
                code::BUSY,
                "the Enter after the message was not pressed: the tab changed",
            ));
            self.log_plugin_action(plugin, tab, "send-enter", "", &r);
        }
    }

    /// One line in the plugin's actions log (`plugin_answer`), when this run has a logs folder.
    fn log_plugin_action(
        &self,
        plugin: &str,
        tab: &str,
        action: &str,
        what: &str,
        r: &Result<Value, CtlError>,
    ) {
        let Some(logs) = self.mods.as_ref().and_then(|m| m.actions_logs.clone()) else {
            return;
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
            r,
        );
        plugin_answer::append(
            &plugin_answer::log_file(&logs, plugin),
            &line,
            plugin_answer::LOG_MAX,
        );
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
