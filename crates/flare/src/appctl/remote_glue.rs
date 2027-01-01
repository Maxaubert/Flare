//! Remote sessions PR 2 on the UI thread: what a remote viewer's `remote.*` call changes in this window. The control
//! channel's worker checked every param first (`ctl_app::AppDispatcher::remote_call`); here the tab must still be open.
//!
//! - `remote.open` opens a hidden session (rule 1302): a shell and its agent no strip, badge or notification of this
//!   window shows, with a resume id that passed `valid_resume`; the same `open_id` again is answered with the session
//!   it opened (rule 1210).
//! - Only hidden sessions answer the ops below; any other tab is `no_tab` (rule 1303).
//! - `remote.attach` puts the session's handle and output tail into the `RemoteHost`, so the polls never come here.
//! - `remote.input` types through `TermHandle::remote_input`, the typed path (rule 279).
//! - `remote.resize` sizes it (rule 282); a hidden session is remote-sized from birth and a release keeps its size.
//! - `remote.close` ends it at once, never asking here (rule 1305).
//!
//! Nothing here ends a session that a viewer only stopped following (rule 280).

use std::collections::HashMap;
use std::sync::Arc;

use flare_ctl::{CtlError, code};
use serde_json::{Value, json};

use super::past_glue::ForViewer;
use super::{AppCtl, UiMsg};
use crate::ctl_app::CtlOp;

/// The opener's name when its link named none (an older bridge, rule 1211's `viewer_of`).
pub(crate) use flare_tabs::restore::OPENER_UNNAMED;

// Rule 1306: an opener's name is a machine's name, so restore keeps exactly what `remote.hello` takes.
const _: () = assert!(flare_tabs::restore::MAX_OPENER_NAME == flare_ctl::session::MAX_MACHINE_NAME);

/// BLOCKING, a worker's call: the linked computers in `path` for the window at start. What can be read of a broken file is
/// shown, and is no word on who was removed.
pub(crate) fn machines_at_start(path: &std::path::Path) -> UiMsg {
    match crate::machines::sure_machines(path) {
        Ok(list) => UiMsg::Machines(list),
        Err(_) => UiMsg::MachinesPart(crate::machines::read_machines(path)),
    }
}

/// A hidden session as the remote ops list it (rule 1303).
pub(crate) struct HiddenRow {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub state: &'static str,
    pub agent: Option<&'static str>,
    pub session: Option<String>,
}

/// Rule 1302: how the quit ask and the install hold name a hidden session at work: "<folder> (for <opener>)".
pub(crate) fn hidden_label(folder: &str, opener: &str) -> String {
    format!("{folder} (for {opener})")
}

/// Rule 1302: what a hidden session's agent hears when it asks for something this screen would show.
pub(crate) fn hidden_unavailable(opener: &str) -> String {
    format!("this session shows on {opener}; its panels cannot show there yet")
}

/// How long a remote tab's link is gone before the "Reconnecting" chip shows: a hiccup shows nothing.
pub(crate) const RECONNECTING_AFTER_MS: u64 = 1000;

/// The "Reconnecting" chip of the tab in front, and since when each remote tab's link is gone.
#[derive(Default)]
pub(crate) struct Reconnecting {
    /// Per remote tab whose link was live and is gone: how many times it had been live, and when that was seen.
    away: std::collections::HashMap<String, (u64, u64)>,
    /// The chip is on the window.
    pub(crate) shown: bool,
    /// When the chip shows, while the tab in front waits for it.
    pub(crate) due: Option<u64>,
}

/// A remote tab's fitted conversation view (remote sessions PR 7, rule 1193): what the host last said of each remote
/// tab, the tabs whose live terminal was taken back here, and what the window shows.
#[derive(Default)]
pub(crate) struct RemoteConvoView {
    /// Per remote tab: the host's window sizes it, and it has a Claude session there.
    host: std::collections::HashMap<String, (bool, bool)>,
    /// Tabs taken back here by a click or a key, until the host says this viewer sizes them.
    taken: std::collections::HashSet<String>,
    /// The tab and the conversation's number the window shows, None while the terminal shows.
    shown: Option<(String, u64)>,
}

impl RemoteConvoView {
    /// Pure: whether the view stands for this tab: the host sizes it, it has a session, and it was not taken back.
    pub(crate) fn wanted(&self, tab: &str) -> bool {
        self.host
            .get(tab)
            .is_some_and(|&(sized, session)| sized && session)
            && !self.taken.contains(tab)
    }

    /// The host said who sizes the tab: a status that gives it to this viewer ends a takeover.
    pub(crate) fn heard(&mut self, tab: &str, host_sized: bool, session: bool) {
        if !host_sized {
            self.taken.remove(tab);
        }
        self.host.insert(tab.to_string(), (host_sized, session));
    }

    pub(crate) fn forget(&mut self, tab: &str) {
        self.host.remove(tab);
        self.taken.remove(tab);
    }
}

/// How often the host reads the conversation again while its own fitted view stands (the viewer polls as often).
pub(crate) const HOST_CONVO_EVERY_MS: u64 = 1500;

/// Pure (rule 1211): whether the host's own window shows the fitted conversation view of its tab in front instead of
/// the terminal. Only while a remote viewer sizes the tab and typed there since it took the size (the last typist is
/// on the viewer's screen, rule 1212; a size alone is not typing), only for a tab of this host (a remote tab has the
/// viewer's view, rule 1193), and only for an agent tab: one whose Claude session is known. A plain shell keeps its
/// terminal at the viewer's size.
pub(crate) fn host_view_stands(
    viewer_typed_last: bool,
    remote_tab: bool,
    has_session: bool,
) -> bool {
    viewer_typed_last && !remote_tab && has_session
}

/// What a worker read of a tab's conversation for the host's own fitted view: the session it read, and the answer as
/// `remote.convo` gives it (None: the transcript could not be read). Prints its kind only, never the words.
pub struct HostConvoRead {
    pub tab: String,
    pub session: String,
    pub answer: Option<Value>,
}

impl std::fmt::Debug for HostConvoRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostConvoRead")
    }
}

/// The conversation the host read for one tab, as its fitted view shows it.
struct HostMirror {
    tab: String,
    session: String,
    mirror: crate::remote_convo::ConvoMirror,
    /// Counts up with each change (0: nothing to show yet).
    version: u64,
}

/// The host's own fitted view (rule 1211): while a remote viewer sizes a tab of this host and that tab is in front,
/// this window shows the tab's conversation the way the viewer's window shows a remote one (rule 1193), read here on a
/// worker with the same numbered feed `remote.convo` uses (rule 297), every [`HOST_CONVO_EVERY_MS`].
#[derive(Default)]
pub(crate) struct HostConvoView {
    /// Per tab a remote viewer sized: the viewer's machine, as its link named it (empty when it did not).
    viewers: std::collections::HashMap<String, String>,
    /// The front tab's conversation as last read, while its view stands or until another tab's is read.
    read: Option<HostMirror>,
    feeds: Arc<crate::remote_convo::ConvoFeeds>,
    /// A read is on a worker.
    reading: bool,
    /// When the next read is due (the window clock), None: at once.
    due: Option<u64>,
}

impl HostConvoView {
    /// A viewer's `remote.resize` named its machine (or not).
    pub(crate) fn sized_by(&mut self, tab: &str, viewer: Option<&str>) {
        self.viewers
            .insert(tab.to_string(), viewer.unwrap_or_default().to_string());
    }

    /// The viewer machine the view names for `tab` (empty: none named).
    pub(crate) fn viewer(&self, tab: &str) -> &str {
        self.viewers.get(tab).map_or("", String::as_str)
    }

    /// Pure: the conversation to show for `tab` in `session`, and its version: None until a read brought words.
    pub(crate) fn shown_for(
        &self,
        tab: &str,
        session: &str,
    ) -> Option<(u64, &[(u64, flare_convo::said::Entry)])> {
        self.read
            .as_ref()
            .filter(|r| r.tab == tab && r.session == session && r.version > 0)
            .map(|r| (r.version, r.mirror.entries()))
    }

    /// The number to ask the feed from for `tab` in `session` (0: what is held is another tab's or session's).
    pub(crate) fn since(&self, tab: &str, session: &str) -> u64 {
        self.read
            .as_ref()
            .filter(|r| r.tab == tab && r.session == session)
            .map_or(0, |r| r.mirror.since())
    }

    /// Takes a worker's read: a read of another tab or session than the one held starts over. True when what the view
    /// would show changed.
    pub(crate) fn take(&mut self, r: &HostConvoRead) -> bool {
        self.reading = false;
        let Some(answer) = &r.answer else {
            return false;
        };
        let same = self
            .read
            .as_ref()
            .is_some_and(|m| m.tab == r.tab && m.session == r.session);
        if !same {
            self.read = Some(HostMirror {
                tab: r.tab.clone(),
                session: r.session.clone(),
                mirror: crate::remote_convo::ConvoMirror::new(),
                version: 0,
            });
        }
        let Some(m) = self.read.as_mut() else {
            return false;
        };
        if m.mirror.apply(answer) {
            m.version += 1;
            return true;
        }
        false
    }

    /// [`HostConvoView::take`] for a read whose tab may have closed while the worker read (`open`: it is still there): a
    /// closed tab's words are dropped, and the feed the late read made again goes too.
    pub(crate) fn take_if_open(&mut self, r: &HostConvoRead, open: bool) -> bool {
        if !open {
            self.reading = false;
            self.forget(&r.tab);
            return false;
        }
        self.take(r)
    }

    /// The tab closed: its viewer, its words and its feed go.
    pub(crate) fn forget(&mut self, tab: &str) {
        self.viewers.remove(tab);
        if self.read.as_ref().is_some_and(|r| r.tab == tab) {
            self.read = None;
        }
        self.feeds.forget(tab);
    }
}

impl AppCtl {
    /// The window hands over the remote host (startup, when the bridge key was written).
    pub fn set_remote_host(&mut self, host: Arc<crate::remote_host::RemoteHost>) {
        host.past().set(self.past_deps());
        self.remote_host = Some(host);
    }

    /// The remote host, for the tests and the probe.
    #[cfg(test)]
    pub(crate) fn remote_host(&self) -> Option<Arc<crate::remote_host::RemoteHost>> {
        self.remote_host.clone()
    }

    /// Rule 1210: what the open with this id was answered lately, while its session is still there.
    fn opened_before(&self, open_id: Option<&str>) -> Option<Value> {
        let o = self.remote_host.as_ref()?.opened(open_id?)?;
        let there = self.model.is_hidden(&o.tab);
        there.then(|| json!({"tab": o.tab, "session": o.session}))
    }

    /// One `remote.*` op on the UI thread. Only hidden sessions answer (rule 1303): an op that names any other tab (one
    /// of this window's own, or a remote tab it shows) is `no_tab`, so no screen but the opener's shows a session and
    /// no machine follows another's viewer tab. The ops the worker answers (`output`, `snapshot`, `fetch`, `put`,
    /// `convo`, `detach`) need a follow, and only `remote.attach` makes one, here.
    pub(super) fn ctl_remote(&mut self, op: CtlOp) -> Result<Value, CtlError> {
        let closed = || CtlError::new(code::NO_TAB, "that tab is closed");
        let not_running = || CtlError::new(code::UNAVAILABLE, crate::remote_silence::NO_SHELL);
        match op {
            CtlOp::RemoteOpen {
                folder,
                resume,
                open_id,
                opener,
            } => {
                // Rule 1210: the same open sent again (its answer was lost to a broken link) gets the session the
                // first one opened, while that session is still there; never a second one, and never refused.
                if let Some(answer) = self.opened_before(open_id.as_deref()) {
                    return Ok(answer);
                }
                self.open_for_viewer(ForViewer {
                    folder,
                    resume,
                    open_id,
                    opener,
                    env: None,
                })
            }
            CtlOp::RemoteResume {
                folder,
                session,
                account,
                open_id,
                opener,
            } => match self.opened_before(open_id.as_deref()) {
                Some(answer) => Ok(answer),
                None => {
                    self.resume_for_viewer(folder, &session, account.as_deref(), open_id, opener)
                }
            },
            CtlOp::RemotePast => self.past_facts(),
            CtlOp::RemoteTabs => {
                let tabs: Vec<Value> = self
                    .hidden_rows()
                    .into_iter()
                    .map(|f| {
                        json!({
                            "tab": f.id,
                            "cwd": f.folder,
                            "title": f.title,
                            "state": f.state,
                            "session": f.session,
                        })
                    })
                    .collect();
                Ok(json!({"tabs": tabs}))
            }
            CtlOp::RemoteAttach { tab, conn, viewer } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                let host = self.remote_host.clone().ok_or_else(|| {
                    CtlError::new(
                        code::UNAVAILABLE,
                        "this Flare does not serve remote sessions",
                    )
                })?;
                let handle = self.handle_of(&tab).ok_or_else(not_running)?;
                let tail = self
                    .deps
                    .host
                    .manager()
                    .subscribe_tail(&tab)
                    .ok_or_else(not_running)?;
                let seq = tail.end();
                let (cols, rows) = handle.size();
                host.follow(&tab, conn, handle, tail);
                // The opener's machine may have been renamed since (rule 1199): the session takes its name now.
                if let Some(v) = viewer.as_deref()
                    && self.model.set_hidden_opener(&tab, v)
                {
                    self.refresh();
                }
                // A session that works holds the system awake, followed or not (rule 1302).
                self.sync_keep_awake();
                Ok(json!({"tab": tab, "cols": cols, "rows": rows, "seq": seq}))
            }
            CtlOp::RemoteInput {
                tab,
                intents,
                question,
            } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                if let Some((id, kind)) = question
                    && !self.still_asks(&tab, &id, &kind)
                {
                    return Err(CtlError::new(
                        code::NOT_FOUND,
                        "the tab there no longer shows that question, so nothing was typed",
                    ));
                }
                let handle = self.handle_of(&tab).ok_or_else(not_running)?;
                let typed = handle.remote_input(&intents);
                self.kick();
                Ok(json!({"tab": tab, "typed": typed}))
            }
            CtlOp::RemoteResize {
                tab,
                cols,
                rows,
                viewer,
            } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                if !self.deps.host.remote_resize(&tab, cols, rows) {
                    return Err(not_running());
                }
                // The host's fitted view names its viewer (rule 1211); a hidden session is never in front, so it never
                // stands (removed in PR 3).
                self.hconvo.sized_by(&tab, viewer.as_deref());
                // Saved with the session, so a restart brings it back at the opener's size (rule 1302).
                let size = (
                    u16::try_from(cols).unwrap_or(u16::MAX),
                    u16::try_from(rows).unwrap_or(u16::MAX),
                );
                if self.model.set_hidden_size(&tab, size.0, size.1) {
                    self.refresh();
                } else {
                    self.kick();
                }
                Ok(json!({"tab": tab, "cols": cols, "rows": rows}))
            }
            CtlOp::RemoteRelease { tab } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                // Rule 1302: the last follower went; the session keeps its opener's size and runs on (rule 280).
                self.sync_keep_awake();
                Ok(json!({"tab": tab}))
            }
            CtlOp::RemoteClose { tab } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                // Rule 1305: nobody sits at this screen for it; the opener asked first.
                self.close_hidden_now(&tab);
                Ok(json!({"tab": tab, "closed": true}))
            }
            CtlOp::RemoteStatus => Ok(json!({"tabs": self.remote_status_tabs()})),
            CtlOp::RemoteCompact { tab } => {
                if !self.model.is_hidden(&tab) {
                    return Err(closed());
                }
                let result = self.claude_compact_hidden(&tab);
                Ok(json!({"tab": tab, "result": result}))
            }
            CtlOp::RemoteFind { open_id } => {
                // Rule 1307: until the saved tabs are back, a hidden session that will come back is not in the list
                // yet; a passing refusal, so the opener asks again and never ends a session that is still coming.
                if !self.model.restore_done() {
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        crate::remote_silence::RESTORING,
                    ));
                }
                // Only a hidden session answers (rule 1303): the open id is its opener's, and a strip tab has none.
                self.model
                    .hidden()
                    .iter()
                    .find(|h| h.open_id.as_deref() == Some(open_id.as_str()))
                    .map(|h| json!({"tab": h.tab.id}))
                    .ok_or_else(closed)
            }
            _ => Err(CtlError::new(
                code::INTERNAL,
                "not a remote op reached the remote handler",
            )),
        }
    }

    /// Every hidden session as the remote ops say it (rule 1303): its label among the hidden ones, folder, state word,
    /// agent and Claude session, from this window's own marks. Never a strip tab (`tab_facts` is the strip's).
    pub(crate) fn hidden_rows(&self) -> Vec<HiddenRow> {
        use flare_agent::kinds::DetectedAgent as D;
        let ind = self.hub.indicator();
        self.model
            .hidden()
            .iter()
            .zip(self.model.hidden_labels())
            .map(|(h, title)| {
                let id = h.tab.id.as_str();
                let state = if ind.question_ids().contains(id) {
                    "question"
                } else if ind.failed_ids().contains(id) {
                    "failed"
                } else if ind.working_ids().contains(id) {
                    "working"
                } else if ind.done_ids().contains(id) {
                    "done"
                } else {
                    "idle"
                };
                HiddenRow {
                    id: h.tab.id.clone(),
                    title,
                    folder: h.tab.cwd.clone(),
                    state,
                    agent: match self.hub.agent_kind(id) {
                        Some(D::Claude) => Some("claude"),
                        Some(D::Codex) => Some("codex"),
                        Some(D::Agy) => Some("agy"),
                        Some(D::Other) | None => None,
                    },
                    session: self.hub.claude_session(id).map(str::to_string),
                }
            })
            .collect()
    }

    /// `remote.status` (remote sessions PR 4, rules 294 and 1303): every hidden session as this window's own marks say
    /// it: one state word, the agent, its Claude session, the folder and title, how long it has worked, the words of
    /// its question and the kind of its failure. Words only; nothing here is a path to read or a mark to copy. Its
    /// opener sizes it (`sized: viewer`, rule 1302).
    pub(crate) fn remote_status_tabs(&self) -> Vec<Value> {
        use flare_ctl::remote::{QUESTION_MAX, TabState};
        self.hidden_rows()
            .into_iter()
            .map(|f| {
                let id = f.id.as_str();
                let sized = match self.deps.host.size_owner(id) {
                    crate::tab_host::SizeOwner::Local => "host",
                    crate::tab_host::SizeOwner::Remote => "viewer",
                };
                let mut v = json!({
                    "tab": f.id,
                    "state": f.state,
                    "kind": f.agent,
                    "session": f.session,
                    "folder": f.folder,
                    "title": f.title,
                    "sized": sized,
                    // Rule 1581: the tab's context in use (0 to 100, null while not known). Its key also tells the
                    // viewer this host answers `remote.compact`: an older host has neither.
                    "context": (f.agent == Some("claude")).then(|| self.usage.context_of(id)).flatten(),
                });
                match TabState::parse(f.state) {
                    Some(TabState::Working) => {
                        if let Some(ms) = self.hub.working_for(id) {
                            v["working_for"] = json!(ms);
                        }
                    }
                    Some(TabState::Question) => {
                        if let Some(q) = self.hub.question_text(id) {
                            let q: String = q.chars().take(QUESTION_MAX).collect();
                            v["question_text"] = json!(q);
                        }
                        // A key of its own: a viewer reads `question_text` as the question tool's words (rule 1441).
                        if let Some(p) = self.hub.permission_text(id) {
                            let p: String = p.chars().take(QUESTION_MAX).collect();
                            v["permission_text"] = json!(p);
                        }
                        // Rule 2111: the whole question with its options, so the opener's plugins can answer it. Its key
                        // also tells the viewer that this host reports it: an older host has none.
                        if let Some(q) = self.hub.pending_question(id) {
                            v["asks"] = q;
                        }
                    }
                    Some(TabState::Failed) => {
                        if let Some(k) = self.hub.failed_kind(id) {
                            v["failed"] = json!(k);
                        }
                    }
                    _ => {}
                }
                v
            })
            .collect()
    }

    /// The closes of remote tabs their hosts have not confirmed (the window's start; a fake's in a test).
    pub fn set_remote_closes(&mut self, closes: Arc<crate::remote_closes::Closes>) {
        self.remote_closes = Some(closes);
    }

    /// Rule 2078: a remote tab a person closes is written down until its host says that the session is gone. A tab
    /// whose link already ended has no session there.
    pub(super) fn note_remote_close(&self, id: &str) {
        let Some(closes) = &self.remote_closes else {
            return;
        };
        let Some(machine) = self
            .model
            .state
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.remote.as_ref())
        else {
            return;
        };
        match self.model.remote_live(id) {
            Some(live) => {
                if live.link() != flare_term::remote_pty::LinkState::Ended
                    && let Some(o) = live.open_id()
                {
                    closes.add(&machine.id, &o, live.host_tab().is_some());
                }
            }
            // Closed while the saved tabs still come back: it has no link yet, only what `tabs.json` says.
            None => {
                let saved = (self.model.slots().iter().position(|s| s == id))
                    .and_then(|i| self.boot_saved.tabs.get(i))
                    .and_then(|t| t.remote.as_ref());
                if let Some(r) = saved
                    && let Some(o) = &r.open_id
                {
                    closes.add(&r.machine, o, r.host_tab.is_some());
                }
            }
        }
    }

    /// The saved tabs are back: the closes an earlier run could not deliver go out, but never for a session a tab
    /// here shows (rule 2078).
    pub(super) fn start_remote_closes(&self, plan: &flare_tabs::restore::Restored) {
        if let Some(c) = &self.remote_closes {
            let remote = plan.tabs.iter().filter_map(|t| t.remote.as_ref());
            c.start(remote.filter_map(|r| r.open_id.clone()).collect());
        }
    }

    /// Rule 1305: a hidden session ends at once, with no ask here (its opener asked), and never joins this window's
    /// reopen list (rule 1236): it never showed here. Its followers hear `no_tab` from now.
    pub(crate) fn close_hidden_now(&mut self, id: &str) {
        self.note_close(id);
        self.deps.host.kill(id);
        self.working.remove(id);
        self.restoring.remove(id);
        self.model.close_hidden(id);
        self.term.tab_closed(id);
        self.forget_tab_surfaces(id);
        self.refresh();
    }
    /// Rules 296 and 1302: this host holds the system awake while a hidden session (followed or not: nobody here sees
    /// it, and its opener cannot reach a sleeping host) or a tab a remote viewer follows has an agent at work, and lets
    /// go once none does or the window ends (the hold is dropped with it).
    ///
    /// With "Keep the PC awake while agents work" on (rule 296 as amended 2026-12-25) an agent at work in any tab this
    /// machine runs holds it too, and for a minute after the last of them ([`crate::awake_grace`]). A remote tab's work
    /// is its own host's: it never holds this machine.
    pub(crate) fn sync_keep_awake(&mut self) {
        let at_work = |t: &str| self.hub.working(t) && self.hub.agent_here(t);
        let hidden_work = self.model.hidden().iter().any(|h| at_work(&h.tab.id));
        let remote_want = hidden_work
            || self
                .remote_host
                .as_ref()
                .is_some_and(|h| h.followed_tabs().iter().any(|t| at_work(t)));
        let busy = hidden_work
            || self
                .model
                .state
                .tabs
                .iter()
                .any(|t| t.remote.is_none() && at_work(&t.id));
        let on = flare_settings::agent_prefs::keep_awake_on(&self.prefs);
        // Stepped every time, a remote session at work or not: the grace counts from the last work it saw.
        let now = self.now();
        let local_want = self.awake.step(on, busy, now);
        if self.awake.next_due().is_some() {
            self.kick();
        }
        match (remote_want || local_want, self.awake_hold.is_some()) {
            (true, false) => {
                self.awake_hold = self.keep_awake.as_ref().map(|k| k.hold());
                if self.awake_hold.is_some() {
                    crate::diag_ctl::crumb_often(
                        "keep-awake",
                        &[("held", crate::diag_ctl::txt("1"))],
                    );
                }
            }
            (false, true) => {
                self.awake_hold = None;
                crate::diag_ctl::crumb_often("keep-awake", &[("held", crate::diag_ctl::txt("0"))]);
            }
            _ => {}
        }
        self.sync_no_nap();
    }

    /// Rule 1392: while a remote viewer follows any tab of this host, the app is kept out of App Nap (macOS), so the
    /// viewer's keys echo at once; the last follower gone lets go. Idle system sleep is left to the keep-awake above.
    fn sync_no_nap(&mut self) {
        let want = self
            .remote_host
            .as_ref()
            .is_some_and(|h| !h.followed_tabs().is_empty());
        match (want, self.nap_hold.is_some()) {
            (true, false) => {
                self.nap_hold = self.no_nap.as_ref().map(|k| k.hold());
                if self.nap_hold.is_some() {
                    crate::diag_ctl::crumb_often(
                        "no-app-nap",
                        &[("held", crate::diag_ctl::txt("1"))],
                    );
                }
            }
            (false, true) => {
                self.nap_hold = None;
                crate::diag_ctl::crumb_often("no-app-nap", &[("held", crate::diag_ctl::txt("0"))]);
            }
            _ => {}
        }
    }

    /// What holds the system awake while an agent works (startup; a test gives a fake).
    pub fn set_keep_awake(&mut self, k: Arc<dyn flare_win::keep_awake::KeepAwake>) {
        self.keep_awake = Some(k);
    }

    /// What keeps the host out of App Nap while it serves a remote session (startup; a test gives a fake).
    pub fn set_no_nap(&mut self, k: Arc<dyn flare_win::app_nap::NoNap>) {
        self.no_nap = Some(k);
    }

    /// Whether this host holds App Nap off now (tests).
    #[cfg(test)]
    pub(crate) fn holds_no_nap(&self) -> bool {
        self.nap_hold.is_some()
    }

    /// Whether this host holds the system awake now (tests and the probe).
    pub(crate) fn holds_awake(&self) -> bool {
        self.awake_hold.is_some()
    }

    /// Remote sessions PR 7: the machines as `machines.json` holds them now (read at start, or saved by Settings >
    /// Machines). The + menu lists them, and every remote tab takes its machine's name and system (its logo).
    pub(crate) fn set_machines(&mut self, list: Vec<crate::machines::Machine>) {
        let before = std::mem::replace(&mut self.machines, list);
        self.tag_remote_tabs();
        self.refresh();
        if self.web.remote_on() {
            use crate::host_tunnels::computer;
            let now: Vec<_> = self.machines.iter().map(computer).collect();
            let mut gone: Vec<_> = before.iter().map(computer).collect();
            gone.retain(|c| !now.contains(c));
            self.web.computers_gone(gone);
        }
    }

    /// Whose browser each remote tab's page is, told to the panels and the web panel; before anything that can open a
    /// page. A page (its panel open or closed) whose computer is not in the list any more, or is another one now, is
    /// closed for good: it is opened nowhere else.
    pub(super) fn sync_places(&mut self) {
        if !self.web.remote_on() {
            return;
        }
        use crate::host_tunnels::computer;
        use crate::web_ctl::Place;
        let mut places = HashMap::new();
        let read = self.machines_read;
        for (tab, _) in self.shell_tabs() {
            let Some(tag) = self.model.remote_of(&tab) else {
                continue;
            };
            let machine = self.machines.iter().find(|m| m.id == tag.id);
            let place = match (machine, read) {
                (_, None) => Place::Unread,
                (Some(m), _) => Place::Linked(Box::new(m.clone())),
                (None, Some(true)) => Place::Gone(tag.name.clone()),
                (None, Some(false)) => Place::Unsure(tag.name.clone()),
            };
            if let Some(whole) = read
                && self.panels.holds_page(&tab)
            {
                match (self.panels.page_home(&tab), machine.map(computer)) {
                    // Not in a list that was not read whole: its page is kept for a better one.
                    (Some(_), None) if !whole => {}
                    (Some(was), now) if now.as_ref() != Some(was) => {
                        self.panels.forget(&tab);
                        self.panel_changed(&tab);
                    }
                    (None, Some(now)) => self.panels.set_page_home(&tab, now),
                    _ => {}
                }
            }
            places.insert(tab, place);
        }
        self.web.set_places(places);
    }

    /// The linked computer of each remote tab, for the panels' file; None while the switch is off.
    pub(super) fn panel_homes(&self) -> Option<HashMap<String, String>> {
        self.web.remote_on().then(|| {
            (self.shell_tabs().into_iter())
                .filter_map(|(tab, _)| {
                    let id = self.model.remote_of(&tab)?.id.clone();
                    Some((tab, id))
                })
                .collect()
        })
    }

    /// The machines this window knows (the tests).
    #[cfg(test)]
    pub(crate) fn machines(&self) -> &[crate::machines::Machine] {
        &self.machines
    }

    /// Rule 1213: a remote tab opened in the host's home folder: the first folder its host's shell names joins the recent
    /// folders with the tab's machine. Any other tab, or a later folder, changes nothing.
    pub(crate) fn remember_remote_home(&mut self, id: &str, path: &str) {
        if path.trim().is_empty() || !self.remote_home.remove(id) {
            return;
        }
        if let Some(tag) = self.model.remote_of(id).cloned() {
            // Rule 1215: only a Windows host's folders are one whatever their case.
            let fold_case = tag.kind == Some(flare_tabs::tabs::Os::Pc);
            flare_settings::recent_roots::remember_remote_root(
                &self.prefs,
                &tag.id,
                path,
                fold_case,
            );
        }
    }

    /// A remote tab's tag for the machine `id`: its name and system when the machines name it, else its id alone.
    pub(crate) fn machine_tag(&self, id: &str) -> flare_tabs::tabs::MachineTag {
        self.machines.iter().find(|m| m.id == id).map_or_else(
            || flare_tabs::tabs::MachineTag::of_id(id),
            |m| flare_tabs::tabs::MachineTag {
                id: m.id.clone(),
                name: m.name.clone(),
                kind: m.kind,
            },
        )
    }

    /// Every remote tab takes its machine's name and system from the machines known now (a restored tab knew its id
    /// only). A machine no longer listed keeps the tag it had.
    pub(crate) fn tag_remote_tabs(&mut self) {
        let tags: Vec<(usize, flare_tabs::tabs::MachineTag)> = self
            .model
            .state
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.remote.as_ref().map(|r| (i, r.id.clone())))
            .filter(|(_, id)| self.machines.iter().any(|m| &m.id == id))
            .map(|(i, id)| (i, self.machine_tag(&id)))
            .collect();
        for (i, tag) in tags {
            if let Some(t) = self.model.state.tabs.get_mut(i) {
                t.remote = Some(tag);
            }
        }
    }

    /// Rules 1613 and 1614 on the viewer: a remote tab whose machine stopped answering shows no work and no question any
    /// more (its line is in the terminal), and one that has been silent for long is told once for the machine.
    pub(crate) fn sync_remote_silence(&mut self) {
        let news: Vec<(String, flare_term::remote_pty::SilenceNews)> = self
            .model
            .state
            .tabs
            .iter()
            .filter(|t| t.remote.is_some())
            .filter_map(|t| {
                let n = self.model.remote_live(&t.id)?.take_silence();
                (n.news || n.tell).then(|| (t.id.clone(), n))
            })
            .collect();
        for (id, n) in news {
            if n.news {
                self.hub.on_remote_silent(&id);
            }
            if n.tell {
                self.notify_silence(&id);
            }
        }
    }

    /// The "Reconnecting" chip: over the tab in front once its link was live and has been gone for
    /// [`RECONNECTING_AFTER_MS`], until it is live again. A tab that never connected has its own look, a tab whose
    /// session ended is not coming back, and a machine that does not respond has its red line (rule 1613): none of
    /// them has the chip. True when it came or went.
    pub(crate) fn sync_reconnecting(&mut self) -> bool {
        use flare_term::remote_pty::LinkState;
        let now = self.now();
        let old = std::mem::take(&mut self.reconnecting.away);
        // Every remote tab, not the front one alone: a tab that has been away behind it shows the chip when picked.
        for t in &self.model.state.tabs {
            let Some(l) = self.model.remote_live(&t.id) else {
                continue;
            };
            let gone = matches!(l.link(), LinkState::Down | LinkState::Connecting);
            let lives = l.lives();
            if gone && lives > 0 && !l.silent() {
                let since = old
                    .get(&t.id)
                    .filter(|(n, _)| *n == lives)
                    .map_or(now, |(_, since)| *since);
                self.reconnecting.away.insert(t.id.clone(), (lives, since));
            }
        }
        let at = self
            .model
            .active_shell()
            .filter(|_| !self.skeleton.get())
            .and_then(|t| self.reconnecting.away.get(&t.id))
            .map(|(_, since)| since + RECONNECTING_AFTER_MS);
        let shown = at.is_some_and(|t| now >= t);
        self.reconnecting.due = at.filter(|_| !shown);
        let changed = shown != self.reconnecting.shown;
        self.reconnecting.shown = shown;
        if changed && let Some(app) = self.app() {
            app.set_reconnecting(shown);
        }
        changed
    }

    /// A remote tab's link and the agent its host last named, for dictation. None for a tab that runs here.
    pub(crate) fn dictation_far(&self, id: &str) -> Option<crate::dictation_ctl::FarTab> {
        use crate::dictation_ctl::{FarLink, FarTab};
        use flare_agent::kinds::DetectedAgent;
        use flare_term::remote_pty::LinkState;
        if !self.hub.is_remote(id) {
            return None;
        }
        let link = match self.model.remote_live(id) {
            Some(l) if l.link() == LinkState::Ended => FarLink::Ended,
            Some(l) if l.link() == LinkState::Live && !l.silent() => FarLink::Up,
            _ => FarLink::Away,
        };
        let agent = self.hub.remote_agent(id).and_then(|k| match k {
            DetectedAgent::Claude => Some("claude".to_string()),
            DetectedAgent::Codex => Some("codex".to_string()),
            DetectedAgent::Agy => Some("agy".to_string()),
            DetectedAgent::Other => None,
        });
        Some(FarTab { link, agent })
    }

    /// The pastes the remote tabs' links gave up on, by tab: dictation copies its own words among them (rule 224).
    pub(crate) fn take_unsent_words(&self) -> Vec<(String, Vec<String>)> {
        self.model
            .state
            .tabs
            .iter()
            .filter(|t| t.remote.is_some())
            .filter_map(|t| {
                let lost = self.model.remote_live(&t.id)?.take_unsent();
                (!lost.is_empty()).then(|| (t.id.clone(), lost))
            })
            .collect()
    }

    /// Remote sessions PR 4 on the viewer (rule 294): a remote tab's link brought the host's status of it. Each remote
    /// tab's newest status is applied once; the hub turns it into marks (question and working, never a copied done).
    /// Rule 1279: the folder the host names (already a safe path, `remote_status::host_folder`) becomes the tab's, so
    /// a tab opened in the host's home (`~`) shows its real folder within a poll of opening, without the first
    /// prompt's folder report the snapshot strips (rule 289); it also names that home for the recent folders (rule
    /// 1213). True when a tab's folder, or the context its row shows, changed.
    pub(crate) fn sync_remote_status(&mut self) -> bool {
        let news: Vec<(String, flare_term::remote_pty::HostStatus)> = self
            .model
            .state
            .tabs
            .iter()
            .filter(|t| t.remote.is_some())
            .filter_map(|t| {
                self.model
                    .remote_live(&t.id)
                    .and_then(flare_term::remote_pty::RemoteLive::take_status)
                    .map(|s| (t.id.clone(), s))
            })
            .collect();
        let mut changed = false;
        for (id, st) in news {
            self.rconvo.heard(&id, st.host_sized, st.session.is_some());
            self.hub.on_remote_status(&id, &st);
            match &st.session {
                Some(s) => self.far_sessions.insert(id.clone(), s.clone()),
                None => self.far_sessions.remove(&id),
            };
            let was = self.remote_compact.get(&id).copied().flatten();
            if st.compact {
                self.remote_compact.insert(id.clone(), st.context);
            } else {
                self.remote_compact.remove(&id);
            }
            // The row may show it (rule 1819).
            let now = self.remote_compact.get(&id).copied().flatten();
            changed |= now != was && self.context_on_rows();
            if let Some(folder) = st
                .folder
                .as_deref()
                .filter(|f| crate::remote_status::host_folder(f))
            {
                if self.model.set_cwd(&id, folder) {
                    changed = true;
                }
                self.remember_remote_home(&id, folder);
            }
        }
        self.want_remote_status();
        changed
    }

    /// Each remote tab's link hands on its host's next status, the same one too, while the tab's question mark is out of
    /// step with the host's last word (rule 1814).
    pub(crate) fn want_remote_status(&self) {
        for t in &self.model.state.tabs {
            if t.remote.is_some()
                && let Some(live) = self.model.remote_live(&t.id)
            {
                live.want_status_again(self.hub.remote_out_of_step(&t.id));
            }
        }
    }

    /// Remote sessions PR 7 (rule 1193): each remote tab's link polls its conversation only while its view is wanted,
    /// and the window shows the view of the tab in front. True when what the window shows changed.
    pub(crate) fn sync_remote_convo(&mut self) -> bool {
        for t in &self.model.state.tabs {
            if t.remote.is_some()
                && let Some(live) = self.model.remote_live(&t.id)
            {
                live.want_convo(self.rconvo.wanted(&t.id));
            }
        }
        let before = self.rconvo.shown.clone();
        self.push_remote_convo();
        before != self.rconvo.shown
    }

    /// The tab in front, when its fitted view stands: it is remote, the host sizes it, and its conversation came.
    fn remote_convo_front(&self) -> Option<(String, flare_term::remote_pty::RemoteLive)> {
        let id = self.model.state.active_id.clone()?;
        self.model.remote_of(&id)?;
        let live = self.model.remote_live(&id)?.clone();
        (self.rconvo.wanted(&id) && live.convo_version() > 0).then_some((id, live))
    }

    /// Rule 1211: the tab in front and its Claude session, when the host's own fitted view stands for it: a tab of this
    /// host that a remote viewer sizes and typed in last (rule 1212), with a session.
    fn host_convo_want(&self) -> Option<(String, String)> {
        let id = self.model.state.active_id.clone()?;
        if !self.is_shell_tab(&id) {
            return None;
        }
        let session = self.hub.claude_session(&id);
        host_view_stands(
            self.deps.host.viewer_typed_last(&id),
            self.model.remote_of(&id).is_some(),
            session.is_some(),
        )
        .then(|| (id, session.unwrap_or_default().to_string()))
    }

    /// Whether the fitted view is up now (the key path reads it).
    pub(crate) fn remote_convo_shown(&self) -> bool {
        self.rconvo.shown.is_some()
    }

    /// The window shows the fitted view of the tab in front (a remote tab's, rule 1193, or this host's own, rule 1211),
    /// or the terminal. The lines are written again only when the conversation or the tab changed.
    pub(crate) fn push_remote_convo(&mut self) {
        let Some(app) = self.app() else { return };
        let remote = self.remote_convo_front();
        let host = self.host_convo_want();
        let now = match (&remote, &host) {
            (Some((id, live)), _) => Some((id.clone(), live.convo_version())),
            (None, Some((id, session))) => self
                .hconvo
                .shown_for(id, session)
                .map(|(v, _)| (id.clone(), v)),
            (None, None) => None,
        };
        if now == self.rconvo.shown {
            return;
        }
        let line = |role: &str, text: &str, tool: Option<&str>| crate::RemoteConvoLine {
            role: role.into(),
            text: text.into(),
            tool: tool.unwrap_or_default().into(),
        };
        let shown: Option<(Vec<crate::RemoteConvoLine>, String)> = match (remote, host) {
            (Some((id, live)), _) => Some((
                live.convo()
                    .1
                    .iter()
                    .map(|l| line(&l.role, &l.text, l.tool.as_deref()))
                    .collect(),
                self.model
                    .remote_of(&id)
                    .map(|m| m.name.clone())
                    .unwrap_or_default(),
            )),
            (None, Some((id, session))) => self.hconvo.shown_for(&id, &session).map(|(_, e)| {
                let mirror_lines = crate::remote_link::entry_lines(e);
                (
                    mirror_lines
                        .iter()
                        .map(|l| line(&l.role, &l.text, l.tool.as_deref()))
                        .collect(),
                    // The live terminal is on the viewer's screen: the line names that machine.
                    self.hconvo.viewer(&id).to_string(),
                )
            }),
            (None, None) => None,
        };
        match shown {
            Some((lines, machine)) => {
                app.set_rconvo_lines(slint::ModelRc::new(slint::VecModel::from(lines)));
                app.set_rconvo_machine(machine.into());
                app.set_rconvo_open(true);
            }
            None => app.set_rconvo_open(false),
        }
        self.rconvo.shown = now;
    }

    /// A click on the fitted view, or a key while it is up (rule 1193): the live terminal comes back on this screen and
    /// this window sizes it again (rule 282, the last typist sets the size). On a remote tab the link sends this
    /// window's size; on a tab of this host (rule 1211) the tab takes this window's size back from the remote viewer,
    /// whose window then shows its own fitted view.
    pub(crate) fn remote_convo_take_over(&mut self) {
        let Some((id, _)) = self.rconvo.shown.clone() else {
            return;
        };
        if self.model.remote_of(&id).is_some() {
            if let Some(live) = self.model.remote_live(&id) {
                live.retake_size();
                live.want_convo(false);
            }
            self.rconvo.taken.insert(id);
        } else {
            self.deps.host.take_size_back(&id);
        }
        self.push_remote_convo();
        self.refresh();
    }

    /// Rule 1211: when the host's own fitted view next wants its conversation read (the window clock), while it stands.
    pub(crate) fn host_convo_due(&self) -> Option<u64> {
        self.host_convo_want()?;
        if self.hconvo.reading {
            return None;
        }
        Some(self.hconvo.due.unwrap_or_else(|| self.now()))
    }

    /// The timer's turn (rule 1211): while the host's own fitted view stands, its conversation is read again on a
    /// worker every [`HOST_CONVO_EVERY_MS`], one read at a time. The transcript is found and read there, never here.
    pub(crate) fn host_convo_tick(&mut self, now: u64) {
        let Some((tab, session)) = self.host_convo_want() else {
            self.hconvo.due = None;
            return;
        };
        if self.hconvo.reading || self.hconvo.due.is_some_and(|d| now < d) {
            return;
        }
        // Set before the returns below, so a turn that reads nothing does not come due again at once.
        self.hconvo.due = Some(now + HOST_CONVO_EVERY_MS);
        let Some(dir) = self.convo.claude_dir() else {
            return;
        };
        let Some(folder) = self
            .shell_tabs()
            .into_iter()
            .find(|(id, _)| id == &tab)
            .map(|(_, f)| f)
        else {
            return;
        };
        self.hconvo.reading = true;
        let since = self.hconvo.since(&tab, &session);
        let feeds = Arc::clone(&self.hconvo.feeds);
        let post = Arc::clone(&self.deps.post);
        let spawned = std::thread::Builder::new()
            .name("flare-host-convo".into())
            .spawn(move || {
                let answer = crate::remote_convo::transcript_of(&dir, &folder, &session)
                    .and_then(|path| feeds.read(&tab, &session, &path, since).ok())
                    .map(|a| a.to_json(&tab));
                post(super::UiMsg::HostConvo(HostConvoRead {
                    tab,
                    session,
                    answer,
                }));
            });
        if let Err(e) = spawned {
            self.hconvo.reading = false;
            log::warn!("could not start the conversation read: {e}");
        }
    }

    /// A worker's read for the host's own fitted view (rule 1211): taken, and the window shows it while it stands.
    pub(crate) fn on_host_convo(&mut self, read: HostConvoRead) {
        let open = self.is_shell_tab(&read.tab);
        if self.hconvo.take_if_open(&read, open) {
            self.push_remote_convo();
        }
        self.kick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(tab: &str, session: &str, answer: Value) -> HostConvoRead {
        HostConvoRead {
            tab: tab.into(),
            session: session.into(),
            answer: Some(answer),
        }
    }

    fn said(seq: u64, text: &str) -> Value {
        json!({"seq": seq, "role": "assistant", "text": text})
    }

    fn texts(v: &HostConvoView, tab: &str, session: &str) -> Vec<String> {
        v.shown_for(tab, session)
            .map(|(_, e)| e.iter().map(|(_, e)| e.text.clone()).collect())
            .unwrap_or_default()
    }

    /// Rule 1211: the host's own window shows the fitted view only for a tab of its own that a remote viewer sizes and
    /// typed in last (rule 1212) and that has a Claude session; its own sizing or typing, a remote tab or a plain shell
    /// keeps the terminal.
    #[test]
    fn the_host_view_stands_only_for_an_agent_tab_of_this_host_a_viewer_sizes() {
        assert!(host_view_stands(true, false, true));
        assert!(
            !host_view_stands(false, false, true),
            "this window sizes it or typed last"
        );
        assert!(!host_view_stands(true, false, false), "a plain shell");
        assert!(
            !host_view_stands(true, true, true),
            "a remote tab has the viewer's view"
        );
        assert!(!host_view_stands(false, true, false));
    }

    /// The view shows nothing until a read brought words; each entry is taken once by its number, and the version
    /// counts each change.
    #[test]
    fn the_host_view_shows_once_words_came_and_takes_each_entry_once() {
        let mut v = HostConvoView::default();
        assert_eq!(v.shown_for("t1", "s"), None);
        assert!(!v.take(&read(
            "t1",
            "s",
            json!({"entries": [], "reset": false, "to": 0})
        )));
        assert_eq!(
            v.shown_for("t1", "s"),
            None,
            "an empty transcript shows nothing yet"
        );
        assert!(v.take(&read(
            "t1",
            "s",
            json!({"entries": [said(1, "one"), said(2, "two")], "reset": false})
        )));
        assert_eq!(texts(&v, "t1", "s"), ["one", "two"]);
        assert_eq!(v.since("t1", "s"), 2);
        let first = v.shown_for("t1", "s").map(|(n, _)| n);
        assert!(!v.take(&read(
            "t1",
            "s",
            json!({"entries": [said(2, "two")], "reset": false})
        )));
        assert_eq!(v.shown_for("t1", "s").map(|(n, _)| n), first, "nothing new");
        assert!(v.take(&read(
            "t1",
            "s",
            json!({"entries": [said(3, "three")], "reset": false})
        )));
        assert_eq!(texts(&v, "t1", "s"), ["one", "two", "three"]);
        // A read that failed changes nothing.
        assert!(!v.take(&HostConvoRead {
            tab: "t1".into(),
            session: "s".into(),
            answer: None,
        }));
        assert_eq!(texts(&v, "t1", "s").len(), 3);
    }

    /// Another session in the tab, or another tab, starts over: what was held is not shown for it, and it is asked
    /// from nothing.
    #[test]
    fn another_session_or_tab_starts_the_host_view_over() {
        let mut v = HostConvoView::default();
        v.take(&read(
            "t1",
            "s",
            json!({"entries": [said(1, "old")], "reset": false}),
        ));
        assert_eq!(v.since("t1", "s2"), 0);
        assert_eq!(v.shown_for("t1", "s2"), None);
        assert_eq!(v.since("t2", "s"), 0);
        v.take(&read(
            "t1",
            "s2",
            json!({"entries": [said(2, "new")], "reset": true}),
        ));
        assert_eq!(texts(&v, "t1", "s2"), ["new"]);
        assert_eq!(v.shown_for("t1", "s"), None);
        // The tab closed: its words and its viewer go.
        v.sized_by("t1", Some("Mac Mini"));
        assert_eq!(v.viewer("t1"), "Mac Mini");
        v.forget("t1");
        assert_eq!(v.viewer("t1"), "");
        assert_eq!(v.shown_for("t1", "s2"), None);
    }

    /// Rule 1211: a read that comes back after its tab closed is dropped, and the next read can start.
    #[test]
    fn a_read_for_a_closed_tab_is_dropped() {
        let mut v = HostConvoView {
            reading: true,
            ..HostConvoView::default()
        };
        let late = read(
            "gone",
            "s",
            json!({"entries": [said(1, "late")], "reset": false}),
        );
        assert!(!v.take_if_open(&late, false));
        assert!(v.read.is_none(), "nothing of the closed tab is held");
        assert!(!v.reading, "the next read can start");
        assert!(v.take_if_open(&late, true), "an open tab's read is taken");
        assert_eq!(texts(&v, "gone", "s"), ["late"]);
    }

    /// The viewer's machine as its resize named it; a bridge that named none leaves the line without a machine.
    #[test]
    fn the_host_view_names_the_viewer_that_sized_the_tab() {
        let mut v = HostConvoView::default();
        v.sized_by("t1", Some("Mac Mini"));
        assert_eq!(v.viewer("t1"), "Mac Mini");
        v.sized_by("t1", None);
        assert_eq!(v.viewer("t1"), "");
        assert_eq!(v.viewer("t2"), "");
    }
}
