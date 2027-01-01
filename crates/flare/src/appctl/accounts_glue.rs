//! The window's side of the accounts (rules 1533 to 1541): the quick view's account row and menu (the only place a pick of the
//! account in use is made), the switch (new tabs get the account's variables, the usage follows it), and an account's
//! sign-in tab.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use flare_agent::kinds::{AgentKind, CLAUDE_LOGIN, CLAUDE_NEW, CODEX_LOGIN};
use flare_agent::signal::is_session_id;
use flare_tabs::restore::is_unsafe_restore_folder;
use flare_tabs::tabs::TabKind;

use super::{AppCtl, UiMsg};
use crate::account_limits::AccountUse;
use crate::accounts::{DEFAULT_ID, account_dir, multi, var_of};
use crate::accounts_page::{AccountsMsg, Effect, Hub, Kept};
use crate::quick_items::FRESH_FOR_S;
use crate::usage_api::Failure;
use crate::{AppWindow, QuickAccount};

/// A tab and the number of prompts its hooks have reported: one turn of it.
pub(super) type Turn = (String, u64);

/// Who made a live switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwitchedBy {
    /// Flare itself, at the limit.
    Flare,
    /// The person picked the account, or added it.
    Person,
    /// The person pressed Undo: no stopped tab goes on for it, and each waits as before.
    Undo,
    /// A removal or the start: every wait ends.
    Quiet,
}

/// How long the account toast shows (rule 1667).
pub(super) const ACCOUNT_TOAST_MS: u64 = 8_000;
/// What a Claude tab that does not read the live login counts as being on, with the live switch on (rules 1662 and
/// 1734): never the account in use, so it moves once.
const PRE_LIVE: &str = "+pre-live";
const CLAUDE_VAR_NAME: &str = crate::accounts::CLAUDE_VAR;

/// This PC has, or had, more than one Claude account: a Claude resume lets the account in use continue a session
/// another started (rules 1543 and 1602). With the one account it always had, the command line stays as it was.
fn several_claude(h: &crate::accounts_page::AccountsHub) -> bool {
    h.store().claude.several()
}

/// An account's picture as the window draws it (a 128 px PNG Flare made, kept until a picture changes).
fn picture(path: Option<&str>) -> (bool, slint::Image) {
    match path.and_then(crate::accounts_page::avatar_image) {
        Some(img) => (true, img),
        None => (false, slint::Image::default()),
    }
}

/// The word the card's row shows in its plan's place, and a line of the account menu in its limit's, when its login is
/// odd (rule 1606).
fn notice_word(n: Option<&flare_settings::accounts::Notice>) -> &'static str {
    use flare_settings::accounts::Notice;
    match n {
        Some(Notice::Changed { .. }) => "Login changed",
        Some(Notice::Same) => "Same login",
        None => "",
    }
}

/// Another login took the account's place, and the person has not said that it may stay.
fn login_changed(r: &flare_settings::page::accounts::AccountRow) -> bool {
    use flare_settings::accounts::Notice;
    matches!(r.notice, Some(Notice::Changed { .. }))
}

/// How long after a look that found a program of the shell's own running the next one comes (rule 1608).
const LOOK_AGAIN_MS: u64 = 30_000;

/// What Claude prints when the session it was to resume is not in its folder (seen 2026-12-14), with no spaces: the
/// words may wrap at the window's edge.
const NOT_FOUND: &str = "NoconversationfoundwithsessionID:";

/// Why a resume counts as failed, as the log's fixed word (rule 2047): `not-found` (Claude said so itself), `no-screen`
/// (it never showed), else `ended-early` (it ended before anything was typed).
fn resume_why(not_found: bool, never_came: bool) -> &'static str {
    match (not_found, never_came) {
        (true, _) => "not-found",
        (_, true) => "no-screen",
        _ => "ended-early",
    }
}

/// What a worker found of a tab that is to leave a removed account (rule 1608).
#[derive(Debug)]
pub struct TabChecked {
    tab: String,
    /// The state the look was for: the shell's prompt count, and whether Claude ran there.
    state: (u64, bool),
    /// The shell runs no program of its own, and its folder is there.
    free: bool,
    /// The session whose resume failed is in the user's own store.
    kept: bool,
}

/// One look at a tab: for which state, when, and the answer (free, kept).
struct Look {
    state: (u64, bool),
    at: u64,
    answer: Option<(bool, bool)>,
}

/// A resume that failed (rule 1609): the folder it ran in, and the shell's prompt count then.
struct Failed {
    folder: String,
    prompts: u64,
}

/// The tabs that are to leave a removed account (rules 1608 and 1609).
pub(super) struct Leaving {
    looks: HashMap<String, Look>,
    failed: HashMap<String, Failed>,
    /// Restored tabs whose Claude never showed.
    pub(super) never_came: HashSet<String>,
    /// Whether the shell with this process id runs nothing. BLOCKING (a process snapshot, on a worker).
    pub(super) shell_free: Arc<dyn Fn(u32) -> bool + Send + Sync>,
}

impl Default for Leaving {
    fn default() -> Self {
        // No test looks at this PC's processes: a fake shell's id may be a real program's.
        let shell_free: Arc<dyn Fn(u32) -> bool + Send + Sync> = if cfg!(test) {
            Arc::new(|_| true)
        } else {
            Arc::new(|pid| {
                flare_win::procs::snapshot_processes(&[pid], &|_| false)
                    .is_some_and(|rows| rows.iter().all(|r| r.ppid != pid))
            })
        };
        Leaving {
            looks: HashMap::new(),
            failed: HashMap::new(),
            never_came: HashSet::new(),
            shell_free,
        }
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
        self.auto_switch_notes();
        // The readings the automatic switch waited for, or the switch itself: with every tab stopped nothing else wakes
        // the window to go on with it.
        if self.auto_poll {
            self.claude_step();
        }
    }

    pub(super) fn accounts_effect(&mut self, e: Effect) {
        // A read or a check may have just said an account is signed in: a move that waited for it goes on (rule 1544).
        let step = !matches!(e, Effect::Nothing | Effect::Limits | Effect::LimitsInUse(_));
        match e {
            Effect::Nothing => {}
            Effect::Limits => self.quick_redraw(),
            Effect::LimitsInUse(ai) => self.account_limits_late(ai),
            Effect::Redraw => self.accounts_redraw(),
            Effect::Switched(ai) => self.account_switched(ai),
            Effect::Added(ai) => self.account_in_use_changed(ai),
            Effect::Removed(ai, in_use) => self.account_removed(ai, in_use),
            Effect::Listed(ai) => self.account_removed(ai, false),
            Effect::Loaded => {
                self.accounts_loaded();
                self.last_use_shows();
            }
            Effect::LastUse => self.last_use_shows(),
            Effect::SignIn(ai, id) => self.open_sign_in(ai, &id),
            Effect::LiveSwitched {
                from,
                to,
                auto,
                undo,
                quiet,
                moved,
            } => {
                let by = match (auto, undo, quiet) {
                    (true, ..) => SwitchedBy::Flare,
                    (_, _, true) => SwitchedBy::Quiet,
                    (_, true, _) => SwitchedBy::Undo,
                    _ => SwitchedBy::Person,
                };
                self.live_switched(&from, &to, by, quiet, moved);
            }
            Effect::LiveFailed { still_on } => {
                let name = self
                    .accounts
                    .as_ref()
                    .map(|h| h.borrow().claude_name(&still_on));
                self.account_toast(
                    &format!("Couldn't switch. Still on {}.", name.unwrap_or_default()),
                    None,
                );
                self.accounts_redraw();
            }
            Effect::LiveRestored => {
                if let Some(r) = crate::claude_relay::running() {
                    r.switched();
                }
            }
            Effect::LiveElsewhere => {
                let on = self.rc_on_lately();
                self.rc_account_changed(on);
            }
            Effect::AllAtLimit => self.account_toast("All accounts are at their limit.", None),
        }
        if step {
            // A sign-in tab that closed, or showed a new prompt, while its last check ran is read again (rule 1587).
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

    /// A live switch made `to` live (rules 1660, 1666 and 1730): the tabs follow on their next message (with the relay
    /// fallback, after its settle time), new tabs and the usage follow, tabs that do not read the live login move the
    /// old way, and the toast says so.
    fn live_switched(&mut self, from: &str, to: &str, by: SwitchedBy, quiet: bool, moved: bool) {
        if moved && let Some(r) = crate::claude_relay::running() {
            r.switched();
        }
        let relay = (self.accounts.as_ref()).is_some_and(|h| h.borrow().relay_on());
        // Claude turns Remote Control off for another account: what is on now comes back (rule 2232).
        let rc_on = (moved || from != to).then(|| self.rc_on_now());
        let auto = by == SwitchedBy::Flare;
        // `from != to` and not moved: another Flare on this computer made `to` live first.
        let changed = from != to;
        // The tabs that stopped at the limit go on after a switch by itself and after one by hand (rule 1862).
        let go = if changed && matches!(by, SwitchedBy::Flare | SwitchedBy::Person) {
            // With the relay a tab takes the new login only after its settle time.
            let after = if relay {
                crate::accounts_page::READINGS_WAIT_S
            } else {
                crate::auto_msg::AFTER_SWITCH_S
            };
            let stopped = self.limit_tabs.len();
            let go = self.limit_tabs_go_on(to, after, !auto);
            let word = if auto { "switched" } else { "by-hand" };
            auto_switch_crumb(word, &[("tabs", go), ("stopped", stopped)]);
            self.account_follows("claude");
            go
        } else if by == SwitchedBy::Undo {
            let now = self.auto_msg.now();
            self.auto_msg.limits.undone(now);
            self.account_follows("claude");
            0
        } else {
            self.account_switched("claude");
            0
        };
        if moved || changed {
            self.limit_refused.clear();
            self.limit_turns = (self.session_ids())
                .map(|id| (id.to_string(), self.hub.prompt_hooks(id)))
                .collect();
        }
        self.account_moves_switch(to);
        if let Some(on) = rc_on {
            self.rc_account_changed(on);
        }
        if quiet || from == to {
            return;
        }
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let (was, now) = {
            let h = hub.borrow();
            (h.claude_name(from), h.claude_name(to))
        };
        let tail = match go {
            0 => String::new(),
            1 => " 1 tab goes on by itself.".to_string(),
            n => format!(" {n} tabs go on by themselves."),
        };
        let text = if auto {
            format!("Limit reached on {was}. Switched to {now}.{tail}")
        } else if relay {
            let secs = crate::claude_relay::SETTLE.as_secs();
            format!("Switched to {now}. Tabs follow in {secs} s.{tail}")
        } else {
            format!("Switched to {now}. Tabs follow on their next message.{tail}")
        };
        self.account_toast(&text, Some(from.to_string()));
    }

    /// The account toast (rule 1667, mockup B1: the StagedToast look, one line, Undo when `undo` names the account to
    /// go back to). It goes after [`ACCOUNT_TOAST_MS`].
    pub(super) fn account_toast(&mut self, text: &str, undo: Option<String>) {
        let Some(app) = self.app() else { return };
        app.set_account_toast(text.into());
        app.set_account_toast_button(if undo.is_some() { "Undo" } else { "" }.into());
        self.account_undo = undo;
        let weak = self.me.clone();
        crate::timer_registry::set("account.toast", ACCOUNT_TOAST_MS, false, move || {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
            {
                c.account_undo = None;
                if let Some(app) = c.app() {
                    app.set_account_toast("".into());
                    app.set_account_toast_button("".into());
                }
            }
        });
    }

    /// Undo on the account toast: back to the account in use before (rule 1667).
    pub(super) fn account_toast_clicked(&mut self) {
        if let Some(app) = self.app() {
            app.set_account_toast("".into());
            app.set_account_toast_button("".into());
        }
        let Some(back) = self.account_undo.take() else {
            return;
        };
        if let Some(hub) = self.accounts.clone() {
            hub.borrow_mut().undo_live(&back);
        }
    }

    /// The window's timer with the live switch on (rules 1665, 1666, 1732 and 1733): the live-file watch, the limits
    /// seen and switching by itself.
    pub(super) fn live_step(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        if !hub.borrow().live_mode() {
            return;
        }
        let on = flare_settings::agent_prefs::auto_switch_on(&self.deps.prefs);
        // The hub is not held across the redraw `auto_poll_step` may run.
        let several = several_claude(&hub.borrow());
        let relay = hub.borrow().relay_on();
        self.auto_poll_step(on && several);
        if several {
            self.rc_look_lately();
        }
        // A tab that follows the live login and whose turn just stopped at the rate limit (Claude's own `rate_limit`
        // StopFailure, after its retries): a limit seen, and the usage is asked again now (rule 1733). A turn counts
        // once: one still stopped from before is not seen again. The sessions other computers opened here run on this
        // login too.
        let limited: HashSet<Turn> = self
            .session_ids()
            .filter(|id| {
                // A chat with another agent says nothing about Claude's account.
                let chat = self.model.chat_of(id);
                !chat.is_some_and(|c| c.agent != AgentKind::Claude)
                    && self.hub.failed_kind(id) == Some("rate_limit")
                    && self.tab_on_live_login(id)
            })
            .map(|id| (id.to_string(), self.hub.prompt_hooks(id)))
            .collect();
        // Whether a usage reading may come soon enough to judge a refused call.
        let mut ask = false;
        let fresh: Vec<Turn> = limited.difference(&self.limit_tabs).cloned().collect();
        if !fresh.is_empty() {
            self.quick.api.poke();
            ask = (self.quick.api.next_in()).is_some_and(|s| s < crate::auto_switch::JUDGE_S);
            let why = match (several, on) {
                (false, _) => "one-account",
                (true, false) => "off",
                (true, true) => "limit",
            };
            auto_switch_crumb(why, &[("tabs", fresh.len()), ("stopped", limited.len())]);
        }
        for turn in fresh {
            // With the relay a new turn too can end on the old login, until its settle time is over.
            let ours = !relay && !self.limit_turns.contains(&turn);
            let fable = self.tab_on_fable(&turn.0);
            if hub.borrow_mut().limit_seen(fable, ours, ask) {
                self.limit_refused.insert(turn);
            }
        }
        self.limit_tabs = limited;
        // Every tab that was refused is in use again, or closed: what it was refused switches nothing later.
        if !relay && !self.limit_refused.is_empty() {
            let still = &self.limit_tabs;
            self.limit_refused.retain(|t| still.contains(t));
            if self.limit_refused.is_empty() {
                hub.borrow_mut().limit_gone();
            }
        }
        // The relay fallback's usage headers (rule 1731), only while it runs.
        for seen in relay
            .then(crate::claude_relay::take_seen)
            .unwrap_or_default()
        {
            let mut h = hub.borrow_mut();
            let (five, week) = seen.percents();
            if five.is_some() || week.is_some() {
                h.usage_seen(
                    crate::auto_switch::Reading {
                        five_hour: five,
                        weekly: week,
                        fable: None,
                    },
                    // One call's own numbers judge no other call that was refused.
                    None,
                );
            }
            if seen.at_limit() {
                h.limit_seen(false, false, false);
            }
        }
        let e = {
            let mut h = hub.borrow_mut();
            h.live_tick();
            h.auto_step(on)
        };
        if !matches!(e, Effect::Nothing) {
            self.accounts_effect(e);
        }
        self.auto_switch_notes();
    }

    /// Why the automatic switch did or did nothing goes to the log: one fixed word each.
    fn auto_switch_notes(&mut self) {
        let notes = (self.accounts.as_ref()).map(|h| h.borrow_mut().take_auto_notes());
        for why in notes.unwrap_or_default() {
            auto_switch_crumb(why, &[]);
        }
    }

    /// The tabs of this window and the sessions other computers opened here.
    fn session_ids(&self) -> impl Iterator<Item = &str> {
        let hidden = self.model.hidden().iter().map(|h| h.tab.id.as_str());
        let tabs = self.model.state.tabs.iter().map(|t| t.id.as_str());
        tabs.chain(hidden)
    }

    /// The usage call runs while switching by itself is on, whatever the quick view shows (rule 1733): with no relay it
    /// is the reading of the account in use. Off again, the quick view decides as before.
    fn auto_poll_step(&mut self, want: bool) {
        if want == self.auto_poll {
            return;
        }
        self.auto_poll = want;
        self.quick_redraw();
        if want {
            self.quick.api.set_running(true);
        }
    }

    /// A Claude tab whose calls go out on this PC's live login (rule 1733): one that runs here and reads the live login.
    pub(super) fn tab_on_live_login(&self, id: &str) -> bool {
        self.session_runs_here(id) && self.tab_follows_live(id)
    }

    /// [`AppCtl::tab_runs_here`], or a session another computer opened here: its Claude runs on this computer too.
    pub(super) fn session_runs_here(&self, id: &str) -> bool {
        self.tab_runs_here(id) || (self.model.is_hidden(id) && !self.tab_in_wsl(id))
    }

    fn tab_in_wsl(&self, id: &str) -> bool {
        self.handle_of(id)
            .and_then(|h| h.shell_id())
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("wsl"))
    }

    /// A local shell tab (never another machine's), not in WSL (its Claude reads the Linux home).
    pub(super) fn tab_runs_here(&self, id: &str) -> bool {
        let local = self
            .model
            .state
            .tabs
            .iter()
            .any(|t| t.id == id && t.kind == TabKind::Shell && t.remote.is_none());
        local && !self.tab_in_wsl(id) && !self.hub.is_remote(id)
    }

    /// Whether tab `id` reads the live login (rules 1662 and 1734): it follows a switch by itself and is never ended and
    /// resumed for one. With the relay fallback, a tab with this Flare's relay address; by default, a tab with no
    /// Claude folder and no relay address of its own (an old relay's would point at a port no one serves).
    pub(super) fn tab_follows_live(&self, id: &str) -> bool {
        let Some(hub) = &self.accounts else {
            return false;
        };
        let h = hub.borrow();
        if !h.live_mode() {
            return false;
        }
        let env = self.deps.host.tab_env_of(id);
        match h.relay_url() {
            Some(url) => crate::claude_relay::follows(&env, &url),
            None => env.iter().all(|(k, v)| {
                (k != CLAUDE_VAR_NAME || v.is_empty()) && k != crate::claude_relay::BASE_VAR
            }),
        }
    }

    /// New tabs get the variables of the accounts in use (rule 1535), and a Claude resume its leave to cross accounts
    /// (rule 1543).
    fn accounts_to_host(&self) {
        if let Some(hub) = &self.accounts {
            let env = hub.borrow().tab_env();
            self.deps.host.set_account_env(env);
            self.deps
                .host
                .set_account_switch(several_claude(&hub.borrow()));
        }
    }

    /// The account in use of `ai` changed (rules 1535 and 1536): new tabs get its variables, and the quick view forgets
    /// the old account's numbers and asks the new one at once, unless that account's own floor or back-off holds (rule
    /// 1410); until its answer, what was last read of it shows when that is at most 5 minutes old, else the dash: the
    /// card has no age to say (the popover's list of accounts has an older one, dim). A pick in the quick view also
    /// moves the open Claude tabs (rule 1544, `quick_account_picked`).
    ///
    /// No tab that stopped at the old account's limit goes on after it: a live switch does that (`live_switched`), not
    /// a removal or the old move.
    pub(super) fn account_switched(&mut self, ai: &str) {
        if AgentKind::parse(ai) == Some(AgentKind::Claude) {
            self.auto_msg.limits.cancel_all("account");
        }
        self.account_follows(ai);
    }

    /// The window's side of [`AppCtl::account_switched`] alone.
    fn account_follows(&mut self, ai: &str) {
        self.accounts_to_host();
        if let Some(kind) = AgentKind::parse(ai) {
            let left = match kind {
                AgentKind::Claude => {
                    let failed = self.quick.api_last.and_then(Result::err).map(|(f, _)| f);
                    Some((self.quick.api.held(), failed))
                }
                AgentKind::Codex => Some((self.quick.codex.held(), self.quick.codex_note)),
                AgentKind::Agy => None,
            };
            let moved = self
                .accounts
                .as_ref()
                .zip(left)
                .and_then(|(h, (held, f))| h.borrow_mut().limits_moved(kind.as_str(), held, f));
            let same = moved.is_none();
            let (held, kept, failed) = match moved {
                Some(m) => (Some(m.held), m.kept, m.failed),
                None => (None, None, None),
            };
            self.usage.forget(kind);
            self.account_limits_known(kind, kept, failed);
            // The same account as before (each start makes it live again): its last reading stands (rule 2215).
            if same {
                self.last_use_of(kind);
            }
            match kind {
                AgentKind::Claude => self.quick.api.fresh_account_held(held),
                AgentKind::Codex => self.quick.codex.fresh_account_held(held),
                AgentKind::Agy => {}
            }
        }
        self.accounts_redraw();
    }

    /// Puts what is known of the account in use of `kind` from the time it was not on the card: its last reading, when
    /// that is fresh and newer than the one there, and why its last try failed.
    fn account_limits_known(
        &mut self,
        kind: AgentKind,
        kept: Option<Kept>,
        failed: Option<(Failure, i64)>,
    ) {
        let now = crate::usage_feed::unix_now();
        let fresh = |k: &Kept| (0..=FRESH_FOR_S).contains(&now.saturating_sub(k.at));
        match kept.filter(fresh).map(|k| (k.used, k.at)) {
            Some((AccountUse::Claude(r), at)) if self.usage.limits_at().is_none_or(|t| t < at) => {
                self.usage.account(r, at);
            }
            // `take` leaves a newer one by itself.
            Some((AccountUse::Codex(mut u), at)) => {
                u.at = Some(at);
                self.usage.take(kind, u, at);
            }
            _ => {}
        }
        match kind {
            AgentKind::Claude => {
                self.quick.api_last = failed.map(Err);
                self.quick.api_at = now;
                // What was known of the other source's failure does not prove this login gone.
                self.quick.api_gone = false;
            }
            AgentKind::Codex => self.quick.codex_note = failed.map(|(f, _)| f),
            AgentKind::Agy => {}
        }
    }

    /// At start (rule 2215): the card shows what the last run read of each AI's account in use, with its real age, until
    /// the first answer. Nothing newer is replaced.
    fn last_use_shows(&mut self) {
        for kind in flare_agent::kinds::RESUMABLE_AGENTS {
            self.last_use_of(kind);
        }
        self.quick_redraw();
    }

    /// [`Self::last_use_shows`] for one AI.
    fn last_use_of(&mut self, kind: AgentKind) {
        let now = crate::usage_feed::unix_now();
        if self.usage.ai(kind, now).at.is_some() {
            return;
        }
        let last = (self.accounts.as_ref()).and_then(|h| h.borrow().last_of_active(kind.as_str()));
        match last.map(|k| (k.used, k.at)) {
            Some((AccountUse::Claude(r), at)) => {
                self.usage.account(r, at);
            }
            Some((AccountUse::Codex(mut u), at)) => {
                u.at = Some(at);
                self.usage.take(kind, u, at);
            }
            None => {}
        }
    }

    /// The account in use of `ai` was asked for the popover, or for the automatic switch, when it came into use, and
    /// that answer is here: its source goes on with it, unless it has tried since (rule 1410).
    fn account_limits_late(&mut self, ai: &str) {
        let known = self.accounts.as_ref().map(|h| h.borrow().limits_known(ai));
        if let (Some(kind), Some(m)) = (AgentKind::parse(ai), known) {
            let taken = match kind {
                AgentKind::Claude => self.quick.api.take_held(m.held),
                AgentKind::Codex => self.quick.codex.take_held(m.held),
                AgentKind::Agy => false,
            };
            if taken {
                self.account_limits_known(kind, m.kept, m.failed);
            }
        }
        self.quick_redraw();
    }

    /// An account was removed in Settings (rules 1538 and 1600). When it was the one in use, the window and the open
    /// Claude tabs follow the one in use now, as they follow a pick (rules 1545 and 1601); a tab that ran under a
    /// removed account that was not in use moves there too (rule 1602).
    pub(super) fn account_removed(&mut self, ai: &str, in_use: bool) {
        if in_use {
            self.account_in_use_changed(ai);
        } else {
            self.accounts_to_host();
            self.accounts_redraw();
        }
        self.account_moves_step();
    }

    /// A usage answer came for `ai`: with no account listed that is its own home's, so someone signed in there again
    /// (rule 1603).
    pub(super) fn default_account_seen(&mut self, ai: AgentKind) {
        if let Some(hub) = &self.accounts
            && hub.borrow().no_account(ai.as_str())
        {
            hub.borrow_mut().look_for_defaults();
        }
    }

    /// The account in use of `ai` changed by a pick, an added account's finished sign-in (rule 1586) or a removal: the
    /// window follows it, and the open Claude tabs move to it (rule 1544; Codex and agy tabs are left as they are).
    fn account_in_use_changed(&mut self, ai: &str) {
        self.account_switched(ai);
        if ai == "claude"
            && let Some(hub) = self.accounts.clone()
        {
            let to = hub.borrow().store().active_id("claude").to_string();
            let rc_on = self.rc_on_now();
            self.account_moves_switch(&to);
            self.rc_account_changed(rc_on);
        }
    }

    /// The store was read at start (rule 1535): new tabs get the accounts in use. Only an AI whose account in use is
    /// an extra one is switched (its numbers so far were the default account's); with the default accounts alone the
    /// quick view and its sources are left exactly as they were.
    fn accounts_loaded(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        self.accounts_to_host();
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
        // With the live switch on, the Claude tabs that do not read the live login move once (rules 1662 and 1734).
        // With one Claude account there is nothing to switch to yet: they move at the first switch.
        if hub.borrow().live_mode() && several_claude(&hub.borrow()) {
            let to = hub.borrow().store().active_id("claude").to_string();
            self.account_moves_switch(&to);
        }
    }

    /// An account's sign-in tab (rule 1537): a new tab in the home folder that runs the AI's own sign-in (`claude auth
    /// login`, `codex login`) with the account's folder in its variable. No agent, no reveal, no session: a plain shell
    /// that types one fixed line. One whose sign-in still runs comes to the front instead of a second one.
    pub(super) fn open_sign_in(&mut self, ai: &str, id: &str) {
        if self.front_sign_in(ai, id) {
            return;
        }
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
        let (live, active) = {
            let h = hub.borrow();
            (h.live_mode(), h.store().active_id("claude").to_string())
        };
        if ai == "claude" && live {
            // With the live switch on (rule 1660): the live account signs in at home, any other into its parked folder (the
            // default's too), so the live login is never overwritten by another account's.
            if id != active {
                let dir = crate::live_switch::parked_dir(&profile, id);
                env.push((
                    CLAUDE_VAR_NAME.to_string(),
                    dir.to_string_lossy().into_owned(),
                ));
            }
        } else if id != DEFAULT_ID
            && let (Some(var), Some(dir)) = (var_of(ai), account_dir(&profile, ai, id))
        {
            env.push((var.to_string(), dir.to_string_lossy().into_owned()));
        }
        let home = crate::app_facts::home();
        let tab = self.model.open_tab(home);
        self.deps.host.spawn_with(&tab, home, Some(marker), env);
        self.note_spawn(&tab, home, false);
        self.hub.on_spawned(&tab, home, None);
        let mark = self.sign_in_mark(&tab);
        hub.borrow_mut().sign_in_opened(&tab, ai, id, mark);
        self.refresh();
        self.focus_terminal();
    }

    /// The sign-in tabs (rule 1587): one whose shell shows its prompt again, or that closed, has its account read on a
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
            .sign_in_step(&|id| open(id).then(|| self.sign_in_mark(id)));
    }

    fn sign_in_mark(&self, tab: &str) -> u64 {
        let session = self.hub.claude_session(tab).is_some();
        crate::accounts_page::sign_in_mark(self.hub.prompts_seen(tab), session)
    }

    /// The variables of a tab's own accounts (rule 1542). One that is not listed any more, the default one too, gives way
    /// to the account in use (rules 1601 and 1609). The store is read before any tab is restored; were it not, a
    /// well-formed id is trusted.
    pub(super) fn restored_account_env(&self, picks: &[(String, String)]) -> Vec<(String, String)> {
        let Some(hub) = &self.accounts else {
            return Vec::new();
        };
        let h = hub.borrow();
        let picks = if h.loaded() {
            crate::accounts::settled_picks(h.store(), picks)
        } else {
            picks.to_vec()
        };
        let env = crate::accounts::tab_env(&h.profile(), &picks, &|_, _| true);
        crate::accounts::live_env(env, h.live_mode(), h.relay_env())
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
            .filter(|r| r.ai == ai.as_str() && !r.empty)
            .map(|r| {
                let (own, avatar) = picture(r.avatar.as_deref());
                QuickAccount {
                    id: r.id.as_str().into(),
                    email: r.shown_email().into(),
                    plan: match usage_plan {
                        // Never two equal lines without a word (rule 1606).
                        _ if r.notice.is_some() => notice_word(r.notice.as_ref()).into(),
                        Some(p) if r.in_use && r.plan.is_empty() => p.into(),
                        _ => r.plan.as_str().into(),
                    },
                    letter: r.initial.as_str().into(),
                    own,
                    avatar,
                    on: r.in_use,
                    none: false,
                    used: r.week.used.map_or(-1, i32::from),
                    tone: r.week.tone,
                    dim: r.week.dim,
                    // Another login took the account's place (rule 1606): the word goes before the number.
                    meter: r.week.meter && !login_changed(r),
                    week: if login_changed(r) {
                        notice_word(r.notice.as_ref()).into()
                    } else {
                        r.week.short.as_str().into()
                    },
                    spoken: if login_changed(r) {
                        notice_word(r.notice.as_ref()).into()
                    } else {
                        r.week.spoken().into()
                    },
                }
            })
            .collect();
        // No account in use (rule 1601): the row says so, and a press adds one, or opens the menu when another account
        // waits there.
        let current = lines.iter().find(|l| l.on).cloned().or_else(|| {
            h.no_account(ai.as_str()).then(|| QuickAccount {
                email: "No account".into(),
                plan: if lines.is_empty() { "Add account" } else { "" }.into(),
                none: true,
                ..QuickAccount::default()
            })
        });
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
        super::quickview_glue::sync_model(&self.quick.menu_model, lines, |a, b| a == b);
        app.set_quick_account_can_add(multi(ai.as_str()));
    }

    /// The selected AI has an account to show on the card.
    pub(super) fn quick_has_account(&self, ai: AgentKind) -> bool {
        self.accounts.as_ref().is_some_and(|h| {
            let h = h.borrow();
            // The row shows once the account in use has an email, and always while the AI has more than one
            // account: an account not read yet (no email) never hides the menu that switches back. A lone default
            // account with no email shows nothing, as before.
            // With none left it says so and offers Add account (rule 1601).
            h.loaded()
                && h.store().of(ai.as_str()).is_some_and(|a| {
                    a.default_removed
                        || a.list.len() > 1
                        || a.active().is_none_or(|x| x.email.is_some())
                })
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
        // A tab that reads the live login is always on the account in use (rules 1662 and 1734).
        if self.tab_follows_live(tab)
            && let Some(h) = &self.accounts
        {
            return h.borrow().store().active_id("claude").to_string();
        }
        crate::accounts::picks_of_env(&self.deps.host.tab_env_of(tab))
            .into_iter()
            .find(|(ai, _)| ai == "claude")
            .map_or_else(|| DEFAULT_ID.to_string(), |(_, id)| id)
    }

    /// What a move reads of a tab: the runner's facts, with the session the tab's Claude is in NOW (never the one it
    /// had before: a new Claude that has not named its session yet is not moved onto an older conversation), and the
    /// Claude account its shell runs under. On a removed account such a Claude may move too (rule 1608).
    fn move_facts(&self, id: &str) -> (crate::claude_sessions::TabFacts, String) {
        let mut f = self.claude_facts(id);
        f.session = self.hub.claude_session(id).map(str::to_string);
        let account = self.tab_claude_account(id);
        let (lost, gone) = self.accounts.as_ref().map_or((false, false), |h| {
            let h = h.borrow();
            (
                h.loaded() && !h.store().claude.knows(&account),
                h.claude_gone(&account),
            )
        });
        if f.session.is_none() {
            if lost && f.claude {
                f.session = self.unsent_resume(id, gone);
            }
        } else if gone {
            // A removed account whose folder is deleted: a Claude started there since then keeps its conversation in a
            // folder no other account reads, so it is never ended to resume it elsewhere (rule 1602).
            f.session = None;
        }
        // With the live switch on, a Claude tab that does not read the live login (a Claude folder of its own, or a
        // relay address that is not this Flare's) moves once the old way (rules 1662 and 1734), whatever account it is
        // on; a tab that reads it never does.
        let live = self
            .accounts
            .as_ref()
            .is_some_and(|h| h.borrow().live_mode());
        if live && !self.tab_follows_live(id) {
            return (f, format!("{account}{PRE_LIVE}"));
        }
        (f, account)
    }

    /// What a Claude on a removed account that has named no session starts again as (rule 1608): the session whose resume
    /// failed in this tab, when the user's own store has it, else a new Claude. None while that is looked up, when the
    /// hooks are off in its shell, and once anything was typed in the tab: a session is named with the first message, so
    /// a conversation the person resumed by hand (`claude -c`, `/resume`) looks the same as a Claude with nothing in it.
    fn unsent_resume(&self, id: &str, gone: bool) -> Option<String> {
        if !self.deps.host.hooks_on_in(id) || self.hub.typed_since_start(id) {
            return None;
        }
        if let Some(kept) = self.model.kept_session(id) {
            let state = (self.hub.prompts_seen(id), true);
            let look = self.leaving.looks.get(id).filter(|l| l.state == state);
            let (_, there) = look.and_then(|l| l.answer)?;
            return Some(if there { kept } else { CLAUDE_NEW }.to_string());
        }
        match self.model.session(id).filter(|s| is_session_id(s)) {
            Some(_) if gone => None,
            Some(s) => Some(s.to_string()),
            None => Some(CLAUDE_NEW.to_string()),
        }
    }

    /// No Claude is in tab `id` any more (rule 1609). One whose resume failed leaves the session with the tab: it said so
    /// itself, it never showed, or it ended before anything was typed there. One that ended otherwise was ended by the
    /// person: nothing is kept for it.
    pub(super) fn note_claude_left(&mut self, id: &str, now: Option<AgentKind>) {
        let never = self.leaving.never_came.remove(id);
        if self.model.agent_kind(id) != Some(AgentKind::Claude) {
            return;
        }
        // The settings it changed reach the other accounts (rule 1625).
        if let Some(hub) = &self.accounts {
            hub.borrow().share_settings();
        }
        let session = self
            .model
            .session(id)
            .filter(|s| is_session_id(s))
            .or_else(|| self.model.kept_session(id))
            .map(str::to_string);
        let Some(session) = session.filter(|_| now.is_none() && !self.model.is_hidden(id)) else {
            return;
        };
        let not_found = self.says_not_found(id, &session);
        if never || !self.hub.typed_since_start(id) || not_found {
            let folder = self
                .spawn_marks
                .get(id)
                .map(|(_, cwd, _)| cwd.clone())
                .unwrap_or_default();
            let prompts = self.hub.prompts_seen(id);
            self.leaving
                .failed
                .insert(id.to_string(), Failed { folder, prompts });
            self.model.keep_session(id, Some(&session));
            let ms = self
                .spawn_marks
                .get(id)
                .map_or(0, |(at, _, _)| at.elapsed().as_millis() as u64);
            crate::diag_ctl::crumb(
                "resume-failed",
                &[
                    ("tab", crate::diag_ctl::txt(id)),
                    ("why", crate::diag_ctl::txt(resume_why(not_found, never))),
                    ("ms", ms.into()),
                ],
            );
        }
    }

    /// Claude's own words on the screen say that `session` was not found.
    fn says_not_found(&self, id: &str, session: &str) -> bool {
        let Some(h) = self.handle_of(id) else {
            return false;
        };
        let text: String = h
            .screen_tail(flare_agent::indicator::SCREEN_TAIL_ROWS)
            .iter()
            .flat_map(|row| row.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        text.contains(&format!("{NOT_FOUND}{session}"))
    }

    /// The shells that still name a removed account's folder (rule 1608). One at its prompt with no agent, no typed text
    /// and no program of its own starts again in the same tab and folder under the account in use. It stays a plain
    /// shell, unless a resume failed there and nothing was entered since: then that session is resumed.
    fn account_shells_step(&mut self) {
        let Some(hub) = self.accounts.clone().filter(|h| h.borrow().loaded()) else {
            return;
        };
        let lost: Vec<(String, String)> = self
            .model
            .state
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Shell && t.remote.is_none())
            .filter(|t| {
                let picks = crate::accounts::picks_of_env(&self.deps.host.tab_env_of(&t.id));
                !picks.is_empty()
                    && !crate::accounts::gone_picks(hub.borrow().store(), &picks).is_empty()
            })
            .map(|t| (t.id.clone(), t.cwd.clone()))
            .collect();
        self.leaving
            .looks
            .retain(|id, _| lost.iter().any(|(t, _)| t == id));
        let now = self.now();
        for (id, cwd) in lost {
            let f = self.claude_facts(&id);
            let wanted = if f.claude {
                self.hub.claude_session(&id).is_none() && self.model.kept_session(&id).is_some()
            } else {
                // Only a shell "Start Claude" is made for: what runs inside WSL cannot be seen from here.
                f.can_start_here() && !self.claude_run.holds(&id) && !self.account_moves.has(&id)
            };
            if !wanted {
                continue;
            }
            let state = (f.prompts, f.claude);
            match self.leaving.looks.get(&id).filter(|l| l.state == state) {
                Some(Look { answer: None, .. }) => {}
                Some(Look {
                    answer: Some((true, kept)),
                    ..
                }) => {
                    let kept = *kept;
                    if !f.claude {
                        self.account_shell_again(&id, &cwd, f.prompts, kept);
                    }
                }
                Some(l) if f.claude || now.saturating_sub(l.at) < LOOK_AGAIN_MS => {}
                _ => self.look_at_tab(&id, &cwd, state),
            }
        }
    }

    /// Looks, on a worker, whether the shell runs a program and whether the session its failed resume was for is there.
    fn look_at_tab(&mut self, id: &str, cwd: &str, state: (u64, bool)) {
        let pid = self
            .deps
            .host
            .manager()
            .live_pids()
            .into_iter()
            .find(|(t, _)| t == id)
            .map(|(_, pid)| pid);
        let Some(pid) = pid else { return };
        let at = self.now();
        self.leaving.looks.insert(
            id.to_string(),
            Look {
                state,
                at,
                answer: None,
            },
        );
        let folder = self.failed_folder(id, cwd);
        let kept = self.model.kept_session(id).map(str::to_string);
        let (tab, cwd) = (id.to_string(), cwd.to_string());
        let post = Arc::clone(&self.deps.post);
        let free = Arc::clone(&self.leaving.shell_free);
        let is_dir = Arc::clone(&self.deps.is_dir);
        let lookup = Arc::clone(&self.deps.lookup);
        let started = std::thread::Builder::new()
            .name("flare-accounts-tab".into())
            .spawn(move || {
                post(UiMsg::AccountTabChecked(TabChecked {
                    tab,
                    state,
                    free: is_dir(&cwd) && free(pid),
                    kept: kept.is_some_and(|s| {
                        // Claude keeps it under the real path when the folder was reached through a link (rule 2219).
                        lookup.used(&folder, &s)
                            || (!is_unsafe_restore_folder(&folder))
                                .then(|| flare_agent::resume::real_folder(&folder))
                                .flatten()
                                .is_some_and(|real| lookup.used(&real, &s))
                    }),
                }));
            });
        if let Err(e) = started {
            log::warn!("accounts: a worker did not start: {e}");
            self.leaving.looks.remove(id);
        }
    }

    /// The folder the failed resume of tab `id` ran in, else `cwd`.
    fn failed_folder(&self, id: &str, cwd: &str) -> String {
        self.leaving
            .failed
            .get(id)
            .map_or_else(|| cwd.to_string(), |f| f.folder.clone())
    }

    pub(super) fn account_tab_checked(&mut self, c: TabChecked) {
        if let Some(l) = self
            .leaving
            .looks
            .get_mut(&c.tab)
            .filter(|l| l.state == c.state)
        {
            l.answer = Some((c.free, c.kept));
            // The waiting terminal events are taken in first: a key typed since the look holds the new shell back.
            self.host_wake();
        }
    }

    /// A shell that named a removed account starts again (rule 1608).
    fn account_shell_again(&mut self, id: &str, cwd: &str, prompts: u64, kept: bool) {
        use crate::account_moves::Why;
        let untouched = self
            .leaving
            .failed
            .get(id)
            .is_some_and(|f| f.prompts == prompts);
        let session = self
            .model
            .kept_session(id)
            .filter(|_| kept && untouched)
            .map(str::to_string);
        let block = self.accounts.as_ref().and_then(|h| {
            let h = h.borrow();
            h.move_block("claude", h.store().active_id("claude"))
        });
        // Its conversations are being linked: the resume would find nothing yet.
        if session.is_some() && block == Some(Why::NotLinked) {
            return;
        }
        let session = session.filter(|_| block.is_none());
        let folder = match session {
            Some(_) => self.failed_folder(id, cwd),
            None => cwd.to_string(),
        };
        let picks = crate::accounts::picks_of_env(&self.deps.host.tab_env_of(id));
        self.account_respawn(id, &folder, session.as_deref(), &picks);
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
        self.chat_accounts_switch();
        self.account_moves_step();
    }

    /// Claude tabs whose account is not listed any more are to move to the one in use (rule 1602): one whose Claude
    /// started, or was restored, after the removal. Looked at only once an account was removed on this PC.
    fn account_orphans_step(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let (to, lost) = {
            let h = hub.borrow();
            let a = &h.store().claude;
            if !h.loaded() || !a.crossed {
                return;
            }
            let to = h.store().active_id("claude").to_string();
            let lost: Vec<String> = self
                .model
                .state
                .tabs
                .iter()
                .filter(|t| t.kind == TabKind::Shell && t.remote.is_none())
                .map(|t| t.id.clone())
                .filter(|id| {
                    let of = self.tab_claude_account(id);
                    of != to && !a.knows(&of)
                })
                .collect();
            (to, lost)
        };
        for id in lost {
            let (f, _) = self.move_facts(&id);
            self.account_moves.adopt(&to, &f);
        }
    }

    /// The folders of removed accounts go once no open tab's shell names them (rule 1602), whatever runs in it: a Claude
    /// started there, one not seen yet too, would make the folder again. So does the folder of an account whose sign-in
    /// was given up (rule 1617), once the saved tabs are back: one of them may be its sign-in tab.
    fn account_folders_step(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        if !hub.borrow().loaded() || !hub.borrow().leaving() {
            return;
        }
        let tabs: Vec<String> = flare_tabs::tabs::shell_tabs(&self.model.state)
            .into_iter()
            .map(|t| t.id.clone())
            .chain(self.model.hidden().iter().map(|h| h.tab.id.clone()))
            .collect();
        let mut named: Vec<(String, String, String)> = Vec::new();
        for t in tabs {
            for (ai, id) in crate::accounts::picks_of_env(&self.deps.host.tab_env_of(&t)) {
                named.push((t.clone(), ai, id));
            }
        }
        let in_use: Vec<(String, String)> = named
            .iter()
            .map(|(_, ai, id)| (ai.clone(), id.clone()))
            .collect();
        let used = |ai: &str, id: &str| in_use.iter().any(|(a, i)| a == ai && i == id);
        let mut h = hub.borrow_mut();
        h.drop_left(&used);
        h.drop_ghosts(&used);
        if self.model.restore_done() {
            // A hidden tab is not looked at by `sign_in_step`, which would take it for a closed one: `used` keeps its
            // folder.
            named.retain(|(t, ..)| !self.model.is_hidden(t));
            h.watch_unfinished(&named);
            h.drop_unfinished(&used);
        }
    }

    /// Fronts this account's sign-in tab while its command runs; false when there is none (one stopped with Ctrl+C is
    /// back at its shell's prompt: a new one is wanted then).
    fn front_sign_in(&mut self, ai: &str, id: &str) -> bool {
        let tabs = match &self.accounts {
            Some(h) => h.borrow().sign_in_tabs_of(ai, id),
            None => return false,
        };
        let Some(tab) = tabs.into_iter().find(|t| !self.hub.at_prompt(t)) else {
            return false;
        };
        self.model.pick(&tab);
        self.tab_picked();
        self.refresh();
        self.focus_terminal();
        true
    }

    /// "/login" typed in Claude tab `tab` (rules 1604 and 1605), by its own token. The answer says what happens:
    /// `opening` (a sign-in tab opens once the account was looked at), `open` (this account's is: it comes to the front), and
    /// for a session shown on another machine `here` (its login does not work: Claude's own sign-in renews it) or
    /// `elsewhere` (it works: an account is added in Flare on this machine).
    pub(super) fn tab_login(
        &mut self,
        tab: &str,
    ) -> Result<serde_json::Value, flare_ctl::CtlError> {
        use flare_ctl::{CtlError, code};
        let say = |what: &str| Ok(serde_json::json!({ "result": what }));
        let hub = self
            .accounts
            .clone()
            .filter(|h| h.borrow().loaded())
            .ok_or_else(|| CtlError::new(code::UNAVAILABLE, "the accounts are not read yet"))?;
        let id = self.tab_claude_account(tab);
        let refused = self.hub.failed_kind(tab) == Some("authentication_failed");
        if self.model.is_hidden(tab) {
            let out = refused || hub.borrow().login_out("claude", &id);
            return say(if out { "here" } else { "elsewhere" });
        }
        // Only this account's own sign-in: another one that is open must not keep an expired account from its own.
        if self.front_sign_in("claude", &id) {
            return say("open");
        }
        let e = hub.borrow_mut().login_typed(tab, &id, refused);
        self.accounts_effect(e);
        say("opening")
    }

    /// The waiting moves go on (rule 1544): a tab at rest whose new account is signed in is handed to the runner,
    /// which types "/exit" the safe way. Called on every drained batch of terminal events, on the timer and after the
    /// accounts change.
    pub(super) fn account_moves_step(&mut self) {
        self.account_shells_step();
        self.chat_accounts_step();
        self.account_orphans_step();
        self.account_folders_step();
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
        let cwd = if self.model.kept_session(&r.tab) == Some(r.session.as_str()) {
            self.failed_folder(&r.tab, &tab_cwd)
        } else {
            self.hub
                .agent_start_folder(&r.tab)
                .map(str::to_string)
                .unwrap_or(tab_cwd)
        };
        let mut picks = crate::accounts::picks_of_env(&self.deps.host.tab_env_of(&r.tab));
        picks.retain(|(ai, _)| ai != "claude");
        picks.push(("claude".to_string(), r.to));
        self.account_respawn(&r.tab, &cwd, Some(&r.session), &picks);
    }

    /// Tab `id`'s shell ends and a new one of its kind starts in the tab, in `cwd`, under the accounts `picks` (one not
    /// listed any more gives way to the one in use), resuming `session` (none: a plain shell).
    pub(super) fn account_respawn(
        &mut self,
        id: &str,
        cwd: &str,
        session: Option<&str>,
        picks: &[(String, String)],
    ) {
        // A chat's session has its writer already: a shell that resumes it would be a second one.
        if self.is_chat(id) {
            return;
        }
        let env = self.restored_account_env(picks);
        if !self.deps.host.respawn_with(id, cwd, session, env) {
            return;
        }
        crate::diag_ctl::crumb("account-move", &[("tab", crate::diag_ctl::txt(id))]);
        self.leaving.looks.remove(id);
        // What was read of Remote Control was the old Claude's, even for the same session (rule 1799).
        self.rc_new_shell(id, session);
        self.note_spawn(id, cwd, session.is_some());
        self.hub.on_spawned(id, cwd, session);
        let kind = session.map(|_| AgentKind::Claude);
        self.model.set_agent(id, kind);
        let saved = self.session_to_save(id, kind);
        self.model.set_session(id, saved.as_deref());
        if let Some(k) = kind {
            let now = self.now();
            self.restoring.insert(id.to_string(), (k, now));
        }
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

/// One line in the log about the automatic switch: a fixed word and counts, never a name, an email or an account's id.
fn auto_switch_crumb(outcome: &'static str, counts: &[(&str, usize)]) {
    let mut fields = vec![("outcome", crate::diag_ctl::txt(outcome))];
    fields.extend(
        counts
            .iter()
            .map(|(k, n)| (*k, serde_json::Value::from(*n))),
    );
    crate::diag_ctl::crumb("account-auto-switch", &fields);
}

#[cfg(test)]
mod why_tests {
    use super::resume_why;

    #[test]
    fn a_failed_resume_has_a_fixed_reason() {
        assert_eq!(resume_why(true, true), "not-found");
        assert_eq!(resume_why(false, true), "no-screen");
        assert_eq!(resume_why(false, false), "ended-early");
    }
}
