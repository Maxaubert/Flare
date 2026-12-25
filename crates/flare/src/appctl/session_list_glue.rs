//! `sessions.list` in the window (issue #61): the rows `flare sessions` prints. Not [`super::mods_glue`]'s `TabFact`,
//! which carries the panel and is what plugins hear.

use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_ctl::{CtlError, code};
use flare_tabs::tabs::TabKind;
use serde_json::Value;

use super::AppCtl;
use crate::session_list::{Row, to_json};

impl AppCtl {
    /// Every shell tab of the sidebar, or only `caller`'s (the tab the command ran in) when an agent is in it: an agent
    /// reads no other tab here either (S3). A hidden session is no tab of this window and is never listed.
    pub(super) fn session_list(&self, caller: Option<&str>) -> Result<Value, CtlError> {
        if !self.model.restore_done() {
            return Err(CtlError::new(
                code::BUSY,
                "Flare is still opening its saved tabs",
            ));
        }
        if let Some(tab) = caller
            && !self.is_shell_tab(tab)
        {
            return Err(CtlError::new(code::NO_TAB, "that tab is closed"));
        }
        // The rule of the tab's Close: a saved agent that is still coming back counts.
        let own = caller.filter(|tab| self.close_asks(tab));
        let rows: Vec<Row> = self
            .model
            .state
            .tabs
            .iter()
            .zip(self.model.labels())
            .filter(|(t, _)| t.kind == TabKind::Shell && own.is_none_or(|o| o == t.id))
            .map(|(t, name)| {
                // A placeholder the hub has not heard of yet has no agent.
                let (state, changed_ms) = self
                    .hub
                    .listed_state(&t.id)
                    .unwrap_or_else(|| ("none", crate::agent_hub::epoch_ms()));
                // `none` always means no agent: a session that waits for its Claude to start is not named yet.
                let here = state != "none";
                Row {
                    name,
                    folder: t.cwd.clone(),
                    machine: t.remote.as_ref().map(|m| m.id.clone()),
                    agent: self
                        .hub
                        .agent_kind(&t.id)
                        .filter(|_| here)
                        .and_then(DetectedAgent::resumable)
                        .map(AgentKind::as_str),
                    session: self
                        .hub
                        .claude_session(&t.id)
                        .filter(|_| here)
                        .map(str::to_string),
                    state,
                    changed_ms,
                }
            })
            .collect();
        Ok(to_json(&rows, own.is_some()))
    }
}
