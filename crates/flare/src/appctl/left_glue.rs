//! An agent that left its tab with no sign that the person ended it stays in `tabs.json` for a while. At a restart Windows
//! ends the console programs seconds before it tells Flare, and a save in between lost the tab's session (2026-12-29).

use std::collections::HashMap;

use flare_agent::kinds::AgentKind;

use super::AppCtl;

/// How long such an agent stays saved, and how long the hold for the session's end stands when no end comes.
const LEFT_MS: u64 = 120_000;
/// While the session is ending nothing is forgotten; this is how long after that it is asked again.
const ENDING_AGAIN_MS: u64 = 5_000;

struct Left {
    /// When it is forgotten; None when its shell ended with the session (nothing else can run there).
    until: Option<u64>,
    /// How much had been typed in the tab when it left.
    typed: u64,
}

#[derive(Default)]
pub(super) struct LeftAgents {
    tabs: HashMap<String, Left>,
    hold_until: Option<u64>,
}

impl LeftAgents {
    pub(super) fn hold(&mut self, now: u64) {
        self.hold_until = Some(now + LEFT_MS);
    }

    /// The session's end took the shell of `id`.
    pub(super) fn shell_ended(&mut self, id: &str) {
        if let Some(l) = self.tabs.get_mut(id) {
            l.until = None;
        }
    }
}

impl AppCtl {
    /// Tab `id`'s agent is about to change to `want` in the model.
    pub(super) fn note_agent_change(&mut self, id: &str, want: Option<AgentKind>) {
        if self.ended || self.model.remote_of(id).is_some() {
            return;
        }
        let Some(had) = self.model.agent_kind(id) else {
            self.note_agent_came(id, want);
            return;
        };
        // A Claude whose resume failed keeps its session its own way (rule 1609).
        if had == AgentKind::Claude && self.model.kept_session(id).is_some() {
            return;
        }
        let session = self.model.session(id).map(str::to_string);
        // Once the session's end has begun it is what ends the agents: the strip that was saved then stands.
        let ending = self.session_hold || (self.session_ending)();
        let why = if want.is_some() {
            "other-agent"
        } else if !ending && self.hub.ended_by_key(id) {
            "person"
        } else if !self.model.agent_left(id, had, session.as_deref()) {
            "other-tab"
        } else {
            // Its shell may have ended with the session before the agent was seen gone.
            let dead = self.session_hold && self.handle_of(id).is_some_and(|h| !h.takes_typing());
            let left = Left {
                until: (!dead).then(|| self.now() + LEFT_MS),
                typed: self.hub.typed_count(id),
            };
            self.left.tabs.insert(id.to_string(), left);
            // A look that missed the agent is put right in this time also when no shell prints anything.
            self.hub.ask_look(id);
            session_crumb("session-kept", id, had, session.as_deref(), "ended-itself");
            return;
        };
        session_crumb("session-forgotten", id, had, session.as_deref(), why);
    }

    /// An agent is in a tab that had none. The one that left, with nothing typed since, never left: a look at the
    /// processes missed it, and it is still in its session.
    fn note_agent_came(&mut self, id: &str, now: Option<AgentKind>) {
        let (Some(l), Some((had, session))) =
            (self.left.tabs.remove(id), self.model.left(id).cloned())
        else {
            return;
        };
        if now == Some(had) && self.hub.typed_count(id) == l.typed {
            self.model.set_session(id, session.as_deref());
        } else {
            session_crumb(
                "session-forgotten",
                id,
                had,
                session.as_deref(),
                "other-agent",
            );
        }
    }

    pub(super) fn left_due(&self) -> Option<u64> {
        if self.ended {
            return None;
        }
        let tabs = self.left.tabs.values().filter_map(|l| l.until);
        tabs.chain(self.left.hold_until).min()
    }

    /// Forgets the agents whose time is up, and ends a hold no session's end followed (another app refused it), so the
    /// tabs are saved again. True when there is something to save.
    pub(super) fn left_step(&mut self, now: u64) -> bool {
        if self.left_due().is_none_or(|t| now < t) {
            return false;
        }
        let ending = (self.session_ending)();
        let again = now + ENDING_AGAIN_MS;
        let due = |t: Option<u64>| t.is_some_and(|t| now >= t);
        let mut over = Vec::new();
        for (id, l) in self.left.tabs.iter_mut().filter(|(_, l)| due(l.until)) {
            if ending {
                l.until = Some(again);
            } else {
                over.push(id.clone());
            }
        }
        if due(self.left.hold_until) {
            self.left.hold_until = ending.then_some(again);
            self.session_hold = ending;
        }
        for id in over {
            self.left.tabs.remove(&id);
            if let Some((had, session)) = self.model.left(&id).cloned() {
                self.model.forget_left(&id);
                session_crumb(
                    "session-forgotten",
                    &id,
                    had,
                    session.as_deref(),
                    "ended-itself",
                );
            } else if self.model.agent_kind(&id).is_none()
                && self.model.state.tabs.iter().any(|t| t.id == id)
            {
                // Another tab came to be in the session, which took it from this one then.
                let txt = crate::diag_ctl::txt;
                crate::diag_ctl::crumb(
                    "session-forgotten",
                    &[("tab", txt(&id)), ("why", txt("other-tab"))],
                );
            }
        }
        !ending
    }
}

/// What became of the session of an agent that left: the tab, the agent, the session's shape (never the id) and why.
fn session_crumb(k: &str, tab: &str, agent: AgentKind, session: Option<&str>, why: &str) {
    let shape = match session {
        None => "none",
        Some(flare_tabs::restore::SESSION_NEW) => "new",
        Some(_) => "id",
    };
    let txt = crate::diag_ctl::txt;
    crate::diag_ctl::crumb(
        k,
        &[
            ("tab", txt(tab)),
            ("agent", txt(agent.as_str())),
            ("session", txt(shape)),
            ("why", txt(why)),
        ],
    );
}
