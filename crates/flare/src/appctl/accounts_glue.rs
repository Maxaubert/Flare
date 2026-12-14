//! The window's side of the accounts (rules 1533 to 1541): the quick view's account row and menu (the only place a pick of the
//! account in use is made), the switch (new tabs get the account's variables, the usage follows it), and an account's
//! sign-in tab.

use flare_agent::kinds::{AgentKind, CLAUDE_LOGIN, CODEX_LOGIN};
use flare_tabs::tabs::TabKind;
use slint::{ModelRc, VecModel};

use super::AppCtl;
use crate::accounts::{DEFAULT_ID, account_dir, multi, var_of};
use crate::accounts_page::{AccountsMsg, Effect, Hub};
use crate::{AppWindow, QuickAccount};

/// This PC has more than one Claude account: a Claude resume lets the account in use continue a session another started
/// (rule 1543). With one account the command line stays as it was.
fn several_claude(h: &crate::accounts_page::AccountsHub) -> bool {
    h.store().of("claude").is_some_and(|x| x.list.len() > 1)
}

/// An account's picture as the window draws it (a 128 px PNG Flare made, kept until a picture changes).
fn picture(path: Option<&str>) -> (bool, slint::Image) {
    match path.and_then(crate::accounts_page::avatar_image) {
        Some(img) => (true, img),
        None => (false, slint::Image::default()),
    }
}

impl AppCtl {
    /// The window hands over the accounts (startup); Settings gets the same hub.
    pub fn set_accounts(&mut self, hub: Hub) {
        self.accounts = Some(hub);
    }

    pub(crate) fn accounts_hub(&self) -> Option<Hub> {
        self.accounts.clone()
    }

    /// A worker of the accounts answered.
    pub(super) fn on_accounts_msg(&mut self, m: AccountsMsg) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let e = hub.borrow_mut().on_msg(m);
        self.accounts_effect(e);
    }

    fn accounts_effect(&mut self, e: Effect) {
        // A read or a check may have just said an account is signed in: a move that waited for it goes on (rule 1544).
        let step = !matches!(e, Effect::Nothing);
        match e {
            Effect::Nothing => {}
            Effect::Redraw => self.accounts_redraw(),
            Effect::Switched(ai) => self.account_switched(ai),
            Effect::Added(ai) => self.account_in_use_changed(ai),
            Effect::Loaded => self.accounts_loaded(),
            Effect::SignIn(ai, id) => self.open_sign_in(ai, &id),
        }
        if step {
            // A sign-in tab that closed, or showed a new prompt, while its last check ran is read again (rule 1581).
            self.sign_in_step();
            self.account_moves_step();
        }
    }

    fn accounts_redraw(&mut self) {
        if let Some(s) = self.settings.clone()
            && let Ok(mut s) = s.try_borrow_mut()
        {
            s.accounts_changed();
        }
        self.quick_redraw();
    }

    /// The account in use of `ai` changed (rules 1535 and 1536): new tabs get its variables, and the quick view forgets
    /// the old account's numbers and asks the new one at once. A pick in the quick view also moves the open Claude tabs
    /// (rule 1544, `quick_account_picked`).
    pub(super) fn account_switched(&mut self, ai: &str) {
        if let Some(hub) = &self.accounts {
            let env = hub.borrow().tab_env();
            self.deps.host.set_account_env(env);
            self.deps
                .host
                .set_account_switch(several_claude(&hub.borrow()));
        }
        if let Some(kind) = AgentKind::parse(ai) {
            self.usage.forget(kind);
            match kind {
                AgentKind::Claude => {
                    self.quick.api_last = None;
                    self.quick.api.fresh_account();
                }
                AgentKind::Codex => {
                    self.quick.codex_note = None;
                    self.quick.codex.fresh_account();
                }
                _ => {}
            }
        }
        self.accounts_redraw();
    }

    /// The Settings page changed the account in use: removing the one in use falls back to the default (rule 1538).
    /// The open Claude tabs follow it as they follow a pick (rule 1545), so none is left on a removed account.
    pub(super) fn account_switched_in_settings(&mut self, ai: &str) {
        self.account_in_use_changed(ai);
    }

    /// The account in use of `ai` changed by a pick, an added account's finished sign-in (rule 1580) or a removal: the
    /// window follows it, and the open Claude tabs move to it (rule 1544; Codex and agy tabs are left as they are).
    fn account_in_use_changed(&mut self, ai: &str) {
        self.account_switched(ai);
        if ai == "claude"
            && let Some(hub) = self.accounts.clone()
        {
            let to = hub.borrow().store().active_id("claude").to_string();
            self.account_moves_switch(&to);
        }
    }

    /// The store was read at start (rule 1535): new tabs get the accounts in use. Only an AI whose account in use is
    /// an extra one is switched (its numbers so far were the default account's); with the default accounts alone the
    /// quick view and its sources are left exactly as they were.
    fn accounts_loaded(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let env = hub.borrow().tab_env();
        self.deps.host.set_account_env(env);
        self.deps
            .host
            .set_account_switch(several_claude(&hub.borrow()));
        let extra: Vec<&'static str> = crate::accounts::AIS
            .into_iter()
            .filter(|ai| multi(ai) && hub.borrow().store().active_id(ai) != DEFAULT_ID)
            .collect();
        if extra.is_empty() {
            self.accounts_redraw();
        }
        for ai in extra {
            self.account_switched(ai);
        }
    }

    /// An account's sign-in tab (rule 1537): a new tab in the home folder that runs the AI's own sign-in (`claude auth
    /// login`, `codex login`) with the account's folder in its variable. No agent, no reveal, no session: a plain shell
    /// that types one fixed line.
    pub(super) fn open_sign_in(&mut self, ai: &str, id: &str) {
        let marker = match ai {
            "claude" => CLAUDE_LOGIN,
            "codex" => CODEX_LOGIN,
            _ => return,
        };
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let profile = hub.borrow().profile();
        let mut env = Vec::new();
        if id != DEFAULT_ID
            && let (Some(var), Some(dir)) = (var_of(ai), account_dir(&profile, ai, id))
        {
            env.push((var.to_string(), dir.to_string_lossy().into_owned()));
        }
        let home = crate::app_facts::home();
        let tab = self.model.open_tab(home);
        self.deps.host.spawn_with(&tab, home, Some(marker), env);
        self.note_spawn(&tab, home, false);
        self.hub.on_spawned(&tab, home, None);
        hub.borrow_mut()
            .sign_in_opened(&tab, ai, id, self.hub.prompts_seen(&tab));
        self.refresh();
        self.focus_terminal();
    }

    /// The sign-in tabs (rule 1581): one whose shell shows its prompt again, or that closed, has its account read on a
    /// worker. Called on every drained batch of terminal events and on the timer.
    pub(super) fn sign_in_step(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        if !hub.borrow().signing_in() {
            return;
        }
        let open = |id: &str| self.model.state.tabs.iter().any(|t| t.id == id);
        hub.borrow_mut()
            .sign_in_step(&|id| open(id).then(|| self.hub.prompts_seen(id)));
    }

    /// The variables of a restored tab's own accounts (rule 1542). An account the store no longer has falls back to the
    /// default (no variable); before the store is read, a well-formed id is trusted.
    pub(super) fn restored_account_env(&self, picks: &[(String, String)]) -> Vec<(String, String)> {
        let Some(hub) = &self.accounts else {
            return Vec::new();
        };
        let h = hub.borrow();
        let loaded = h.loaded();
        crate::accounts::tab_env(&h.profile(), picks, &|ai, id| {
            !loaded || h.store().of(ai).is_some_and(|x| x.find(id).is_some())
        })
    }

    /// A status line report from tab `tab` counts only when the tab runs under the Claude account in use (rule 1536).
    pub(super) fn report_is_for_active_account(&self, tab: &str) -> bool {
        let Some(hub) = &self.accounts else {
            return true;
        };
        let want = hub
            .borrow()
            .tab_env()
            .into_iter()
            .find(|(k, _)| k == crate::accounts::CLAUDE_VAR)
            .map(|(_, v)| v);
        self.deps
            .host
            .tab_account_var(tab, crate::accounts::CLAUDE_VAR)
            == want
    }

    /// The account row and menu for the AI the card shows (rule 1534); none before the accounts are read. `usage_plan`
    /// is the plan the card's usage source read (rule 1529): the account in use shows it when the accounts have none
    /// for it (agy's plan comes only from its status line), so the plan still shows now that the Plan item is gone
    /// (rule 1555).
    pub(super) fn push_quick_account(
        &mut self,
        app: &AppWindow,
        ai: AgentKind,
        account_y: Option<f32>,
        usage_plan: Option<&str>,
    ) {
        let Some(hub) = self.accounts.clone() else {
            app.set_quick_account_y(-1.0);
            return;
        };
        let h = hub.borrow();
        let info = h.info();
        let lines: Vec<QuickAccount> = info
            .rows
            .iter()
            .filter(|r| r.ai == ai.as_str())
            .map(|r| {
                let (own, avatar) = picture(r.avatar.as_deref());
                QuickAccount {
                    id: r.id.as_str().into(),
                    email: r.shown_email().into(),
                    plan: match usage_plan {
                        Some(p) if r.in_use && r.plan.is_empty() => p.into(),
                        _ => r.plan.as_str().into(),
                    },
                    letter: r.initial.as_str().into(),
                    own,
                    avatar,
                    on: r.in_use,
                }
            })
            .collect();
        let current = lines.iter().find(|l| l.on).cloned();
        match (account_y, current) {
            (Some(y), Some(a)) => {
                app.set_quick_account_y(y);
                app.set_quick_account(a);
            }
            _ => {
                app.set_quick_account_y(-1.0);
                app.set_quick_account_open(false);
            }
        }
        app.set_quick_account_lines(ModelRc::new(VecModel::from(lines)));
        app.set_quick_account_can_add(multi(ai.as_str()));
    }

    /// The selected AI has an account to show on the card.
    pub(super) fn quick_has_account(&self, ai: AgentKind) -> bool {
        self.accounts.as_ref().is_some_and(|h| {
            let h = h.borrow();
            // The row shows once the account in use has an email, and always while the AI has more than one
            // account: an account not read yet (no email) never hides the menu that switches back. A lone default
            // account with no email shows nothing, as before.
            h.loaded()
                && h.store()
                    .of(ai.as_str())
                    .is_some_and(|a| a.active().email.is_some() || a.list.len() > 1)
        })
    }

    /// A line of the account menu: that account is in use from now on (rule 1534).
    pub(super) fn quick_account_picked(&mut self, id: &str) {
        let ai = self.quick_ai();
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let e = hub.borrow_mut().switch(ai.as_str(), id);
        if let Effect::Switched(ai) = e {
            self.account_in_use_changed(ai);
        }
    }

    /// The Claude account tab `tab`'s shell runs under (rule 1542): an extra account's id, else the default.
    pub(super) fn tab_claude_account(&self, tab: &str) -> String {
        crate::accounts::picks_of_env(&self.deps.host.tab_env_of(tab))
            .into_iter()
            .find(|(ai, _)| ai == "claude")
            .map_or_else(|| DEFAULT_ID.to_string(), |(_, id)| id)
    }

    /// What a move reads of a tab: the runner's facts, with the session the tab's Claude is in NOW (never the one it
    /// had before: a new Claude that has not named its session yet is not moved onto an older conversation), and the
    /// Claude account its shell runs under.
    fn move_facts(&self, id: &str) -> (crate::claude_sessions::TabFacts, String) {
        let mut f = self.claude_facts(id);
        f.session = self.hub.claude_session(id).map(str::to_string);
        (f, self.tab_claude_account(id))
    }

    /// Claude's account in use became `to` (rule 1544): every open Claude tab under another account is to move.
    pub(super) fn account_moves_switch(&mut self, to: &str) {
        let tabs: Vec<_> = self
            .model
            .state
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Shell)
            .map(|t| self.move_facts(&t.id))
            .collect();
        self.account_moves.switch(to, &tabs);
        self.account_moves_step();
    }

    /// The waiting moves go on (rule 1544): a tab at rest whose new account is signed in is handed to the runner,
    /// which types "/exit" the safe way. Called on every drained batch of terminal events, on the timer and after the
    /// accounts change.
    pub(super) fn account_moves_step(&mut self) {
        if !self.account_moves.active() {
            // A switch that found no tab to move still said why (rule 1584).
            self.account_moves_notes();
            return;
        }
        let hub = self.accounts.clone();
        let mut moves = std::mem::take(&mut self.account_moves);
        let end = moves.step(
            &|id| {
                self.model.state.tabs.iter().any(|t| t.id == id).then(|| {
                    let (mut f, account) = self.move_facts(id);
                    // An End the person asked for is under way here: the move waits (rule 1545), and drops once
                    // Claude has gone.
                    f.held = self.claude_run.holds(id);
                    (f, account)
                })
            },
            &|to| {
                hub.as_ref()
                    .map_or(Some(crate::account_moves::Why::NotSignedIn), |h| {
                        h.borrow().move_block("claude", to)
                    })
            },
        );
        let ready = moves.take_ready();
        self.account_moves = moves;
        self.account_moves_notes();
        if !end.is_empty() {
            self.claude_run_end(&end, false);
        }
        // A slow exit finished: the tab starts again under its new account (rule 1545).
        for r in ready {
            self.account_move_respawn(r);
        }
    }

    /// The reasons of the waiting moves go to the log (rule 1584): the tab and one fixed word, nothing else.
    fn account_moves_notes(&mut self) {
        for (tab, why) in self.account_moves.take_notes() {
            crate::diag_ctl::crumb(
                "account-move-wait",
                &[
                    ("tab", serde_json::Value::from(tab)),
                    ("why", serde_json::Value::from(why.word())),
                ],
            );
        }
    }

    /// The runner let tab `tab` go: a moving tab whose Claude ended starts again under its new account (rule 1544).
    pub(super) fn account_move_ended(&mut self, tab: &str, why: &crate::claude_sessions::Outcome) {
        if let Some(r) = self.account_moves.ended(tab, why) {
            self.account_move_respawn(r);
        }
    }

    /// A moved tab starts again (rule 1544), as a restored tab does: a new shell in the same tab, in the folder its
    /// session started in, under its other accounts and the new Claude account (none for the default), resuming the
    /// same session. Its account is saved for `tabs.json` by the spawn's note.
    fn account_move_respawn(&mut self, r: crate::account_moves::Respawn) {
        let Some(tab_cwd) = self
            .model
            .state
            .tabs
            .iter()
            .find(|t| t.id == r.tab && t.kind == TabKind::Shell && t.remote.is_none())
            .map(|t| t.cwd.clone())
        else {
            return;
        };
        let cwd = self
            .hub
            .agent_start_folder(&r.tab)
            .map(str::to_string)
            .unwrap_or(tab_cwd);
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let profile = hub.borrow().profile();
        let mut env: Vec<(String, String)> = self
            .deps
            .host
            .tab_env_of(&r.tab)
            .into_iter()
            .filter(|(k, _)| k != crate::accounts::CLAUDE_VAR)
            .collect();
        let known = hub
            .borrow()
            .store()
            .of("claude")
            .is_some_and(|x| x.find(&r.to).is_some());
        if r.to != DEFAULT_ID
            && known
            && let Some(dir) = account_dir(&profile, "claude", &r.to)
        {
            env.push((
                crate::accounts::CLAUDE_VAR.to_string(),
                dir.to_string_lossy().into_owned(),
            ));
        }
        if !self
            .deps
            .host
            .respawn_with(&r.tab, &cwd, Some(&r.session), env)
        {
            return;
        }
        crate::diag_ctl::crumb("account-move", &[("tab", crate::diag_ctl::txt(&r.tab))]);
        self.note_spawn(&r.tab, &cwd, true);
        self.hub.on_spawned(&r.tab, &cwd, Some(&r.session));
        self.model.set_agent(&r.tab, Some(AgentKind::Claude));
        self.model.set_session(&r.tab, Some(&r.session));
        let now = self.now();
        self.restoring
            .insert(r.tab.clone(), (AgentKind::Claude, now));
        self.refresh();
    }

    /// "Add account" in the account menu (rule 1537): a new account of the AI the card shows; its sign-in tab opens.
    pub(super) fn quick_account_add(&mut self) {
        let ai = self.quick_ai();
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let e = hub.borrow_mut().add(ai.as_str());
        self.accounts_effect(e);
    }
}
