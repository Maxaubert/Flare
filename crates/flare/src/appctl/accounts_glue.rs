//! The window's side of the accounts (rules 1533 to 1541): the quick view's account row and menu (the only place the
//! account in use changes), the switch (new tabs get the account's variables, the usage follows it), and an account's
//! sign-in tab.

use flare_agent::kinds::{AgentKind, CLAUDE_LOGIN, CODEX_LOGIN};
use slint::{ModelRc, VecModel};

use super::AppCtl;
use crate::accounts::{DEFAULT_ID, account_dir, multi, var_of};
use crate::accounts_page::{AccountsMsg, Effect, Hub};
use crate::{AppWindow, QuickAccount};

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
        match e {
            Effect::Nothing => {}
            Effect::Redraw => self.accounts_redraw(),
            Effect::Switched(ai) => self.account_switched(ai),
            Effect::Loaded => self.accounts_loaded(),
            Effect::SignIn(ai, id) => self.open_sign_in(ai, &id),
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

    /// The account in use of `ai` changed (rules 1535 and 1536): new tabs get its variables (running ones keep
    /// theirs), and the quick view forgets the old account's numbers and asks the new one at once.
    pub(super) fn account_switched(&mut self, ai: &str) {
        if let Some(hub) = &self.accounts {
            let env = hub.borrow().tab_env();
            self.deps.host.set_account_env(env);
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

    /// The store was read at start (rule 1535): new tabs get the accounts in use. Only an AI whose account in use is
    /// an extra one is switched (its numbers so far were the default account's); with the default accounts alone the
    /// quick view and its sources are left exactly as they were.
    fn accounts_loaded(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let env = hub.borrow().tab_env();
        self.deps.host.set_account_env(env);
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
        self.refresh();
        self.focus_terminal();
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

    /// The account row and menu for the AI the card shows (rule 1534); none before the accounts are read.
    pub(super) fn push_quick_account(
        &mut self,
        app: &AppWindow,
        ai: AgentKind,
        account_y: Option<f32>,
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
                    plan: r.plan.as_str().into(),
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
        self.accounts_effect(e);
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
