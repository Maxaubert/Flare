//! Past sessions on the UI thread (`crate::past_sessions` and `crate::past_far` have the rules): what a window that
//! lists them needs from the controller, for this computer and for a linked one. Nothing here waits (rule 34).
//!
//! The way of a window: [`AppCtl::past_list`] or [`AppCtl::far_desk`] for the rows, [`AppCtl::past_now`] on each row as
//! it comes, [`AppCtl::check_past`] when the person picks one of this computer (a worker looks at it once more), and
//! [`AppCtl::open_past`]. A session that runs is never started a second time: opening it goes to its tab.

use std::collections::HashMap;
use std::sync::Arc;

use flare_ctl::{CtlError, code};
use flare_tabs::restore::MAX_HIDDEN;
use flare_term::remote_pty::PastPick;
use serde_json::{Value, json};

use super::AppCtl;
use super::remote_glue::OPENER_UNNAMED;
use super::session_search_glue::Holder;
use crate::past_far::{FarDesk, FarMsg};
use crate::past_host::{Deps, Facts, refused};
use crate::past_sessions::{
    Check, Found, Held, Looking, PastSession, Want, Why, check_open, start,
};
use crate::remote_link::Connector;
use flare_term::remote_pty::LinkState;

/// The account variables a tab starts with; `None` for those of the account in use.
type AccountEnv = Option<Vec<(String, String)>>;

/// A hidden session to start for another computer.
pub(super) struct ForViewer {
    pub folder: String,
    pub resume: Option<String>,
    pub open_id: Option<String>,
    pub opener: Option<String>,
    pub env: AccountEnv,
}

impl AppCtl {
    /// What makes the links to the other computers (the window's start; a fake in a test).
    pub fn set_far_links(&mut self, links: Arc<dyn Connector>) {
        self.far_links = Some(links);
    }

    /// Looks for this computer's past sessions; `post` is called from the look's threads. Dropping the answer stops it.
    pub(super) fn past_list(&self, want: Want, post: Arc<dyn Fn(Found) + Send + Sync>) -> Looking {
        start(want, self.past_sources(), post)
    }

    /// A line to linked computer `machine` for its sessions, places and folders. `None` when it is not linked. Keep it
    /// while the window is open and drop it with the window.
    pub(super) fn far_desk(
        &self,
        machine: &str,
        post: Arc<dyn Fn(FarMsg) + Send + Sync>,
    ) -> Option<FarDesk> {
        let m = self.machines.iter().find(|m| m.id == machine)?;
        let links = Arc::clone(self.far_links.as_ref()?);
        Some(FarDesk::new(links, &m.id, &m.name, post).limited(self.far_limit))
    }

    /// Puts what runs in this window now on a row, which says more than its files: a session in a tab here can be gone
    /// to whatever became of its folder.
    /// A row can be given again later: what an earlier look at the tabs said goes first.
    pub(super) fn past_now(&self, s: &mut PastSession) {
        let was_here = match s.machine {
            None => true,
            // The host's own word comes with a reason; a tab of this window has none.
            Some(_) => s.held == Held::Tab && s.why.is_none(),
        };
        if was_here {
            (s.held, s.working) = (Held::None, false);
            if s.why == Some(Why::HiddenHere) {
                s.why = None;
            }
        }
        let tab = match &s.machine {
            Some(machine) => self.far_holder(machine, &s.id),
            None => match self.holder_of(&s.id) {
                Some(Holder::Tab(tab)) => Some(tab),
                Some(Holder::Hidden(tab)) => {
                    s.held = Held::Hidden;
                    s.why = Some(Why::HiddenHere);
                    s.working = self.works_now(&tab);
                    return;
                }
                None => None,
            },
        };
        if let Some(tab) = tab {
            s.held = Held::Tab;
            s.why = None;
            s.working = self.works_now(&tab);
        }
    }

    fn works_now(&self, tab: &str) -> bool {
        self.hub.indicator().working_ids().contains(tab)
    }

    /// The tab here that shows session `session` of linked computer `machine`. One whose link ended (the open was refused,
    /// or the session is over there) shows it no more.
    fn far_holder(&self, machine: &str, session: &str) -> Option<String> {
        let tabs = self.model.state.tabs.iter();
        tabs.filter(|t| t.remote.as_ref().is_some_and(|m| m.id == machine))
            .filter(|t| {
                let live = self.model.remote_live(&t.id);
                live.is_none_or(|l| l.link() != LinkState::Ended)
            })
            .find(|t| self.far_sessions.get(&t.id).is_some_and(|s| s == session))
            .map(|t| t.id.clone())
    }

    /// A worker looks whether a new tab can resume a session of this computer; `done` gets the reason when it cannot,
    /// from the worker's thread.
    pub(super) fn check_past(
        &self,
        s: PastSession,
        done: impl FnOnce(Option<Why>) + Send + 'static,
    ) -> std::io::Result<()> {
        let accounts = self.search_accounts();
        let shell = crate::tab_host::shell_id_of(&self.prefs);
        let shells = self.deps.host.manager();
        let is_dir = Arc::clone(&self.deps.is_dir);
        let lookup = Arc::clone(&self.deps.lookup);
        std::thread::Builder::new()
            .name("flare-session-open".into())
            .spawn(move || {
                let by = Check {
                    accounts: &accounts,
                    is_dir: &*is_dir,
                    lookup: &*lookup,
                    shell: shell.as_deref(),
                    shells: &shells.shells(),
                };
                done(check_open(&s, &by).err());
            })
            .map(drop)
    }

    /// The variables a new tab resumes the session with.
    pub(super) fn past_env(&self, account: Option<&str>) -> Result<AccountEnv, Why> {
        match account {
            // The store every account shares: under the account in use, as any new tab.
            None => Ok(None),
            Some(a) => self.own_account_env(a).map(Some).ok_or(Why::Apart),
        }
    }

    /// What stands against [`AppCtl::open_past`] now. The session's own reason is not one for this computer: it is from
    /// when it was listed, and [`AppCtl::check_past`] is newer.
    pub(super) fn why_not_now(&self, s: &PastSession) -> Option<Why> {
        if !self.model.restore_done() {
            return Some(Why::NotThere);
        }
        match &s.machine {
            None => match self.holder_of(&s.id) {
                Some(Holder::Tab(_)) => None,
                Some(Holder::Hidden(_)) => Some(Why::HiddenHere),
                None if s.folder.is_none() => Some(Why::FolderUnknown),
                None => self.past_env(s.account.as_deref()).err(),
            },
            Some(machine) if self.far_holder(machine, &s.id).is_some() => None,
            Some(_) => s
                .why
                .clone()
                .or(s.folder.is_none().then_some(Why::FolderUnknown)),
        }
    }

    /// Goes to the tab that holds the session, else opens it in a new tab in front. One of this computer was looked at
    /// by [`AppCtl::check_past`] right before; one of a linked computer is looked at there, and its tab says so when it
    /// does not open. The tab's id.
    pub(super) fn open_past(&mut self, s: &PastSession) -> Result<String, Why> {
        // The saved tabs may hold the session: not before they are back.
        if let Some(why) = self.why_not_now(s) {
            return Err(why);
        }
        let folder = || s.folder.as_deref().ok_or(Why::FolderUnknown);
        let Some(machine) = &s.machine else {
            if let Some(Holder::Tab(tab)) = self.holder_of(&s.id) {
                self.go_to_tab(&tab);
                return Ok(tab);
            }
            let (folder, env) = (folder()?, self.past_env(s.account.as_deref())?);
            return Ok(self.open_resuming(folder, Some(&s.id), usize::MAX, env));
        };
        if let Some(tab) = self.far_holder(machine, &s.id) {
            self.go_to_tab(&tab);
            return Ok(tab);
        }
        let folder = folder()?;
        let pick = PastPick {
            account: s.account.clone(),
        };
        let tab = self.open_remote_past(machine, folder, Some(&s.id), Some(pick), true);
        self.far_sessions.insert(tab.clone(), s.id.clone());
        self.focus_terminal();
        Ok(tab)
    }

    pub(super) fn go_to_tab(&mut self, tab: &str) {
        self.model.pick(tab);
        self.tab_picked();
        self.refresh();
        self.focus_terminal();
    }

    // ---- for the other computers ----

    /// What the host's workers need of this window (its start).
    pub(super) fn past_deps(&self) -> Deps {
        let shells = self.deps.host.manager();
        Deps {
            is_dir: Arc::clone(&self.deps.is_dir),
            lookup: Arc::clone(&self.deps.lookup),
            shells: Arc::new(move || shells.shells()),
            places: Arc::new(|| flare_win::side_places::here(flare_win::side_places::LIMIT)),
        }
    }

    /// `CtlOp::RemotePast`: which folders and accounts are this Flare's, and what runs now.
    pub(super) fn past_facts(&self) -> Result<Value, CtlError> {
        self.restored_or_refused()?;
        let sources = self.past_sources();
        let ind = self.hub.indicator();
        let working = ind.working_ids();
        let mut held = HashMap::new();
        let strip = self.model.state.tabs.iter();
        let tabs = (self
            .model
            .hidden()
            .iter()
            .map(|h| (&h.tab.id, Held::Hidden)))
        .chain(
            strip
                .filter(|t| t.remote.is_none())
                .map(|t| (&t.id, Held::Tab)),
        );
        for (tab, how) in tabs {
            if let Some(id) = self.session_in(tab) {
                held.insert(id, (how, working.contains(tab)));
            }
        }
        let facts = Facts {
            claude_dir: sources.claude_dir,
            profile: sources.profile,
            accounts: sources.accounts,
            held,
            shell: crate::tab_host::shell_id_of(&self.prefs),
        };
        Ok(facts.to_json())
    }

    fn restored_or_refused(&self) -> Result<(), CtlError> {
        if self.model.restore_done() {
            return Ok(());
        }
        Err(CtlError::new(
            code::UNAVAILABLE,
            crate::remote_silence::RESTORING,
        ))
    }

    /// `CtlOp::RemoteResume`: a past session another computer picked, which a worker looked at. It opens as a hidden
    /// session, under its own account, and only when nothing holds it.
    pub(super) fn resume_for_viewer(
        &mut self,
        folder: String,
        session: &str,
        account: Option<&str>,
        open_id: Option<String>,
        opener: Option<String>,
    ) -> Result<Value, CtlError> {
        self.restored_or_refused()?;
        // The same open sent again after this Flare restarted: its session came back with the open id (rule 1307).
        let mut hidden = self.model.hidden().iter();
        if let Some(h) = hidden.find(|h| open_id.is_some() && h.open_id == open_id) {
            return Ok(json!({"tab": h.tab.id, "session": session}));
        }
        match self.holder_of(session) {
            Some(Holder::Tab(_)) => return Err(refused(&Why::OpenThere)),
            Some(Holder::Hidden(_)) => return Err(refused(&Why::HiddenHere)),
            None => {}
        }
        let env = self.past_env(account).map_err(|why| refused(&why))?;
        self.open_for_viewer(ForViewer {
            folder,
            resume: Some(session.to_string()),
            open_id,
            opener,
            env,
        })
    }

    /// Starts a hidden session for another computer (rule 1302): never a strip tab, so nothing in front moves and
    /// nothing shows here.
    pub(super) fn open_for_viewer(&mut self, ask: ForViewer) -> Result<Value, CtlError> {
        // One machine holds at most 50 hidden sessions.
        if self.model.hidden().len() >= MAX_HIDDEN {
            return Err(CtlError::new(
                code::BUSY,
                format!(
                    "this machine already runs {MAX_HIDDEN} sessions for other machines; end one there first"
                ),
            ));
        }
        let ForViewer {
            folder,
            resume,
            open_id,
            opener,
            env,
        } = ask;
        let opener = opener.unwrap_or_else(|| OPENER_UNNAMED.to_string());
        let now = self.now();
        let id = self
            .model
            .open_hidden(&folder, &opener, open_id.as_deref(), None, now);
        // Only an id that passed the check is a resume (the worker checked it, and the host checks it again).
        let resume = flare_agent::resume::valid_resume(resume.as_deref()).map(str::to_string);
        if let (Some(oid), Some(host)) = (open_id.as_deref(), self.remote_host.as_ref()) {
            host.note_opened(
                oid,
                crate::remote_host::Opened {
                    tab: id.clone(),
                    session: resume.clone(),
                },
            );
        }
        // An account's own folder is not linked again: that would set the session aside (rule 1543).
        let link = env.is_none();
        // Remote-sized from birth: the opener's first resize sizes it, the window's refits never do.
        self.deps
            .host
            .spawn_hidden(&id, &folder, resume.as_deref(), None, env);
        self.note_spawn_in(&id, &folder, resume.is_some(), link);
        self.hub.on_spawned(&id, &folder, resume.as_deref());
        self.hub.on_hidden_tab(&id);
        let kind = resume.as_deref().map(flare_agent::reveal::agent_of_resume);
        if kind.is_some() {
            self.model.set_agent(&id, kind);
        }
        self.refresh();
        Ok(json!({"tab": id, "session": resume}))
    }
}
