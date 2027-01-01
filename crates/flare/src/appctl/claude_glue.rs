//! The session rows in the window (rules 1380 to 1382, 1720 to 1723): the tab menu's "Manage session" flyout, the
//! Flare mark's menu, the picks, the busy question in the dialog's turn, and the runner stepped on every drained batch
//! of terminal events and on the timer. The decisions are `crate::claude_sessions`'s; here the facts are read and its
//! acts are typed.

use flare_agent::kinds::DetectedAgent;
use flare_tabs::keymap::ChordId;
use flare_tabs::tabs::TabKind;
use flare_term::handle::{FixedLine, SessionKey};

use super::{AppCtl, BAR_H};
use crate::agent_send::{ChatSend, Typed};
use crate::claude_sessions::{
    Act, Outcome, Pick, Press, Runner, TabFacts, ask_words, box_text, busy_among,
    cancel_continue_row, end_targets, mark_rows, pr_messages_row, tab_rows,
};
use crate::menus_ui::{MenuKind, MenuRowData};

/// Where the Flare mark's menu hangs: under the mark, its left edge 8 px in (rule 1721).
pub(crate) const MARK_MENU_X: f32 = 8.0;

/// The rows Claude's account dialog is looked for in: the whole dialog, with room for rows that wrap in a narrow tab.
const ACCOUNT_DIALOG_ROWS: usize = 24;

/// The busy question on the dialog: the tabs it is about (the idle ones too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClaudeAsk {
    pub(crate) tabs: Vec<String>,
}

impl AppCtl {
    /// Flare itself types in this tab now (rule 1800): a Remote Control job has typed its command, or a
    /// Compact or an End has typed its word. A job that only waits for the turn does not count.
    pub(crate) fn flare_types_in(&self, id: &str) -> bool {
        self.rc_run.typing(id) || self.claude_run.typed(id)
    }

    /// Claude's screen in this local tab shows something an Enter would answer: a question or permission box, a Remote
    /// Control screen (rule 1799), or the account dialog (an old prompt box can still stand above that one, rule 1623);
    /// or Flare itself types there (rule 1800). Read whatever the mark says, a working tab included: dictation and a
    /// plugin's message ask here right before they type (rule 1798). A remote tab has the host's mark here; dictation
    /// reads its mirrored screen too (`dictation_tabs`).
    pub(crate) fn claude_asks_on_screen(&self, id: &str) -> bool {
        if self.hub.is_remote(id) {
            return false;
        }
        self.flare_types_in(id) || self.claude_screen_asks(id)
    }

    /// The part of [`AppCtl::claude_asks_on_screen`] that is on the screen or in the mark, whatever Flare types there.
    pub(super) fn claude_screen_asks(&self, id: &str) -> bool {
        self.hub.question_up(id)
            || self.handle_of(id).is_some_and(|h| {
                flare_agent::remote_control::screen_up(&h.screen_rows())
                    || flare_agent::question::account_mismatch_dialog(
                        &h.screen_tail(ACCOUNT_DIALOG_ROWS),
                    )
                    || flare_agent::question::looks_like_question(&h.question_rows())
            })
    }

    /// [`AppCtl::claude_facts`] with what only a line of Flare's own needs: the whole screen asks nothing, and no
    /// account move has the tab. Read only for such a line, since it reads the screen again. A session another computer
    /// opened here takes only the line after a usage limit; the keys typed on that computer count as typed here.
    pub(super) fn line_facts(&self, id: &str, line: FixedLine) -> TabFacts {
        let mut f = if line == FixedLine::Continue && self.model.is_hidden(id) {
            self.claude_facts_of(id)
        } else {
            self.claude_facts(id)
        };
        if f.claude_here() {
            f.held = self.account_moves.has(id);
            f.asks_nothing = !self.claude_screen_asks(id);
        }
        f
    }

    /// Flare types `line` into the idle Claude of this tab by itself (rule 2's exception for the automatic messages):
    /// true when the job started. Nothing is typed yet then; `Runner::take_lines_done` says what became of it.
    pub(super) fn claude_say(&mut self, tab: &str, line: FixedLine) -> bool {
        // The chat takes it whole: there is nothing to look at and no Enter to wait for.
        let words = line.text();
        if self.is_chat(tab) && words.is_empty() {
            return false;
        }
        if let Some(r) = self.to_chat(tab, ChatSend::Message(&words)) {
            return r.is_ok();
        }
        let f = self.line_facts(tab, line);
        let now = self.now();
        let acts = self.claude_run.say(&f, line, now);
        let started = !acts.is_empty();
        self.claude_acts(acts);
        self.kick();
        started
    }

    /// What the rows know of one tab, read now.
    pub(crate) fn claude_facts(&self, id: &str) -> TabFacts {
        let tab = self.model.state.tabs.iter().find(|t| t.id == id);
        let shell_tab = tab.is_some_and(|t| t.kind == TabKind::Shell);
        let remote = tab.is_some_and(|t| t.remote.is_some()) || self.hub.is_remote(id);
        if !shell_tab || self.model.is_hidden(id) {
            return TabFacts {
                id: id.to_string(),
                shell_tab,
                remote,
                ..TabFacts::default()
            };
        }
        TabFacts {
            shell_tab,
            remote,
            ..self.claude_facts_of(id)
        }
    }

    /// [`AppCtl::claude_facts`] for a tab of this window, a hidden session included (rule 1581: a `remote.compact`
    /// acts on one). A remote tab of this window (a viewer's) has the host's facts instead: [`AppCtl::remote_facts`].
    pub(super) fn claude_facts_of(&self, id: &str) -> TabFacts {
        if self.is_chat(id) {
            return self.chat_facts(id);
        }
        let shell_here = |t: &flare_tabs::tabs::Tab| {
            t.id == id && t.kind == TabKind::Shell && t.remote.is_none()
        };
        let local_tab = self.model.state.tabs.iter().any(shell_here)
            || self.model.hidden().iter().any(|h| shell_here(&h.tab));
        let handle = self.handle_of(id).filter(|h| h.shell_id().is_some());
        let (Some(h), true) = (handle, local_tab && !self.hub.is_remote(id)) else {
            return self.remote_facts(id);
        };
        let here = self.hub.agent_here(id);
        let claude = here && self.hub.agent_kind(id) == Some(DetectedAgent::Claude);
        let armed = self.hub.armed_agent(id).is_some();
        let agent = self.hub.agent_kind(id).filter(|_| here && !claude);
        // Codex or agy: their own reports say work and questions, their measured readers the box (rule 1813).
        let read = agent.and_then(DetectedAgent::resumable);
        // The screen is read for these agents only, and the box only when the agent is not busy (this runs on every
        // drained batch of terminal output while a job waits).
        let working = (claude || read.is_some()) && self.hub.working(id);
        // Looked for first: an old prompt box or question can still be on the screen above it (rule 1623).
        let account_dialog = claude
            && !working
            && flare_agent::question::account_mismatch_dialog(&h.screen_tail(ACCOUNT_DIALOG_ROWS));
        let question = claude
            && !account_dialog
            && (self.hub.question_up(id)
                || (!working && flare_agent::question::looks_like_question(&h.question_rows())));
        let question = question || (read.is_some() && self.hub.question_up(id));
        let busy = working || question;
        // A Remote Control panel has no box: two rules of a reply above it are not one (rule 1800).
        let prompt_box = (claude
            && !busy
            && !account_dialog
            && !flare_agent::remote_control::screen_up(&h.screen_rows()))
        .then(|| {
            flare_agent::question::prompt_text(
                &h.typed_tail(flare_agent::indicator::SCREEN_TAIL_ROWS),
            )
        })
        .flatten()
        .or_else(|| {
            let kind = read.filter(|_| !busy)?;
            box_text(kind, &h.with_emu_quiet(|e| e.prompt_screen()))
        });
        let (looks, look_claude) = self.hub.looks(id);
        // A key counts from the moment it went to the shell, not from the drain that comes with its echo.
        let waiting = h.typed_waiting();
        TabFacts {
            id: id.to_string(),
            local: true,
            polled: self.hub.polled(id),
            claude,
            other_agent: !claude && (here || armed),
            agent,
            shell_tab: true,
            remote: false,
            busy,
            question,
            held: false,
            rc_job: self.rc_run.has_job(id),
            own_line: self.claude_run.line_typed(id),
            prompt_box,
            account_dialog,
            at_prompt: self.hub.at_prompt(id),
            shell: h.shell_id(),
            session: self.hub.last_claude_session(id).map(str::to_string),
            // Looked up by `fork_facts` only: this runs on every drained batch of terminal output.
            fork: None,
            session_now: self.hub.claude_session(id).map(str::to_string),
            typed: self.hub.typed_count(id) + waiting,
            typed_ago: if waiting > 0 {
                Some(0)
            } else {
                self.hub.typed_ago(id)
            },
            prompt_hooks: self.hub.prompt_hooks(id),
            looks,
            look_claude,
            asks_nothing: false,
            prompts: self.hub.prompts_seen(id),
            context: claude.then(|| self.usage.context_of(id)).flatten(),
            remote_compact: false,
            chat: false,
            chat_takes: false,
        }
    }

    /// A chat tab's facts: its marks and its session. Nothing is read from the shell behind it.
    fn chat_facts(&self, id: &str) -> TabFacts {
        let question = self.hub.question_up(id);
        TabFacts {
            id: id.to_string(),
            shell_tab: true,
            chat: true,
            chat_takes: self.chat_port.is_some(),
            agent: self.hub.agent_kind(id),
            busy: question || self.hub.working(id),
            question,
            session_now: self.hub.claude_session(id).map(str::to_string),
            typed: self.hub.typed_count(id),
            prompt_hooks: self.hub.prompt_hooks(id),
            context: self.usage.context_of(id),
            ..TabFacts::default()
        }
    }

    /// A remote tab's facts as its host said them (rule 1581): only what the Compact row needs. `remote_compact` is set
    /// for a tab whose host runs Claude there and answers `remote.compact`; every other tab gets none.
    fn remote_facts(&self, id: &str) -> TabFacts {
        let blank = TabFacts {
            id: id.to_string(),
            ..TabFacts::default()
        };
        let Some(context) = self.remote_compact.get(id) else {
            return blank;
        };
        let remote = self
            .model
            .state
            .tabs
            .iter()
            .any(|t| t.id == id && t.remote.is_some());
        let claude = self.hub.remote_agent(id) == Some(DetectedAgent::Claude);
        if !remote || !claude {
            return blank;
        }
        TabFacts {
            remote_compact: true,
            busy: self.hub.working(id) || self.hub.question_up(id),
            context: *context,
            ..blank
        }
    }

    /// Every tab's facts, in strip order.
    pub(crate) fn claude_all_facts(&self) -> Vec<TabFacts> {
        self.model
            .state
            .tabs
            .iter()
            .map(|t| self.claude_facts(&t.id))
            .collect()
    }

    /// [`AppCtl::claude_facts`] with the session "Fork session" copies: the last session its hooks or its resume named;
    /// after /clear or /resume that is the old one until the next prompt. Never the session of a Claude that left the
    /// tab. None on a removed account whose folder is gone (rule 1602): the new tab would run under another account,
    /// which cannot read that conversation.
    fn fork_facts(&self, tab: &str) -> TabFacts {
        let gone = || {
            self.accounts
                .as_ref()
                .is_some_and(|h| h.borrow().claude_gone(&self.tab_claude_account(tab)))
        };
        let fork = self
            .hub
            .claude_session(tab)
            .filter(|s| flare_agent::signal::is_session_id(s) && !gone())
            .map(str::to_string);
        TabFacts {
            fork,
            ..self.claude_facts(tab)
        }
    }

    /// "Fork session": a new tab in front, in the folder the session started in (where Claude keeps its conversation),
    /// in the first tab's own kind of shell and under its own accounts, whose Claude starts as a copy of the session.
    /// An account that was removed gives way to the account in use, as in a restored tab (rule 1609).
    /// Nothing is typed in the first tab. Read again now: Claude may have left, or changed its session, since the menu
    /// opened.
    fn fork_tab(&mut self, tab: &str) {
        let facts = self.fork_facts(tab);
        if !facts.can_fork() {
            return;
        }
        let (Some(session), Some(shell)) = (facts.fork, facts.shell) else {
            return;
        };
        let start = self.hub.agent_start_folder(tab).map(str::to_string);
        let own = |t: &&flare_tabs::tabs::Tab| t.id == tab;
        let Some(cwd) = start.or_else(|| {
            self.model
                .state
                .tabs
                .iter()
                .find(own)
                .map(|t| t.cwd.clone())
        }) else {
            return;
        };
        let picks = crate::accounts::picks_of_env(&self.deps.host.tab_env_of(tab));
        let env = self.restored_account_env(&picks);
        let id = self.model.open_tab(&cwd);
        self.deps.host.spawn_fork(&id, &cwd, &session, env, &shell);
        self.note_new_claude(&id, &cwd);
        self.refresh();
        self.focus_terminal();
    }

    /// The "Manage session" row and its flyout for `tab`'s menu (rule 1720).
    pub(super) fn claude_menu_rows(&self, tab: &str, rows: &mut Vec<(MenuRowData, String)>) {
        let this = self.fork_facts(tab);
        let queued = self.claude_run.compact_queued(tab);
        let rc = self.rc_sessions(std::slice::from_ref(&this));
        let head = rows.len();
        rows.extend(tab_rows(Some(&this), queued, rc.first(), head));
        // Not in WSL: a Claude there is never told.
        if (this.claude_here() || this.claude_chat_takes())
            && self.tab_runs_here(tab)
            && flare_settings::agent_prefs::pr_tell_on(&self.prefs)
        {
            rows.push(pr_messages_row(!self.auto_msg.pulls.muted(tab), head));
        }
        if let Some(hint) = self.auto_continue_hint(tab) {
            rows.push(cancel_continue_row(&hint, head));
        }
    }

    /// The Flare mark was clicked (rule 1721): its menu opens under the mark, or closes when it is up.
    pub(crate) fn mark_clicked(&mut self) {
        if self
            .menu
            .as_ref()
            .is_some_and(|m| matches!(m.kind, MenuKind::Sessions))
        {
            self.close_menu();
            return;
        }
        let rows = self.mark_menu_rows();
        self.show_menu(MenuKind::Sessions, rows, MARK_MENU_X, BAR_H);
    }

    /// The Flare mark's rows as they are now (rule 1721), which the Mac's Sessions menu shows too (rule 1972).
    pub(crate) fn mark_menu_rows(&self) -> Vec<(MenuRowData, String)> {
        let all = self.claude_all_facts();
        mark_rows(
            &all,
            &self.claude_run.queued_compacts(),
            &self.rc_sessions(&all),
            self.key_label_of(ChordId::SearchSessions),
            self.key_label_of(ChordId::Settings),
        )
    }

    /// A pick in the Mac's Sessions menu (rule 1972): a mark row's path, run as the mark's own pick. Its Remote Control
    /// "All sessions" reaches every session listed now, as the menu closed when it was picked.
    #[cfg(target_os = "macos")]
    pub fn mac_session_picked(&mut self, path: &str) {
        if let Some(pick) = Pick::of_path(path) {
            self.session_pick("", pick);
            return;
        }
        let all = self.claude_all_facts();
        let ids = crate::claude_sessions::rc_listed(&all);
        self.rc_picked(path, ids);
    }

    /// A pick in a tab's menu or the mark's menu that is a session row: handled (true). `tab` is "" for the mark's.
    pub(super) fn claude_menu_picked(&mut self, tab: &str, path: &str) -> bool {
        let Some(pick) = Pick::of_path(path) else {
            return false;
        };
        self.session_pick(tab, pick);
        true
    }

    /// Runs a session pick: from a menu row, or (macOS, rule 1723) from the menu bar's Sessions menu, `tab` "".
    pub fn session_pick(&mut self, tab: &str, pick: Pick) {
        let all = self.claude_all_facts();
        match pick {
            Pick::CompactTab => {
                let one: Vec<TabFacts> = all.into_iter().filter(|t| t.id == tab).collect();
                // A remote tab asks its host (rule 1581), which runs its own runner: nothing is typed from this end,
                // and nothing while the host says Claude works or asks.
                if let Some(r) = one.iter().find(|t| t.remote_compact) {
                    if !r.busy {
                        self.remote_compact_ask(tab);
                    }
                } else {
                    self.claude_compact(&one);
                }
            }
            Pick::CancelCompact => {
                self.claude_run.cancel_compact(tab);
                self.claude_note_done();
            }
            Pick::CancelContinue => {
                self.auto_msg.limits.cancel(tab);
                self.auto_msg_step();
            }
            Pick::PrMessages => {
                self.auto_msg.pulls.flip_mute(tab);
                self.auto_msg_step();
            }
            Pick::EndTab => {
                let ids: Vec<String> = all
                    .iter()
                    .filter(|t| t.id == tab && (t.can_end() || t.chat))
                    .map(|t| t.id.clone())
                    .collect();
                self.claude_end(ids);
            }
            Pick::StartTab => {
                // Never "claude" typed behind a chat: that would be a second writer of its session.
                if self.to_chat_said(tab, ChatSend::Start).is_none() {
                    let one: Vec<TabFacts> = all.into_iter().filter(|t| t.id == tab).collect();
                    let acts = Runner::start(&one);
                    self.claude_acts(acts);
                }
            }
            Pick::ForkTab => self.fork_tab(tab),
            Pick::CompactAll => {
                let takers: Vec<TabFacts> = all
                    .into_iter()
                    .filter(|t| !t.chat || t.chat_takes)
                    .collect();
                self.claude_compact(&takers);
            }
            Pick::EndAll => self.claude_end(end_targets(&all)),
            Pick::StartAll => {
                let acts = Runner::start(&all);
                self.claude_acts(acts);
            }
            Pick::Search => self.open_session_search(),
            Pick::Settings => {
                // Opens Settings, or brings it in front; never closes it.
                let front = self.model.state.active_id.as_deref();
                let in_front = self
                    .model
                    .state
                    .tabs
                    .iter()
                    .any(|t| Some(t.id.as_str()) == front && t.kind == TabKind::Settings);
                if !in_front {
                    self.toggle_settings();
                }
            }
        }
        self.refresh();
    }

    /// Compacts `tabs` (rule 1722): at once where the agent is idle, queued after the turn where it works.
    fn claude_compact(&mut self, tabs: &[TabFacts]) {
        for t in tabs.iter().filter(|t| t.chat) {
            self.to_chat_said(&t.id, ChatSend::Compact);
        }
        let now = self.now();
        let acts = self.claude_run.compact(tabs, now);
        self.claude_acts(acts);
        self.claude_note_done();
        self.kick();
    }

    /// Ends `ids`: at once when none is busy, else after the busy question (rule 1382). Nothing for no
    /// tab, and nothing while another question has the dialog.
    fn claude_end(&mut self, mut ids: Vec<String>) {
        if self.chat_port.is_none() {
            // No question first about a chat that will not end.
            ids.retain(|id| {
                self.to_chat_said(id, ChatSend::End { now: false })
                    .is_none()
            });
        }
        if ids.is_empty() {
            return;
        }
        let facts: Vec<TabFacts> = ids.iter().map(|id| self.claude_facts(id)).collect();
        if busy_among(&ids, &facts).is_empty() {
            // The person ends Claude here: an account move of these tabs never starts it again (rule 1545).
            self.account_moves.cancel(&ids);
            self.claude_run_end(&ids, false);
            return;
        }
        if self.ask.is_some()
            || self.claude_ask.is_some()
            || self.downloads.current().is_some()
            || self.app_asks.current().is_some()
        {
            return;
        }
        self.claude_ask = Some(ClaudeAsk { tabs: ids });
        self.show_claude_ask();
    }

    /// A remote tab's Compact (rule 1581): its link asks the host, between its polls. The host's word is only logged;
    /// its next status says the new context.
    fn remote_compact_ask(&mut self, tab: &str) {
        let Some(live) = self.model.remote_live(tab) else {
            return;
        };
        let id = tab.to_string();
        live.send_errand(flare_term::remote_pty::Errand::Compact {
            done: Box::new(move |r| {
                let word = match r {
                    Ok(w) => w,
                    Err(_) => "failed".to_string(),
                };
                crate::diag_ctl::crumb(
                    "claude-session-compact",
                    &[
                        ("tab", serde_json::Value::from(id)),
                        ("outcome", serde_json::Value::from(format!("remote-{word}"))),
                    ],
                );
            }),
        });
        self.kick();
    }

    /// `remote.compact` on this host (rule 1581): the hidden session `tab` is compacted by this window's runner, with
    /// the same rules as a tab's own menu. `ok` once "/compact" is typed, `not_claude` when Claude is not there, `busy`
    /// for anything else (a turn, a question, a draft, no prompt box, an End under way).
    pub(crate) fn claude_compact_hidden(&mut self, tab: &str) -> &'static str {
        let facts = self.claude_facts_of(tab);
        if !facts.claude_here() {
            return "not_claude";
        }
        let now = self.now();
        let acts = self.claude_run.compact(std::slice::from_ref(&facts), now);
        let typed = !acts.is_empty();
        // The host never queues a remote compact (rule 1581): one that would wait for the turn, a draft or the box is
        // taken back at once and answered `busy`, with nothing typed.
        if !typed && self.claude_run.compact_queued(tab) {
            self.claude_run.cancel_compact(tab);
        }
        self.claude_acts(acts);
        self.claude_note_done();
        self.kick();
        if typed { "ok" } else { "busy" }
    }

    pub(super) fn claude_run_end(&mut self, ids: &[String], interrupt: bool) {
        // One job a tab (rule 1524): a Remote Control job that waits goes first, with no key; a tab whose job is typing
        // is left out of the End.
        let mut ids = self.rc_cancel(ids);
        ids.retain(|id| {
            self.to_chat_said(id, ChatSend::End { now: interrupt })
                .is_none()
        });
        let facts: Vec<TabFacts> = ids.iter().map(|id| self.claude_facts(id)).collect();
        let now = self.now();
        let acts = self.claude_run.end(&facts, interrupt, now);
        self.claude_acts(acts);
        self.claude_note_done();
        self.kick();
    }

    /// The busy question (rule 1382): "N sessions are working", Cancel, Wait (the default), End now.
    fn show_claude_ask(&mut self) {
        let Some(a) = self.claude_ask.clone() else {
            return;
        };
        let facts: Vec<TabFacts> = a.tabs.iter().map(|id| self.claude_facts(id)).collect();
        let busy = busy_among(&a.tabs, &facts).len().max(1);
        let w = ask_words(busy);
        let Some(app) = self.app() else { return };
        self.clear_tip();
        self.close_menu_quietly();
        app.set_dialog_title(w.title.as_str().into());
        app.set_dialog_body(slint::StyledText::from_plain_text(w.body));
        app.set_dialog_primary(w.primary.into());
        app.set_dialog_alt_label(w.alt.into());
        app.set_dialog_danger(false);
        app.set_dialog_default_cancel(false);
        app.set_dialog_by_key(false);
        app.set_dialog_question(app.get_dialog_question().wrapping_add(1));
        self.web.release_focus(crate::window::hwnd_of(&app));
        app.set_dialog_open(true);
        self.refresh();
    }

    /// The busy question is on the dialog.
    pub(super) fn claude_ask_up(&self) -> bool {
        self.claude_ask.is_some()
    }

    /// The person answered the busy question: None is Cancel (nothing happens, the idle tabs included), `Some(false)`
    /// is Wait, `Some(true)` is End now (Escape first). A question waiting behind it is asked next.
    pub(super) fn answer_claude_ask(&mut self, choice: Option<bool>) {
        let Some(a) = self.claude_ask.take() else {
            return;
        };
        if let Some(app) = self.app() {
            app.set_dialog_alt_label("".into());
            app.set_dialog_open(false);
        }
        if let Some(interrupt) = choice {
            self.account_moves.cancel(&a.tabs);
            self.claude_run_end(&a.tabs, interrupt);
        }
        self.show_download_ask();
        self.refresh();
        self.focus_terminal();
    }

    /// A close question took the dialog: the busy question goes, as a Cancel.
    pub(super) fn drop_claude_ask(&mut self) {
        if self.claude_ask.take().is_some()
            && let Some(app) = self.app()
        {
            app.set_dialog_alt_label("".into());
        }
    }

    /// Moves the ends on with the tabs as they are now.
    pub(super) fn claude_step(&mut self) {
        // A sign-in tab whose sign-in ended has its account read (rule 1587).
        self.sign_in_step();
        // Open tabs on their way to another account (rule 1544) are handed to the runner once at rest.
        self.account_moves_step();
        // The live login's watch and switching by itself (rules 1665 and 1666).
        self.live_step();
        // The automatic messages, after the account switch: it goes first.
        self.auto_msg_step();
        if !self.claude_run.active() {
            return;
        }
        let now = self.now();
        let mut run = std::mem::take(&mut self.claude_run);
        // A hidden session's Compact (rule 1581) is stepped with its own facts; every other job with a strip tab's.
        let compacting = run.compact_tabs();
        let lines: Vec<(String, FixedLine)> = run
            .line_tabs()
            .into_iter()
            .filter_map(|id| Some((id.clone(), run.line_of(&id)?)))
            .collect();
        let acts = run.step(now, &|id| {
            Some(
                if let Some((_, line)) = lines.iter().find(|(l, _)| l == id) {
                    self.line_facts(id, *line)
                } else if compacting.iter().any(|c| c == id) {
                    self.claude_facts_of(id)
                } else {
                    self.claude_facts(id)
                },
            )
        });
        self.claude_run = run;
        self.claude_acts(acts);
        self.claude_note_done();
        // A step on the terminal's drain can set a deadline (the Enter after "/exit"): the timer must run for it.
        self.kick();
    }

    /// When the runner is due on its own.
    pub(super) fn claude_next_due(&self) -> Option<u64> {
        self.claude_run.next_due(self.now())
    }

    /// The tabs the runner let go are written to the log (a kept or given-up tab is the person's to look at).
    pub(super) fn claude_note_done(&mut self) {
        let lines = self.claude_run.take_lines_done();
        self.auto_lines_done(lines);
        let ends = self.claude_run.take_done().into_iter();
        let compacts = self.claude_run.take_compacts_done();
        for (tab, why) in &compacts {
            // Sent: the kept percent is from before the compact; the row shows none until the next report.
            if *why == Outcome::Sent {
                self.set_context(tab, crate::usage_feed::ContextNews::Forget);
            }
        }
        let all = ends
            .map(|d| ("claude-session-end", d))
            .chain(compacts.into_iter().map(|d| ("claude-session-compact", d)));
        for (name, (tab, why)) in all {
            // A tab moving to another account starts again under it once its Claude has ended (rule 1544).
            if name == "claude-session-end" {
                self.account_move_ended(&tab, &why);
            }
            crate::diag_ctl::crumb(
                name,
                &[
                    ("tab", serde_json::Value::from(tab)),
                    ("outcome", serde_json::Value::from(why.word())),
                ],
            );
        }
    }

    /// Carries out the runner's acts: each key typed through the session intent, never as free text.
    fn claude_acts(&mut self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Press { tab, key } => {
                    let key = match key {
                        Press::Exit => SessionKey::Exit,
                        Press::Compact => SessionKey::Compact,
                        Press::AccountExit => SessionKey::AccountExit,
                        Press::Enter => SessionKey::Enter,
                        Press::Interrupt => SessionKey::Interrupt,
                        Press::Line(l) => SessionKey::Line(l),
                    };
                    let _ = self.send_to_agent(&tab, None, Typed::Session(key));
                }
                Act::Start { tab, shell, resume } => {
                    let key = SessionKey::Start {
                        shell: &shell,
                        resume: resume.as_deref(),
                        switch: self.deps.host.account_switch(),
                    };
                    let _ = self.send_to_agent(&tab, None, Typed::Session(key));
                }
                Act::LookSoon => self.hub.look_soon(),
                Act::Look { tab } => self.hub.ask_look(&tab),
            }
        }
    }

    /// The tabs the runner is at work on (the tests read it).
    #[cfg(test)]
    pub(crate) fn claude_running(&self) -> Vec<String> {
        self.claude_run.tabs()
    }
}
