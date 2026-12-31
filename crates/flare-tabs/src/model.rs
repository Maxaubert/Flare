//! TabModel: the window tab state (Task 18).
//!
//! Source: PT App.tsx (state, openTab, closeNow, the mru effect, commitWalk, next-tab, jump-tab,
//! settings cases, the tabsChanged effect). One object the UI thread owns; the glue calls it.

use crate::restore::{
    ChatTab, Restored, SESSION_NEW, SavedHidden, SavedRemote, SavedTab, SavedTabs, Spawn,
    peek_state, settle_restore_from,
};
use crate::tab_mru::{Walk, start_walk, step_walk, sync_mru, touch_mru, walk_holds, walk_target};
use crate::tabs::{self, MachineTag, Pending, SETTINGS_ID, Tab, TabKind, TabState};
use flare_agent::kinds::AgentKind;
use flare_settings::tab_switch::TabSwitch;
use flare_term::remote_pty::RemoteLive;
use std::collections::{HashMap, HashSet};

/// The window's tab list, the used list, the Ctrl walk, the restore flag and the agents.
pub struct TabModel {
    pub state: TabState,
    mru: Vec<String>,
    walk: Option<Walk>,
    slots: Vec<String>,
    /// The placeholder the boot put in front (`peek_state`): any other pending front was the owner's click.
    boot_front: Option<String>,
    seq: u64,
    clock_ms: u64,
    restore_done: bool,
    agents: HashMap<String, AgentKind>,
    /// Each Claude tab's session as `tabs.json` saves it (rule 1286): the id its hooks named, or `SESSION_NEW`.
    sessions: HashMap<String, String>,
    /// The session a tab had and that could not be resumed (rule 1609): `tabs.json` keeps it, never `SESSION_NEW`, until
    /// a Claude in the tab names its own.
    kept: HashMap<String, String>,
    /// The agent, and its session, that left a tab by itself and is still saved ([`TabModel::agent_left`]).
    left: HashMap<String, (AgentKind, Option<String>)>,
    /// Each local tab's extra accounts (rule 1542), as (ai, id): its shell's, saved so a restored tab runs under them.
    accounts: HashMap<String, Vec<(String, String)>>,
    /// The tabs shown as a chat, by id; every other tab is a terminal. A chat tab's agent and session are these: what runs
    /// under its shell says nothing about it.
    chats: HashMap<String, ChatTab>,
    /// The names the user gave (2026-12-26), by tab id: an agent's or a program's title never writes here.
    names: HashMap<String, String>,
    /// Each remote tab's live state (remote sessions PR 3): the host's id of the tab and the output it read, which
    /// `tabs.json` keeps so a restart attaches to the same session (rule 288).
    remotes: HashMap<String, RemoteLive>,
    /// Sessions this machine runs for another machine's Flare (rule 1302): never in `state`, so the strip, the
    /// sidebar, the used list, Ctrl+Tab, Ctrl+1..9 and every front pick pass them by. Their agents and sessions live
    /// in `agents` and `sessions` as any tab's do.
    hidden: Vec<Hidden>,
    /// A random word of this run, in every hidden session's id (rule 1307): the window clock starts at 0 each run, so a
    /// plain id (`t0-6`) comes back after a restart naming whatever tab took that place, and an opener would follow it.
    run: u64,
}

/// Pure: a hidden session's id, `h<run>-<n>`: unique in this run and never one an earlier run gave (rule 1307).
fn hidden_id(run: u64, seq: &mut u64) -> String {
    *seq += 1;
    format!("h{run:x}-{seq}")
}

/// A random word for this run's hidden ids (no dependency: the standard hasher's seeds are random per process).
fn new_run() -> u64 {
    use std::hash::BuildHasher;
    std::collections::hash_map::RandomState::new().hash_one(0x6869_6464_656e_u64) & 0xffff_ffff_ffff
}

/// A hidden session (rule 1302): a local shell tab no strip shows, kept for the machine that opened it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hidden {
    /// Its id, folder and kind as any shell tab's; `pending` and `remote` are always None.
    pub tab: Tab,
    /// The opener's machine name, as its link named itself (updated at each attach).
    pub opener: String,
    /// The opener's `open_id` (rule 1210), kept for the session's life and saved with it.
    pub open_id: Option<String>,
    /// When it was opened (the window clock).
    pub since_ms: u64,
    /// The opener's last size: the session is born and restored at it, never at this window's size.
    pub size: Option<(u16, u16)>,
}

fn make_id(clock_ms: u64, seq: &mut u64) -> String {
    *seq += 1;
    format!("t{clock_ms:x}-{seq}")
}

impl TabModel {
    fn blank(clock_ms: u64) -> Self {
        TabModel {
            state: TabState::default(),
            mru: Vec::new(),
            walk: None,
            slots: Vec::new(),
            boot_front: None,
            seq: 0,
            clock_ms,
            restore_done: false,
            agents: HashMap::new(),
            sessions: HashMap::new(),
            kept: HashMap::new(),
            left: HashMap::new(),
            accounts: HashMap::new(),
            chats: HashMap::new(),
            names: HashMap::new(),
            remotes: HashMap::new(),
            hidden: Vec::new(),
            run: new_run(),
        }
    }

    /// The saved strip drawn at once as placeholders; `restore_done` false.
    pub fn boot(saved: &SavedTabs, clock_ms: u64) -> Self {
        let mut m = Self::blank(clock_ms);
        let mut seq = 0;
        let boot = peek_state(saved, &mut || make_id(clock_ms, &mut seq));
        m.seq = seq;
        m.boot_front = boot.state.active_id.clone();
        m.state = boot.state;
        m.slots = boot.slots;
        // A placeholder keeps its id when the restore settles, so its name stays with it.
        for (id, t) in m.slots.iter().zip(&saved.tabs) {
            if let Some(name) = t.name.as_deref().and_then(crate::restore::tab_name) {
                m.names.insert(id.clone(), name);
            }
        }
        m.after_change();
        m
    }

    /// The placeholders' ids in the order of the saved tabs. The strip itself may stand in another order: tabs saved
    /// before the groups are put together by computer.
    pub fn slots(&self) -> &[String] {
        &self.slots
    }

    /// No placeholders (tests, and a fresh start before `settle` with an empty plan).
    pub fn empty(clock_ms: u64) -> Self {
        Self::blank(clock_ms)
    }

    pub fn new_id(&mut self) -> String {
        make_id(self.clock_ms, &mut self.seq)
    }

    /// The used list, front first.
    pub fn mru(&self) -> &[String] {
        &self.mru
    }

    fn ids(&self) -> Vec<String> {
        self.state.tabs.iter().map(|t| t.id.clone()).collect()
    }

    /// The tabs of one computer stay together while two or more have tabs, so the sidebar, Ctrl+Tab, Ctrl+1 to 9 and
    /// `tabs.json` have one order. Then the mru effect: follow the strip, drop a walk that no longer holds, touch the
    /// front tab.
    fn after_change(&mut self) {
        self.state.tabs = tabs::group_tabs(std::mem::take(&mut self.state.tabs));
        let ids = self.ids();
        self.names.retain(|id, _| ids.contains(id));
        self.chats.retain(|id, _| ids.contains(id));
        let active = self.state.active_id.clone();
        self.mru = sync_mru(&self.mru, &ids, active.as_deref());
        if let Some(w) = &self.walk
            && !walk_holds(w, &ids, active.as_deref())
        {
            self.walk = None;
        }
        if self.walk.is_none()
            && let Some(a) = &active
        {
            self.mru = touch_mru(&self.mru, a);
        }
    }

    pub fn open_tab(&mut self, cwd: &str) -> String {
        let id = self.new_id();
        self.state = tabs::add_tab(&self.state, &id, cwd);
        self.after_change();
        id
    }

    /// A new remote tab on `machine` in the host's folder `cwd` (rule 287), its live state `live`.
    pub fn open_remote_tab(&mut self, machine: MachineTag, cwd: &str, live: RemoteLive) -> String {
        let id = self.new_id();
        self.state = tabs::add_remote_tab(&self.state, &id, cwd, machine);
        self.remotes.insert(id.clone(), live);
        self.after_change();
        id
    }

    /// The live state of a remote tab (a restored one gets its own here).
    pub fn set_remote_live(&mut self, id: &str, live: RemoteLive) {
        self.remotes.insert(id.to_string(), live);
    }

    pub fn remote_live(&self, id: &str) -> Option<&RemoteLive> {
        self.remotes.get(id)
    }

    /// Whether any tab is a remote tab.
    pub fn has_remote_tabs(&self) -> bool {
        !self.remotes.is_empty()
    }

    /// The machine a tab runs on, for a remote tab.
    pub fn remote_of(&self, id: &str) -> Option<&MachineTag> {
        self.state
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.remote.as_ref())
    }

    pub fn close(&mut self, id: &str) -> bool {
        if !self.state.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        self.state = tabs::close_tab(&self.state, id);
        self.agents.remove(id);
        self.sessions.remove(id);
        self.kept.remove(id);
        self.left.remove(id);
        self.accounts.remove(id);
        self.remotes.remove(id);
        self.after_change();
        true
    }

    pub fn pick(&mut self, id: &str) {
        self.state = tabs::pick_tab(&self.state, id);
        self.after_change();
    }

    pub fn reorder(&mut self, id: &str, to: usize) {
        let Some(from) = self.state.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        // A tab moves among its own computer's.
        let range = tabs::drop_range(&self.state.tabs, from);
        let to = to.clamp(range.start, range.end);
        self.state.tabs = tabs::reorder_tabs(&self.state.tabs, id, to);
        self.after_change();
    }

    /// Whether the sidebar groups the tabs by computer.
    pub fn grouped(&self) -> bool {
        tabs::on_two_computers(&self.state.tabs)
    }

    /// Moves all tabs of a computer (None: this one) in front of the group at `to`.
    pub fn move_group(&mut self, machine: Option<&str>, to: usize) {
        self.state.tabs = tabs::move_group(std::mem::take(&mut self.state.tabs), machine, to);
        self.after_change();
    }

    /// The name the user gave tab `id`.
    pub fn name_of(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    /// Names a shell tab; an empty name gives its automatic one back. False when nothing changed.
    pub fn set_name(&mut self, id: &str, name: &str) -> bool {
        let shell = |t: &Tab| t.id == id && t.kind == TabKind::Shell;
        if !self.state.tabs.iter().any(shell) {
            return false;
        }
        let new = crate::restore::tab_name(name);
        if new.as_deref() == self.name_of(id) {
            return false;
        }
        match new {
            Some(n) => self.names.insert(id.to_string(), n),
            None => self.names.remove(id),
        };
        true
    }

    /// The chat of tab `id`; None for a terminal.
    pub fn chat_of(&self, id: &str) -> Option<&ChatTab> {
        self.chats.get(id)
    }

    /// Any tab shows a chat.
    pub fn has_chats(&self) -> bool {
        !self.chats.is_empty()
    }

    /// Tab `id` shows this chat, or its terminal again (None). Only a local shell tab with an agent that can chat; false
    /// for any other, and when nothing changed.
    pub fn set_chat(&mut self, id: &str, chat: Option<ChatTab>) -> bool {
        let local = |t: &Tab| t.id == id && t.kind == TabKind::Shell && t.remote.is_none();
        if !self.state.tabs.iter().any(local)
            || chat
                .as_ref()
                .is_some_and(|c| !crate::restore::can_chat(c.agent))
            || self.chats.get(id) == chat.as_ref()
        {
            return false;
        }
        match chat {
            Some(c) => {
                // What the terminal's agent left on the tab goes: a terminal again, it must not save an old session.
                self.agents.remove(id);
                self.sessions.remove(id);
                self.kept.remove(id);
                self.chats.insert(id.to_string(), c);
            }
            None => {
                self.chats.remove(id);
            }
        }
        true
    }

    /// A hidden session in `cwd` for the machine `opener` (rule 1302): never added to the strip, so nothing in front
    /// moves and the used list never holds it.
    pub fn open_hidden(
        &mut self,
        cwd: &str,
        opener: &str,
        open_id: Option<&str>,
        size: Option<(u16, u16)>,
        now_ms: u64,
    ) -> String {
        // Rule 1307: an id no earlier run of this Flare gave, so an opener's saved id never names another session.
        let id = hidden_id(self.run, &mut self.seq);
        self.hidden.push(Hidden {
            tab: Tab {
                id: id.clone(),
                kind: TabKind::Shell,
                cwd: cwd.to_string(),
                pending: None,
                remote: None,
            },
            // Rule 1306: the one check restore uses too, so what opens is what comes back.
            opener: crate::restore::valid_opener(opener)
                .unwrap_or(crate::restore::OPENER_UNNAMED)
                .to_string(),
            open_id: open_id.map(str::to_string),
            since_ms: now_ms,
            size,
        });
        id
    }

    /// The hidden sessions, oldest first.
    pub fn hidden(&self) -> &[Hidden] {
        &self.hidden
    }

    pub fn hidden_of(&self, id: &str) -> Option<&Hidden> {
        self.hidden.iter().find(|h| h.tab.id == id)
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden_of(id).is_some()
    }

    /// The hidden session goes, with its agent, session and remote state. False for any other id.
    pub fn close_hidden(&mut self, id: &str) -> bool {
        let before = self.hidden.len();
        self.hidden.retain(|h| h.tab.id != id);
        if self.hidden.len() == before {
            return false;
        }
        self.agents.remove(id);
        self.sessions.remove(id);
        self.kept.remove(id);
        self.left.remove(id);
        self.accounts.remove(id);
        self.remotes.remove(id);
        true
    }

    /// The opener's size of a hidden session (saved with it). False when it is no hidden session or nothing changed.
    pub fn set_hidden_size(&mut self, id: &str, cols: u16, rows: u16) -> bool {
        match self.hidden.iter_mut().find(|h| h.tab.id == id) {
            Some(h) if h.size != Some((cols, rows)) => {
                h.size = Some((cols, rows));
                true
            }
            _ => false,
        }
    }

    /// The opener named itself again (each attach): a renamed machine shows its new name. A name the check refuses
    /// (rule 1306) changes nothing.
    pub fn set_hidden_opener(&mut self, id: &str, opener: &str) -> bool {
        let Some(opener) = crate::restore::valid_opener(opener) else {
            return false;
        };
        match self.hidden.iter_mut().find(|h| h.tab.id == id) {
            Some(h) if h.opener != opener => {
                h.opener = opener.to_string();
                true
            }
            _ => false,
        }
    }

    /// The hidden sessions' labels, as the strip would name them among themselves.
    pub fn hidden_labels(&self) -> Vec<String> {
        let tabs: Vec<Tab> = self.hidden.iter().map(|h| h.tab.clone()).collect();
        tabs::tab_labels(&tabs)
    }

    pub fn set_cwd(&mut self, id: &str, cwd: &str) -> bool {
        // A hidden session follows its shell's folder too (OSC 7), but nothing in the strip moves.
        if let Some(h) = self.hidden.iter_mut().find(|h| h.tab.id == id) {
            if h.tab.cwd.to_lowercase() == cwd.to_lowercase() {
                return false;
            }
            h.tab.cwd = cwd.to_string();
            return true;
        }
        match tabs::set_cwd(&self.state, id, cwd) {
            Some(s) => {
                self.state = s;
                self.after_change();
                true
            }
            None => false,
        }
    }

    /// Ctrl+Tab. In order: step the strip. Most recent: walk a snapshot taken at the first press.
    pub fn step(&mut self, dir: i32, switch: TabSwitch) {
        match switch {
            TabSwitch::Order => {
                self.state = tabs::step_tab(&self.state, dir);
                self.after_change();
            }
            TabSwitch::Recent => {
                let walk = match self.walk.take() {
                    Some(w) => step_walk(&w, dir),
                    None => {
                        let ids = self.ids();
                        let active = self.state.active_id.clone();
                        let synced = sync_mru(&self.mru, &ids, active.as_deref());
                        let list = match &active {
                            Some(a) => touch_mru(&synced, a),
                            None => synced,
                        };
                        let Some(w) = start_walk(&list) else {
                            return;
                        };
                        step_walk(&w, dir)
                    }
                };
                let target = walk_target(&walk).to_string();
                self.walk = Some(walk);
                self.state = tabs::pick_tab(&self.state, &target);
                self.after_change();
            }
        }
    }

    /// Ctrl+1..9. False (the key is not taken) for 0 or past the last tab.
    pub fn jump(&mut self, n: usize) -> bool {
        if n == 0 || n > self.state.tabs.len() {
            return false;
        }
        let id = self.state.tabs[n - 1].id.clone();
        self.pick(&id);
        true
    }

    pub fn open_settings(&mut self) {
        self.state = tabs::open_settings(&self.state);
        self.after_change();
    }

    /// The cog: back to the tab used before, found in the used list.
    pub fn toggle_settings(&mut self) {
        let ids = self.ids();
        let back = self
            .mru
            .iter()
            .find(|id| id.as_str() != SETTINGS_ID && ids.contains(id))
            .cloned();
        self.state = tabs::toggle_settings(&self.state, back.as_deref());
        self.after_change();
    }

    /// A Most recent walk goes on (Ctrl is still held after Ctrl+Tab).
    pub fn walking(&self) -> bool {
        self.walk.is_some()
    }

    /// The hold ended: the tab the walk landed on moves to the front of the used list.
    pub fn commit_walk(&mut self) {
        if let Some(w) = self.walk.take() {
            let target = walk_target(&w).to_string();
            if self.state.tabs.iter().any(|t| t.id == target) {
                self.mru = touch_mru(&self.mru, &target);
            }
        }
    }

    /// M6's hook.
    pub fn set_agent(&mut self, id: &str, kind: Option<AgentKind>) {
        match kind {
            Some(k) => {
                self.left.remove(id);
                self.agents.insert(id.to_string(), k);
            }
            None => {
                self.agents.remove(id);
            }
        }
    }

    /// The session `tabs.json` saves for a Claude tab (rule 1286): a session id or `SESSION_NEW`; anything else, and
    /// None, forgets it. Fed beside `set_agent`.
    pub fn set_session(&mut self, id: &str, session: Option<&str>) {
        match session.and_then(crate::restore::saved_session) {
            Some(s) => {
                if s != crate::restore::SESSION_NEW {
                    // Also where another tab kept it: one conversation is one tab's (rule 1609).
                    self.kept.retain(|tab, k| tab != id && *k != s);
                    self.left
                        .retain(|tab, l| tab != id && l.1.as_deref() != Some(&s));
                }
                self.sessions.insert(id.to_string(), s);
            }
            None => {
                self.sessions.remove(id);
            }
        }
    }

    /// Tab `id`'s session `session` could not be resumed (rule 1609): it is saved with the tab until another one is named.
    /// Anything but a session id, None, and one another tab is in forget it.
    pub fn keep_session(&mut self, id: &str, session: Option<&str>) {
        let elsewhere = |s: &str| {
            self.sessions.iter().any(|(t, v)| t != id && v == s)
                || self.chats.values().any(|c| c.session.as_deref() == Some(s))
        };
        match session.filter(|s| flare_agent::signal::is_session_id(s) && !elsewhere(s)) {
            Some(s) => {
                self.kept.insert(id.to_string(), s.to_string());
            }
            None => {
                self.kept.remove(id);
            }
        }
    }

    /// The session of tab `id` that could not be resumed (rule 1609).
    pub fn kept_session(&self, id: &str) -> Option<&str> {
        self.kept.get(id).map(String::as_str)
    }

    /// Tab `id`'s agent left with no sign that the person ended it: `tabs.json` keeps it and its session until
    /// [`TabModel::forget_left`], an agent in the tab, or another tab in that session. False when another tab is in the
    /// session already, or keeps it (rule 1609): one conversation is one tab's, so nothing is kept.
    pub fn agent_left(&mut self, id: &str, agent: AgentKind, session: Option<&str>) -> bool {
        let session = session.and_then(crate::restore::saved_session);
        let named = session
            .as_deref()
            .filter(|s| *s != crate::restore::SESSION_NEW);
        let mut others = self.sessions.iter().chain(&self.kept);
        if named.is_some_and(|s| others.any(|(t, v)| t != id && v == s)) {
            return false;
        }
        self.left.insert(id.to_string(), (agent, session));
        true
    }

    /// The agent that left tab `id`, and its session, while `tabs.json` still keeps them.
    pub fn left(&self, id: &str) -> Option<&(AgentKind, Option<String>)> {
        self.left.get(id)
    }

    pub fn forget_left(&mut self, id: &str) {
        self.left.remove(id);
    }

    /// The agent and session `tabs.json` saves for local tab `id`: only a Claude tab has a session (rule 1286), and one
    /// whose resume failed keeps the session it had (rule 1609) unless another agent took the tab. An agent that just left
    /// by itself is still saved ([`TabModel::agent_left`]).
    pub fn saved_agent_session(&self, id: &str) -> (Option<AgentKind>, Option<String>) {
        if let Some(c) = self.chat_of(id) {
            // An older Flare must not take a chat with nothing sent for one whose session is not known (rule 1286).
            let none = (c.agent == AgentKind::Claude).then(|| SESSION_NEW.to_string());
            return (Some(c.agent), c.session.clone().or(none));
        }
        let agent = self.agent_kind(id);
        if agent.is_none()
            && let Some((k, session)) = self.left(id)
        {
            return (Some(*k), session.clone());
        }
        match (agent, self.kept_session(id)) {
            (None | Some(AgentKind::Claude), Some(kept)) => {
                (Some(AgentKind::Claude), Some(kept.to_string()))
            }
            (Some(AgentKind::Claude), None) => (agent, self.session(id).map(str::to_string)),
            _ => (agent, None),
        }
    }

    /// The extra accounts tab `id`'s shell started under (rule 1542); empty or none forgets them (the default accounts).
    pub fn set_accounts(&mut self, id: &str, accounts: Vec<(String, String)>) {
        if accounts.is_empty() {
            self.accounts.remove(id);
        } else {
            self.accounts.insert(id.to_string(), accounts);
        }
    }

    /// The extra accounts tab `id` runs under (rule 1542); empty for the default accounts.
    pub fn accounts_of(&self, id: &str) -> &[(String, String)] {
        self.accounts.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn session(&self, id: &str) -> Option<&str> {
        self.sessions.get(id).map(String::as_str)
    }

    pub fn agent_kind(&self, id: &str) -> Option<AgentKind> {
        match self.chats.get(id) {
            Some(c) => Some(c.agent),
            None => self.agents.get(id).copied(),
        }
    }

    pub fn has_agent(&self, id: &str) -> bool {
        self.agent_kind(id).is_some()
    }

    /// Each placeholder takes over its slot in place; returns the shells to start. The restored hidden sessions
    /// (rule 1302) join the hidden list with new ids and come last in the answer: [`TabModel::is_hidden`] tells them.
    pub fn settle(&mut self, r: &Restored) -> Vec<Spawn> {
        let clock = self.clock_ms;
        let mut seq = self.seq;
        let settled = settle_restore_from(
            &self.state,
            &self.slots,
            self.boot_front.as_deref(),
            r,
            &mut || make_id(clock, &mut seq),
        );
        self.seq = seq;
        self.state = settled.state;
        self.restore_done = true;
        self.after_change();
        let mut spawn = settled.spawn;
        for s in &spawn {
            self.set_chat(&s.id, s.chat.clone());
        }
        for h in &r.hidden {
            if self.hidden.len() >= crate::restore::MAX_HIDDEN {
                break;
            }
            let id = self.open_hidden(&h.cwd, &h.opener, h.open_id.as_deref(), h.size, clock);
            spawn.push(Spawn {
                chat: None,
                accounts: h.accounts.clone(),
                id,
                cwd: h.cwd.clone(),
                resume: h.resume.clone(),
                remote: None,
            });
        }
        spawn
    }

    pub fn restore_done(&self) -> bool {
        self.restore_done
    }

    /// Rule 37: None until the restore answered, so an early strip never overwrites tabs.json.
    pub fn saved_if_restored(&self) -> Option<SavedTabs> {
        self.restore_done.then(|| self.saved())
    }

    /// Shell tabs only; `active` is the index among them, 0 when Settings is in front.
    pub fn saved(&self) -> SavedTabs {
        let shells: Vec<&Tab> = tabs::shell_tabs(&self.state);
        let active = self
            .state
            .active_id
            .as_deref()
            .and_then(|a| shells.iter().position(|t| t.id == a))
            .unwrap_or(0);
        SavedTabs {
            tabs: shells
                .iter()
                .map(|t| match &t.remote {
                    // The host owns a remote tab's session: its agent is saved for the icon only (rule 1390), never
                    // resumed here, and no session goes with it.
                    Some(m) => {
                        let live = self.remotes.get(&t.id);
                        SavedTab {
                            chat: false,
                            name: self.name_of(&t.id).map(str::to_string),
                            accounts: Vec::new(),
                            cwd: t.cwd.clone(),
                            agent: self.agent_kind(&t.id),
                            remote: Some(SavedRemote {
                                machine: m.id.clone(),
                                host_tab: live.and_then(RemoteLive::host_tab),
                                last_seq: live.map_or(0, RemoteLive::seq),
                                open_id: live.and_then(RemoteLive::open_id),
                            }),
                            session: None,
                        }
                    }
                    None => {
                        let (agent, session) = self.saved_agent_session(&t.id);
                        SavedTab {
                            chat: self.chat_of(&t.id).is_some(),
                            name: self.name_of(&t.id).map(str::to_string),
                            accounts: self.accounts_of(&t.id).to_vec(),
                            cwd: t.cwd.clone(),
                            agent,
                            remote: None,
                            session,
                        }
                    }
                })
                .collect(),
            active,
            // Rule 1302: after the strip, hidden as they are, with the opener's name, open id and size.
            hidden: self
                .hidden
                .iter()
                .map(|h| {
                    let (agent, session) = self.saved_agent_session(&h.tab.id);
                    SavedHidden {
                        cwd: h.tab.cwd.clone(),
                        agent,
                        session,
                        opener: h.opener.clone(),
                        open_id: h.open_id.clone(),
                        size: h.size,
                        accounts: self.accounts_of(&h.tab.id).to_vec(),
                    }
                })
                .collect(),
        }
    }

    /// What each tab is called: the user's name, else the automatic one (weighed against the other automatic ones).
    pub fn labels(&self) -> Vec<String> {
        if self.names.is_empty() {
            return tabs::tab_labels(&self.state.tabs);
        }
        let own = |t: &Tab| self.names.get(&t.id).cloned();
        let unnamed: Vec<Tab> = self
            .state
            .tabs
            .iter()
            .filter(|t| own(t).is_none())
            .cloned()
            .collect();
        let mut automatic = tabs::tab_labels(&unnamed).into_iter();
        self.state
            .tabs
            .iter()
            .map(|t| own(t).unwrap_or_else(|| automatic.next().unwrap_or_default()))
            .collect()
    }

    pub fn active(&self) -> Option<&Tab> {
        let id = self.state.active_id.as_deref()?;
        self.state.tabs.iter().find(|t| t.id == id)
    }

    /// None for Settings and for a placeholder.
    pub fn active_shell(&self) -> Option<&Tab> {
        self.active()
            .filter(|t| t.kind == TabKind::Shell && t.pending.is_none())
    }

    pub fn loading_ids(&self) -> HashSet<String> {
        self.state
            .tabs
            .iter()
            .filter(|t| t.pending == Some(Pending::Agent))
            .map(|t| t.id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::restore::RestoredTab;

    fn abc() -> (TabModel, String, String, String) {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        let c = m.open_tab(r"C:\c");
        (m, a, b, c)
    }

    fn front(m: &TabModel) -> Option<&str> {
        m.state.active_id.as_deref()
    }

    fn tag(id: &str) -> MachineTag {
        MachineTag::of_id(id)
    }

    fn far(m: &mut TabModel, machine: &str, cwd: &str) -> String {
        m.open_remote_tab(tag(machine), cwd, RemoteLive::default())
    }

    fn order(m: &TabModel) -> Vec<&str> {
        m.state.tabs.iter().map(|t| t.cwd.as_str()).collect()
    }

    #[test]
    fn a_name_stays_with_its_tab_and_an_empty_one_gives_the_automatic_name_back() {
        let (mut m, a, b, _c) = abc();
        assert!(m.set_name(&b, "  Server  "));
        assert!(!m.set_name(&b, "Server"), "the same name is no change");
        assert_eq!(m.labels(), ["a", "Server", "c"]);
        // The folder and the agent change: the name stays.
        m.set_cwd(&b, r"C:\other");
        m.set_agent(&b, Some(AgentKind::Claude));
        m.reorder(&b, 0);
        assert_eq!(m.labels(), ["Server", "a", "c"]);
        assert_eq!(m.saved().tabs[0].name.as_deref(), Some("Server"));
        assert!(m.set_name(&b, "   "));
        assert_eq!(m.labels(), ["other", "a", "c"]);
        assert_eq!(m.saved().tabs[0].name, None);
        m.set_name(&a, "gone");
        m.close(&a);
        assert_eq!(m.name_of(&a), None);
        m.open_settings();
        assert!(!m.set_name(SETTINGS_ID, "x"));
    }

    #[test]
    fn a_chat_tab_keeps_its_agent_and_session_whatever_its_shell_reports() {
        const SID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let (mut m, a, b, _c) = abc();
        let far = far(&mut m, "mac", "/w");
        let chat = |agent, session: Option<&str>| ChatTab {
            agent,
            session: session.map(str::to_string),
        };
        assert!(!m.set_chat(&far, Some(chat(AgentKind::Claude, None))));
        assert!(!m.set_chat(&a, Some(chat(AgentKind::Agy, None))));
        // The terminal had a Claude whose resume failed: none of it comes back after the chat.
        const OLD: &str = "1f8fad5b-d9cb-469f-a165-70867728950e";
        m.set_agent(&a, Some(AgentKind::Claude));
        m.set_session(&a, Some(OLD));
        m.keep_session(&a, Some(OLD));
        assert!(m.set_chat(&a, Some(chat(AgentKind::Codex, Some(SID)))));
        assert!(m.set_chat(&b, Some(chat(AgentKind::Claude, None))));
        assert_eq!(m.agent_kind(&a), Some(AgentKind::Codex));
        let saved = m.saved();
        let at = |cwd: &str| saved.tabs.iter().find(|t| t.cwd == cwd).unwrap();
        assert!(at(r"C:\a").chat);
        assert_eq!(at(r"C:\a").session.as_deref(), Some(SID));
        assert_eq!(at(r"C:\b").session.as_deref(), Some(SESSION_NEW));
        assert!(!at(r"C:\c").chat);
        // A terminal again: nothing of the chat is left.
        assert!(m.set_chat(&a, None));
        assert_eq!(m.agent_kind(&a), None);
        assert_eq!((m.session(&a), m.kept_session(&a)), (None, None));
        let back = m.saved().tabs.into_iter().find(|t| t.cwd == r"C:\a");
        assert_eq!(back.map(|t| (t.agent, t.session)), Some((None, None)));
        m.close(&b);
        assert_eq!(m.chat_of(&b), None);
    }

    #[test]
    fn a_named_tab_no_longer_makes_its_twin_say_the_parent() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\x\api");
        m.open_tab(r"C:\y\api");
        assert_eq!(m.labels(), ["api - x", "api - y"]);
        m.set_name(&a, "mine");
        assert_eq!(m.labels(), ["mine", "api"]);
    }

    #[test]
    fn a_saved_name_is_there_from_the_first_frame_and_after_the_restore() {
        let (mut m, a, _b, c) = abc();
        m.set_name(&a, "one");
        m.set_name(&c, "three");
        m.restore_done = true;
        let saved = m.saved();
        let mut back = TabModel::boot(&saved, 9);
        assert_eq!(back.labels(), ["one", "b", "three"]);
        // The second folder is gone: its tab goes, the names stay with the right ones.
        let r = crate::restore::plan_restore(&saved, &|p| p != r"C:\b", &|_| Vec::new());
        back.settle(&r);
        assert_eq!(back.labels(), ["one", "three"]);
        assert_eq!(
            back.saved().tabs.last().and_then(|t| t.name.clone()),
            Some("three".into())
        );
    }

    /// The tabs of a computer stand together from the moment a second computer has one, in every order there is.
    #[test]
    fn tabs_are_kept_together_by_computer_while_two_have_tabs() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab("a");
        assert!(!m.grouped());
        let x = far(&mut m, "mini", "x");
        assert!(m.grouped());
        let b = m.open_tab("b");
        assert_eq!(front(&m), Some(b.as_str()), "the new tab is in front");
        assert_eq!(order(&m), ["a", "b", "x"]);
        far(&mut m, "mini", "y");
        m.open_settings();
        m.open_tab("c");
        assert_eq!(order(&m), ["a", "b", "c", "x", "y", ""], "Settings is last");
        // Ctrl+4 and Ctrl+Tab go by the same order.
        assert!(m.jump(4));
        assert_eq!(front(&m), Some(x.as_str()));
        m.step(-1, TabSwitch::Order);
        assert_eq!(m.active().map(|t| t.cwd.as_str()), Some("c"));
        let cwds: Vec<String> = m.saved().tabs.into_iter().map(|t| t.cwd).collect();
        assert_eq!(cwds, ["a", "b", "c", "x", "y"]);
        // A tab never leaves its computer's group.
        m.reorder(&a, 99);
        assert_eq!(order(&m), ["b", "c", "a", "x", "y", ""]);
        m.reorder(&x, 0);
        assert_eq!(order(&m), ["b", "c", "a", "x", "y", ""]);
        m.reorder(SETTINGS_ID, 0);
        assert_eq!(order(&m).last(), Some(&""));
    }

    #[test]
    fn a_group_moves_as_one_and_the_last_tab_of_a_computer_ends_the_groups() {
        let mut m = TabModel::empty(0);
        m.open_tab("a");
        let x = far(&mut m, "mini", "x");
        far(&mut m, "office", "o");
        let b = m.open_tab("b");
        assert_eq!(order(&m), ["a", "b", "x", "o"]);
        m.move_group(None, 3);
        assert_eq!(order(&m), ["x", "o", "a", "b"]);
        m.move_group(Some("office"), 0);
        assert_eq!(order(&m), ["o", "x", "a", "b"]);
        m.move_group(Some("gone"), 0);
        assert_eq!(order(&m), ["o", "x", "a", "b"]);
        assert_eq!(front(&m), Some(b.as_str()));
        let o = m.state.tabs[0].id.clone();
        m.close(&o);
        assert!(m.grouped());
        m.close(&x);
        assert!(!m.grouped());
        m.reorder(&b, 0);
        assert_eq!(order(&m), ["b", "a"], "one computer: any order again");
    }

    /// Tabs saved in a mixed order (before the groups) come back together, and each slot still names its own saved tab.
    #[test]
    fn a_mixed_saved_order_is_grouped_and_each_slot_keeps_its_tab() {
        let tab = |cwd: &str, machine: Option<&str>| SavedTab {
            chat: false,
            name: Some(format!("n-{cwd}")),
            accounts: Vec::new(),
            cwd: cwd.into(),
            agent: None,
            remote: machine.map(|m| SavedRemote {
                machine: m.into(),
                host_tab: None,
                last_seq: 0,
                open_id: None,
            }),
            session: None,
        };
        let saved = SavedTabs {
            tabs: vec![
                tab("a", None),
                tab("x", Some("mini")),
                tab("b", None),
                tab("y", Some("mini")),
            ],
            active: 2,
            hidden: Vec::new(),
        };
        let mut m = TabModel::boot(&saved, 0);
        assert_eq!(order(&m), ["a", "b", "x", "y"]);
        assert_eq!(m.labels(), ["n-a", "n-b", "n-x", "n-y"]);
        assert_eq!(m.active().map(|t| t.cwd.as_str()), Some("b"));
        for (id, s) in m.slots().iter().zip(&saved.tabs) {
            let t = m.state.tabs.iter().find(|t| &t.id == id).unwrap();
            assert_eq!(t.cwd, s.cwd);
        }
        let r = crate::restore::plan_restore(&saved, &|_| true, &|_| Vec::new());
        let spawn = m.settle(&r);
        assert_eq!(order(&m), ["a", "b", "x", "y"]);
        for s in &spawn {
            let t = m.state.tabs.iter().find(|t| t.id == s.id).unwrap();
            assert_eq!(
                (t.cwd.as_str(), t.remote.is_some()),
                (s.cwd.as_str(), s.remote.is_some())
            );
        }
    }

    #[test]
    fn ctrl_tab_in_order_wraps() {
        let (mut m, a, _b, c) = abc();
        m.step(1, TabSwitch::Order);
        assert_eq!(front(&m), Some(a.as_str()));
        m.step(-1, TabSwitch::Order);
        assert_eq!(front(&m), Some(c.as_str()));
    }

    #[test]
    fn most_recent_walks_a_snapshot_and_commits_on_release() {
        let (mut m, a, b, c) = abc();
        m.pick(&a);
        m.pick(&c);
        m.pick(&b);
        assert_eq!(m.mru(), [b.clone(), c.clone(), a.clone()]);
        m.step(1, TabSwitch::Recent);
        assert_eq!(front(&m), Some(c.as_str()));
        m.step(1, TabSwitch::Recent);
        assert_eq!(front(&m), Some(a.as_str()));
        assert_eq!(m.mru(), [b.clone(), c.clone(), a.clone()]);
        m.commit_walk();
        assert_eq!(m.mru(), [a, b, c]);
    }

    #[test]
    fn a_click_during_a_hold_ends_the_walk() {
        let (mut m, a, b, c) = abc();
        m.pick(&a);
        m.pick(&c);
        m.pick(&b);
        m.step(1, TabSwitch::Recent);
        assert_eq!(front(&m), Some(c.as_str()));
        m.pick(&a);
        assert_eq!(m.mru()[0], a);
        m.commit_walk();
        assert_eq!(m.mru()[0], a);
    }

    #[test]
    fn jump_takes_one_to_nine_and_a_number_past_the_last_is_not_taken() {
        let (mut m, _a, b, _c) = abc();
        assert!(m.jump(2));
        assert_eq!(front(&m), Some(b.as_str()));
        assert!(!m.jump(4));
        assert_eq!(front(&m), Some(b.as_str()));
        assert!(!m.jump(0));
        assert_eq!(front(&m), Some(b.as_str()));
    }

    #[test]
    fn the_cog_toggles_and_goes_back_to_the_tab_used_before() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let _b = m.open_tab(r"C:\b");
        m.pick(&a);
        m.toggle_settings();
        assert_eq!(front(&m), Some("settings"));
        assert_eq!(m.labels().last().map(String::as_str), Some("Settings"));
        m.toggle_settings();
        assert!(!m.state.tabs.iter().any(|t| t.kind == TabKind::Settings));
        assert_eq!(front(&m), Some(a.as_str()));
    }

    #[test]
    fn closing_the_last_tab_leaves_no_front() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        assert!(m.close(&a));
        assert!(m.active().is_none());
        assert!(!m.close("zzz"));
    }

    #[test]
    fn saved_skips_settings_and_keeps_a_resumable_agent() {
        let mut m = TabModel::empty(0);
        m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        m.set_agent(&b, Some(AgentKind::Claude));
        m.toggle_settings();
        assert_eq!(
            m.saved().tabs,
            vec![
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\a".into(),
                    agent: None,
                    remote: None,
                    session: None,
                },
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\b".into(),
                    agent: Some(AgentKind::Claude),
                    remote: None,
                    session: None,
                },
            ]
        );
    }

    /// Rule 1286: a Claude tab's session (an id or `new`) is saved beside its agent; a tab that is not Claude, a bad
    /// value and a closed tab keep none.
    #[test]
    fn saved_keeps_a_claude_tabs_session_only() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        let c = m.open_tab(r"C:\c");
        m.set_agent(&a, Some(AgentKind::Claude));
        m.set_session(&a, Some(SID));
        m.set_agent(&b, Some(AgentKind::Claude));
        m.set_session(&b, Some(crate::restore::SESSION_NEW));
        m.set_agent(&c, Some(AgentKind::Codex));
        m.set_session(&c, Some(SID));
        let sessions: Vec<Option<String>> = m.saved().tabs.into_iter().map(|t| t.session).collect();
        assert_eq!(sessions, vec![Some(SID.into()), Some("new".into()), None]);
        m.set_session(&a, Some("x; rm"));
        assert_eq!(m.session(&a), None);
        m.set_session(&b, None);
        assert_eq!(m.session(&b), None);
        m.set_session(&a, Some(SID));
        assert!(m.close(&a));
        assert_eq!(m.session(&a), None);
    }

    /// Rule 1609: the session of a resume that failed is saved, never `new`, until another one is named, another agent
    /// takes the tab, or the tab closes.
    #[test]
    fn saved_keeps_the_session_a_resume_did_not_find() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        const NEXT: &str = "4f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let saved = |m: &TabModel| {
            let t = m.saved().tabs[0].clone();
            (t.agent, t.session)
        };
        m.keep_session(&a, Some("new"));
        assert_eq!(saved(&m), (None, None), "only a real id is kept");
        m.keep_session(&a, Some(SID));
        let kept = (Some(AgentKind::Claude), Some(SID.to_string()));
        assert_eq!(saved(&m), kept);
        m.set_agent(&a, Some(AgentKind::Claude));
        m.set_session(&a, Some(crate::restore::SESSION_NEW));
        assert_eq!(saved(&m), kept);
        m.set_agent(&a, Some(AgentKind::Codex));
        assert_eq!(saved(&m), (Some(AgentKind::Codex), None));
        m.set_agent(&a, Some(AgentKind::Claude));
        m.set_session(&a, Some(NEXT));
        assert_eq!(saved(&m).1.as_deref(), Some(NEXT));
        assert_eq!(m.kept_session(&a), None);
        m.keep_session(&a, Some(SID));
        let b = m.open_tab(r"C:\b");
        m.set_session(&b, Some(SID));
        assert_eq!(m.kept_session(&a), None, "another tab resumed it");
        m.keep_session(&a, Some(SID));
        assert_eq!(m.kept_session(&a), None, "and is still in it");
        assert!(m.close(&b));
        m.keep_session(&a, Some(SID));
        assert!(m.close(&a));
        assert_eq!(m.kept_session(&a), None);
    }

    /// An agent that left by itself is saved, a hidden session's too, until it is forgotten, an agent is in the tab, the
    /// tab closes, or another tab is in its session.
    #[test]
    fn an_agent_that_left_is_saved_until_something_takes_its_place() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let claude = Some(AgentKind::Claude);
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        let h = m.open_hidden(r"C:\h", "Mac Mini", None, None, 0);
        assert!(m.agent_left(&a, AgentKind::Claude, Some(SID)));
        assert!(m.agent_left(&b, AgentKind::Codex, None));
        assert!(m.agent_left(&h, AgentKind::Claude, Some("new")));
        assert!(!m.has_agent(&a), "only what is saved");
        assert_eq!(m.saved_agent_session(&a), (claude, Some(SID.into())));
        assert_eq!(m.saved().tabs[1].agent, Some(AgentKind::Codex));
        let hid = m.saved().hidden[0].clone();
        assert_eq!((hid.agent, hid.session.as_deref()), (claude, Some("new")));
        m.forget_left(&h);
        assert_eq!(m.saved().hidden[0].agent, None);
        // Another tab takes the session: one conversation is never in two tabs.
        m.set_agent(&b, claude);
        m.set_session(&b, Some(SID));
        assert_eq!(m.saved_agent_session(&a), (None, None));
        assert!(!m.agent_left(&a, AgentKind::Claude, Some(SID)));
        assert_eq!(m.saved_agent_session(&a), (None, None));
        // An agent in the tab, and a closed tab.
        assert!(m.agent_left(&a, AgentKind::Claude, Some("new")));
        m.set_agent(&a, Some(AgentKind::Agy));
        m.set_agent(&a, None);
        assert_eq!(m.saved_agent_session(&a), (None, None));
        assert!(m.agent_left(&a, AgentKind::Agy, None));
        assert!(m.close(&a));
        assert_eq!(m.left(&a), None);
    }

    /// A session whose resume failed in one tab stays that tab's alone, and Codex that left a tab with such a session is
    /// what the tab had.
    #[test]
    fn an_agent_that_left_and_a_kept_session_never_mix() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        m.keep_session(&b, Some(SID));
        assert!(!m.agent_left(&a, AgentKind::Claude, Some(SID)));
        assert_eq!(m.saved_agent_session(&a), (None, None));
        assert!(m.agent_left(&b, AgentKind::Codex, None));
        assert_eq!(m.saved_agent_session(&b), (Some(AgentKind::Codex), None));
        m.forget_left(&b);
        let kept = (Some(AgentKind::Claude), Some(SID.to_string()));
        assert_eq!(m.saved_agent_session(&b), kept);
    }

    #[test]
    fn saved_active_counts_shell_tabs_only() {
        let mut m = TabModel::empty(0);
        let _a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        m.pick(&b);
        m.open_settings();
        m.pick(&b);
        assert_eq!(m.saved().active, 1);
        m.open_settings();
        assert_eq!(front(&m), Some("settings"));
        assert_eq!(m.saved().active, 0);
    }

    #[test]
    fn set_agent_none_forgets_and_closing_forgets() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        m.set_agent(&a, Some(AgentKind::Codex));
        m.set_agent(&a, None);
        assert!(!m.has_agent(&a));
        m.set_agent(&a, Some(AgentKind::Codex));
        m.close(&a);
        assert_eq!(m.agent_kind(&a), None);
    }

    #[test]
    fn boot_draws_placeholders_and_settle_takes_over_in_place() {
        let saved = SavedTabs {
            tabs: vec![
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\a".into(),
                    agent: Some(AgentKind::Claude),
                    remote: None,
                    session: None,
                },
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\b".into(),
                    agent: None,
                    remote: None,
                    session: None,
                },
            ],
            active: 1,
            hidden: Vec::new(),
        };
        let mut m = TabModel::boot(&saved, 0);
        let ids = m.ids();
        assert_eq!(ids.len(), 2);
        assert!(m.state.tabs.iter().all(|t| t.pending.is_some()));
        assert_eq!(front(&m), Some(ids[1].as_str()));
        assert_eq!(m.loading_ids(), HashSet::from([ids[0].clone()]));
        let spawn = m.settle(&Restored {
            tabs: vec![
                RestoredTab {
                    chat: None,
                    accounts: None,
                    cwd: r"C:\a".into(),
                    resume: Some("s1".into()),
                    from: Some(0),
                    remote: None,
                },
                RestoredTab {
                    chat: None,
                    accounts: None,
                    cwd: r"C:\b".into(),
                    resume: None,
                    from: Some(1),
                    remote: None,
                },
            ],
            active: 1,
            hidden: Vec::new(),
        });
        assert_eq!(spawn.len(), 2);
        assert_eq!(spawn[0].id, ids[0]);
        assert_eq!(spawn[0].resume.as_deref(), Some("s1"));
        assert_eq!(spawn[1].id, ids[1]);
        assert!(m.state.tabs.iter().all(|t| t.pending.is_none()));
        assert!(m.loading_ids().is_empty());
        assert!(m.restore_done());
    }

    #[test]
    fn saved_if_restored_is_none_until_the_restore_answered() {
        let saved = SavedTabs {
            tabs: vec![SavedTab {
                chat: false,
                name: None,
                accounts: Vec::new(),
                cwd: r"C:\a".into(),
                agent: None,
                remote: None,
                session: None,
            }],
            active: 0,
            hidden: Vec::new(),
        };
        let mut m = TabModel::boot(&saved, 0);
        assert!(m.saved_if_restored().is_none());
        m.settle(&Restored {
            tabs: vec![RestoredTab {
                chat: None,
                accounts: None,
                cwd: r"C:\a".into(),
                resume: None,
                from: Some(0),
                remote: None,
            }],
            active: 0,
            hidden: Vec::new(),
        });
        assert!(m.saved_if_restored().is_some());
        let mut e = TabModel::empty(0);
        assert!(e.saved_if_restored().is_none());
        e.settle(&Restored::default());
        assert!(e.saved_if_restored().is_some());
    }

    #[test]
    fn new_ids_are_unique() {
        let mut m = TabModel::empty(7);
        let ids: HashSet<String> = (0..1000).map(|_| m.new_id()).collect();
        assert_eq!(ids.len(), 1000);
    }
}

/// Remote sessions PR 3: a remote tab in the model and in what it saves.
#[cfg(test)]
mod remote_tests {
    use super::*;

    /// Rule 288: a remote tab saves its machine, its host tab and the output it read, and the save follows the live
    /// state the link writes. Rule 1390: the agent its host named is saved beside it for the icon (never a session).
    #[test]
    fn a_remote_tab_saves_its_host_tab_and_the_output_read() {
        let mut m = TabModel::empty(1);
        m.open_tab(r"C:\a");
        m.set_agent(&m.state.tabs[0].id.clone(), Some(AgentKind::Claude));
        let live = RemoteLive::new(None, 0, Some("o-1".into()));
        let id = m.open_remote_tab(MachineTag::of_id("mac"), "/Users/max/p", live.clone());
        m.set_agent(&id, Some(AgentKind::Claude));
        assert_eq!(m.remote_of(&id).map(|t| t.id.as_str()), Some("mac"));
        m.set_session(&id, Some(crate::restore::SESSION_NEW));
        let s = m.saved();
        assert_eq!(s.tabs[1].agent, Some(AgentKind::Claude));
        assert_eq!(
            s.tabs[1].session, None,
            "the host owns a remote tab's session"
        );
        assert_eq!(s.tabs[1].remote.as_ref().unwrap().host_tab, None);
        m.set_agent(&id, None);
        assert_eq!(m.saved().tabs[1].agent, None);
        m.set_agent(&id, Some(AgentKind::Claude));
        live.set_host_tab("t9");
        live.set_seq(77);
        let s = m.saved();
        let r = s.tabs[1].remote.as_ref().unwrap();
        assert_eq!((r.host_tab.as_deref(), r.last_seq), (Some("t9"), 77));
        // Rule 1307: the open id is saved with the tab.
        assert_eq!(r.open_id.as_deref(), Some("o-1"));
        assert_eq!(s.tabs[0].agent, Some(AgentKind::Claude));
        assert_eq!(s.active, 1);
        assert!(m.close(&id));
        assert!(m.remote_live(&id).is_none());
    }
}

/// Rule 1302: a hidden session in the model.
#[cfg(test)]
mod hidden_tests {
    use super::*;
    use crate::restore::{RestoredHidden, RestoredTab, parse_tabs, tabs_json};

    const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";

    /// Rule 1307: the window clock starts at 0 each run, so strip ids repeat across restarts (`t0-1`). A hidden
    /// session's id carries a random word of the run: the same place in a new run (a host restart) never gives the id
    /// an opener saved, so its attach hears `no_tab` and it finds its session by its open id instead of following
    /// whatever tab took that place.
    #[test]
    fn a_hidden_sessions_id_is_never_one_an_earlier_run_gave() {
        let mut ids = HashSet::new();
        for _ in 0..20 {
            let mut m = TabModel::empty(0);
            let t = m.open_tab(r"C:\a");
            assert_eq!(t, "t0-1", "strip ids are the clock's");
            let h = m.open_hidden(r"C:\h", "Mac Mini", Some("o-1"), None, 0);
            assert!(h.starts_with('h') && h.len() <= 64, "{h}");
            assert!(ids.insert(h.clone()), "{h} came back in another run");
            let h2 = m.open_hidden(r"C:\h2", "Mac Mini", None, None, 0);
            assert_ne!(h, h2);
            assert!(m.is_hidden(&h) && m.is_hidden(&h2));
        }
    }

    #[test]
    fn a_hidden_session_is_not_in_the_strip_the_walk_or_the_front_pick() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let b = m.open_tab(r"C:\b");
        let h = m.open_hidden(r"C:\h", "Mac Mini", Some("o-1"), Some((90, 30)), 5);
        assert_eq!(
            m.state.active_id.as_deref(),
            Some(b.as_str()),
            "nothing in front moved"
        );
        assert!(m.state.tabs.iter().all(|t| t.id != h), "never in the strip");
        assert!(!m.mru().contains(&h), "never in the used list");
        assert_eq!(m.labels().len(), 2);
        for _ in 0..4 {
            m.step(1, TabSwitch::Order);
            assert_ne!(m.state.active_id.as_deref(), Some(h.as_str()));
            m.step(1, TabSwitch::Recent);
            m.commit_walk();
            assert_ne!(m.state.active_id.as_deref(), Some(h.as_str()));
        }
        assert!(!m.jump(3), "Ctrl+3 has no third tab");
        m.pick(&h);
        assert_ne!(
            m.state.active_id.as_deref(),
            Some(h.as_str()),
            "a pick never fronts it"
        );
        assert!(m.is_hidden(&h) && !m.is_hidden(&a));
        let hd = m.hidden_of(&h).expect("hidden");
        assert_eq!(
            (
                hd.opener.as_str(),
                hd.open_id.as_deref(),
                hd.size,
                hd.since_ms
            ),
            ("Mac Mini", Some("o-1"), Some((90, 30)), 5)
        );
        assert!(m.set_cwd(&h, r"C:\h\sub"));
        assert_eq!(m.hidden()[0].tab.cwd, r"C:\h\sub");
        assert_eq!(m.hidden_labels(), ["sub"]);
        assert!(m.set_hidden_size(&h, 100, 40));
        assert!(
            !m.set_hidden_size(&h, 100, 40),
            "the same size is no change"
        );
        assert!(m.set_hidden_opener(&h, "Mac Studio"));
        assert!(!m.close(&h), "a strip close never takes it");
        m.set_agent(&h, Some(AgentKind::Claude));
        m.set_session(&h, Some(SID));
        assert!(m.close_hidden(&h));
        assert!(m.hidden().is_empty());
        assert_eq!(m.agent_kind(&h), None, "its agent goes with it");
        assert_eq!(m.session(&h), None);
        assert!(!m.close_hidden(&a), "a strip tab is no hidden session");
    }

    /// Rule 1306: opening, renaming and restoring check an opener's name the same way. A name restore would refuse is
    /// kept as "another computer" at open and changes nothing at a rename, so a saved session always comes back hidden
    /// with the name it showed.
    #[test]
    fn an_opener_name_is_checked_the_same_at_open_rename_and_restore() {
        use crate::restore::{MAX_OPENER_NAME, OPENER_UNNAMED};
        let mut m = TabModel::empty(0);
        let long = "m".repeat(MAX_OPENER_NAME + 1);
        let most = "m".repeat(MAX_OPENER_NAME);
        let h = m.open_hidden(r"C:\h", &long, None, None, 0);
        assert_eq!(m.hidden_of(&h).unwrap().opener, OPENER_UNNAMED);
        let h2 = m.open_hidden(r"C:\h2", "Mac\u{7}Mini", None, None, 0);
        assert_eq!(m.hidden_of(&h2).unwrap().opener, OPENER_UNNAMED);
        let h3 = m.open_hidden(r"C:\h3", &most, None, None, 0);
        assert_eq!(m.hidden_of(&h3).unwrap().opener, most);
        assert!(!m.set_hidden_opener(&h3, &long));
        assert!(!m.set_hidden_opener(&h3, "Mac\nMini"));
        assert_eq!(m.hidden_of(&h3).unwrap().opener, most);
        assert!(m.set_hidden_opener(&h, " Mac Studio "));
        assert_eq!(m.hidden_of(&h).unwrap().opener, "Mac Studio");
        // What was kept comes back, all hidden.
        let back = parse_tabs(&tabs_json(&m.saved()));
        assert!(back.tabs.is_empty());
        let names: Vec<&str> = back.hidden.iter().map(|h| h.opener.as_str()).collect();
        assert_eq!(names, ["Mac Studio", OPENER_UNNAMED, most.as_str()]);
    }

    #[test]
    fn closing_the_front_tab_never_fronts_a_hidden_session() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let h = m.open_hidden(r"C:\h", "PC", None, None, 0);
        assert!(m.close(&a));
        assert_eq!(m.state.active_id, None, "no tab left in front");
        assert!(m.is_hidden(&h), "the hidden session goes on");
        m.toggle_settings();
        m.toggle_settings();
        assert_ne!(m.state.active_id.as_deref(), Some(h.as_str()));
    }

    /// Rule 1302: a hidden session is saved after the strip with its opener, open id, size, agent and session; the
    /// front counts strip tabs only; the file reads back hidden; settle restores it hidden with a new id.
    #[test]
    fn a_hidden_session_saves_and_restores_hidden_with_its_opener_and_open_id() {
        let mut m = TabModel::empty(0);
        let a = m.open_tab(r"C:\a");
        let h = m.open_hidden(r"C:\h", "Mac Mini", Some("o-1"), Some((90, 30)), 0);
        m.set_agent(&h, Some(AgentKind::Claude));
        m.set_session(&h, Some(SID));
        m.pick(&a);
        let s = m.saved();
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.active, 0);
        assert_eq!(
            s.hidden,
            vec![SavedHidden {
                cwd: r"C:\h".into(),
                agent: Some(AgentKind::Claude),
                session: Some(SID.into()),
                opener: "Mac Mini".into(),
                open_id: Some("o-1".into()),
                size: Some((90, 30)),
                accounts: Vec::new(),
            }]
        );
        let back = parse_tabs(&tabs_json(&s));
        assert_eq!(back, s, "the file round-trips");
        let mut boot = TabModel::boot(&back, 1);
        assert_eq!(
            boot.state.tabs.len(),
            1,
            "no placeholder for a hidden session"
        );
        let spawn = boot.settle(&Restored {
            tabs: vec![RestoredTab {
                chat: None,
                accounts: None,
                cwd: r"C:\a".into(),
                resume: None,
                from: Some(0),
                remote: None,
            }],
            active: 0,
            hidden: vec![RestoredHidden {
                cwd: r"C:\h".into(),
                resume: Some(SID.into()),
                opener: "Mac Mini".into(),
                open_id: Some("o-1".into()),
                size: Some((90, 30)),
                accounts: None,
            }],
        });
        assert_eq!(spawn.len(), 2);
        let hid = &spawn[1];
        assert!(boot.is_hidden(&hid.id), "restored hidden");
        assert_eq!(hid.resume.as_deref(), Some(SID));
        assert!(boot.state.tabs.iter().all(|t| t.id != hid.id));
        let hd = boot.hidden_of(&hid.id).unwrap();
        assert_eq!(
            (hd.open_id.as_deref(), hd.size),
            (Some("o-1"), Some((90, 30)))
        );
        assert_ne!(hid.id, h, "a new id, as every restored tab");
    }
}
