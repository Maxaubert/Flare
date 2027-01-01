//! The chats in the window (`crate::chat_ctl`): what the page says goes to its chat, what a chat says goes to the page, and
//! the tab, its marks and the settings follow. Nothing here waits, and nothing of a chat reaches the shell behind it.
//!
//! The chats have a cell of their own. It is borrowed for one call at a time: what a chat wants done ([`Act`]) is done after
//! that, since it may come back to the chats (a tab that changes is drawn again, and that fills the page).
//!
//! With the `chat` feature off nothing here does anything.

#[cfg(any(test, feature = "chat"))]
pub use on::Chats;

#[cfg(not(any(test, feature = "chat")))]
mod off {
    use std::time::Duration;

    use flare_shells::first::FirstStart;

    use crate::appctl::AppCtl;

    impl AppCtl {
        pub(in crate::appctl) fn open_claude_chat(
            &mut self,
            _dir: &str,
            _first: &FirstStart,
            _front: bool,
        ) -> Option<String> {
            None
        }
        pub(in crate::appctl) fn chats_here(&self) -> bool {
            false
        }
        pub(in crate::appctl) fn new_tabs_are_chats(&self) -> bool {
            false
        }
        pub(in crate::appctl) fn chat_look(&mut self) {}
        pub(in crate::appctl) fn chat_limits(&mut self) {}
        pub(in crate::appctl) fn chat_accounts_switch(&mut self) {}
        pub(in crate::appctl) fn chat_accounts_step(&mut self) {}
        pub(in crate::appctl) fn chats_close(&self) {}
        pub(in crate::appctl) fn chats_gone(&self, _max: Duration) {}
    }
}

#[cfg(any(test, feature = "chat"))]
mod on {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use flare_agent::indicator::ChatMark;
    use flare_agent::kinds::AgentKind;
    use flare_chat::Mode;
    use flare_chat::page::{Req, Theme, document, parse};
    use flare_settings::chat_prefs::{
        NewTabIn, chat_mode, folder_trusted, keep_chat_mode, new_tab_opens_in, trust_folder,
    };
    use flare_shells::first::FirstStart;
    use flare_tabs::restore::ChatTab;
    use flare_theme::fonts::base_font_px;
    use serde_json::json;
    use slint::Global;

    use crate::agent_send::CHAT_CANNOT;
    use crate::appctl::{AppCtl, UiMsg, holds_window_close};
    use crate::chat_ctl::{
        Act, ChatMsg, ChatMsgBox, Desk, LIMIT, Outside, Parts, Port, PortDo, back_message,
        back_words,
    };
    use crate::usage_feed::{AboutNews, ContextNews, WordNews};

    /// What came for the page is sent this long after the first of it, all at once.
    const NEWS_MS: u64 = 30;
    const NEWS_TIMER: &str = "chat.news";
    const QUIET_TIMER: &str = "chat.quiet";
    /// How often it is looked if a tab's shell runs by now, while a chat waits for it.
    const SHELL_MS: u64 = 100;
    const SHELL_TIMER: &str = "chat.shell";
    /// How long the page's answers wait for a click once its chat comes back in front, as the page itself waits with a new
    /// question.
    const BACK_HOLD_MS: u64 = 600;
    /// The text size that the page is drawn for.
    const PAGE_PX: f32 = 14.0;

    /// The window's chats, once they are switched on ([`AppCtl::set_chats`]).
    pub struct Chats {
        desk: Rc<RefCell<Desk>>,
        /// The window has a place for a chat's page. A Mac's has none yet.
        drawn: bool,
        /// The page hears what changed in a moment.
        news: bool,
        /// When the quiet processes are looked at next.
        quiet_at: Option<u64>,
        /// How the page looks, as it was told last.
        theme: Option<Theme>,
        /// The page's document is set.
        doc: bool,
        /// The chat that was in front at the last look.
        front: Option<String>,
        /// A chat's mark moved: the rest of the window follows once the chats' acts are done.
        told: bool,
        /// The chats that are to go on under the Claude account in use.
        moves: HashSet<String>,
    }

    impl Chats {
        #[cfg(test)]
        pub fn desk(&self) -> Rc<RefCell<Desk>> {
            Rc::clone(&self.desk)
        }

        /// As in a Mac's window: the chats are on, and no page can be drawn.
        #[cfg(test)]
        pub fn draw_none(&mut self) {
            self.drawn = false;
        }
    }

    fn colour(c: slint::Color) -> String {
        let (r, g, b, a) = (c.red(), c.green(), c.blue(), c.alpha());
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }

    impl AppCtl {
        /// From here on a chat tab is a real chat. `out`: where its agent is found and how it starts.
        pub(crate) fn set_chats(&mut self, out: Outside) {
            let desk = Rc::new(RefCell::new(Desk::new(out, Arc::clone(&self.deps.post))));
            self.chat_port = Some(Rc::new(Port {
                desk: Rc::clone(&desk),
                post: Arc::clone(&self.deps.post),
            }));
            let post = Arc::clone(&self.deps.post);
            self.web.set_chat_hear(Rc::new(move |json: &str| {
                post(UiMsg::Chat(ChatMsgBox(ChatMsg::Page(json.to_string()))));
            }));
            self.chats = Some(Chats {
                desk,
                drawn: !cfg!(target_os = "macos"),
                news: false,
                quiet_at: None,
                theme: None,
                doc: false,
                front: None,
                told: false,
                moves: HashSet::new(),
            });
        }

        fn desk(&self) -> Option<Rc<RefCell<Desk>>> {
            self.chats.as_ref().map(|c| Rc::clone(&c.desk))
        }

        /// The chat of `tab` is there. False: that tab is no chat.
        fn chat_open(&self, desk: &RefCell<Desk>, tab: &str) -> bool {
            let Some(chat) = self.model.chat_of(tab) else {
                return false;
            };
            if !desk.borrow().has(tab) {
                let all = &self.model.state.tabs;
                let folder = all.iter().find(|t| t.id == tab).map(|t| t.cwd.clone());
                let folder = folder.unwrap_or_default();
                let session = chat.session.clone();
                let mode = session.as_deref().and_then(|s| chat_mode(&self.prefs, s));
                let mut d = desk.borrow_mut();
                d.open(tab, chat.agent, session, &folder);
                if let Some(m) = mode {
                    d.mode_was(tab, Mode::from_name(&m));
                }
                d.reads_past(tab, self.chat_claude_dirs(tab));
            }
            true
        }

        /// Where Claude may keep the session of `tab`: in the folder of the tab's own account, or in the usual one.
        fn chat_claude_dirs(&self, tab: &str) -> Vec<PathBuf> {
            let env = self.deps.host.tab_env_of(tab);
            let is = |(k, _): &(String, String)| k == crate::accounts::CLAUDE_VAR;
            let own = env.into_iter().find(is).map(|(_, v)| PathBuf::from(v));
            let own = own.filter(|d| d.is_absolute());
            own.into_iter().chain(self.convo.claude_dir()).collect()
        }

        // ---- a new one ----------------------------------------------------------------------------------------------

        /// A new Claude as a chat, when new tabs of this window are chats. None: it is to be a terminal. One
        /// that is steered from elsewhere is always that: no chat can do it.
        pub(in crate::appctl) fn open_claude_chat(
            &mut self,
            dir: &str,
            first: &FirstStart,
            front: bool,
        ) -> Option<String> {
            let desk = self.desk()?;
            if !self.new_tabs_are_chats() || first.remote_control() {
                return None;
            }
            let before = self.model.state.active_id.clone();
            let id = self.model.open_tab(dir);
            if !front && let Some(b) = before {
                self.model.pick(&b);
            }
            self.deps.host.spawn(&id, dir, None);
            self.note_spawn(&id, dir, false);
            self.hub.on_spawned(&id, dir, None);
            self.set_tab_chat(
                &id,
                Some(ChatTab {
                    agent: AgentKind::Claude,
                    session: None,
                }),
            );
            if let Some(words) = first.message()
                && self.chat_open(&desk, &id)
            {
                self.hub.on_chat_message(&id, false);
                let now = self.now();
                desk.borrow_mut().say(&id, words, now);
                self.chat_acts(&desk);
            }
            self.refresh();
            Some(id)
        }

        // ---- what comes in --------------------------------------------------------------------------------------------

        pub(in crate::appctl) fn on_chat_msg(&mut self, m: ChatMsg) {
            let Some(desk) = self.desk() else { return };
            let now = self.now();
            match m {
                ChatMsg::Page(json) => {
                    if let Some((tab, req)) = parse(&json) {
                        self.chat_req(&desk, &tab, req);
                    }
                }
                ChatMsg::Port(tab, what) => {
                    if !self.chat_open(&desk, &tab) {
                        return;
                    }
                    if matches!(what, PortDo::Message(_)) {
                        self.hub.on_chat_message(&tab, false);
                    }
                    desk.borrow_mut().port(&tab, &what, now);
                }
                ChatMsg::Looked(tab, n, look) => desk.borrow_mut().looked(&tab, n, look, now),
                ChatMsg::Started(tab, n, ok) => desk.borrow_mut().started(&tab, n, ok, now),
                ChatMsg::Event(tab, n, e) => desk.borrow_mut().event(&tab, n, e, now),
                ChatMsg::Listed(tab, n, list) => desk.borrow_mut().listed(&tab, n, list),
                ChatMsg::Past(tab, n, past) => desk.borrow_mut().past(&tab, n, past),
                ChatMsg::News => self.chat_news(&desk),
                ChatMsg::Quiet => {
                    if let Some(c) = &mut self.chats {
                        c.quiet_at = None;
                    }
                    desk.borrow_mut().quiet(now);
                }
                ChatMsg::Shell => {
                    let waits = desk.borrow().waiting();
                    waits.iter().for_each(|tab| self.chat_shell(&desk, tab));
                    let lists = desk.borrow().lists_waiting();
                    lists.iter().for_each(|tab| self.chat_list(&desk, tab));
                }
            }
            self.chat_acts(&desk);
            // One that was to end for another account may be gone by now.
            self.chat_accounts_step();
            self.chat_arm(&desk);
        }

        /// What the person did in the page, on the chat that the message names.
        fn chat_req(&mut self, desk: &RefCell<Desk>, tab: &str, req: Req) {
            let front = self.chat_front().as_deref() == Some(tab);
            if (req.for_window() && !front) || !self.chat_open(desk, tab) {
                return;
            }
            let now = self.now();
            match req {
                Req::Say { text, .. } => {
                    desk.borrow_mut().draft_is(tab, String::new());
                    if !text.trim().is_empty() {
                        self.hub.on_chat_message(tab, true);
                        desk.borrow_mut().say(tab, &text, now);
                    }
                }
                Req::Stop => desk.borrow_mut().stop(tab, now),
                Req::Reply(id, how) => desk.borrow_mut().reply(tab, &id, &how, now),
                Req::Draft(text) => desk.borrow_mut().draft_is(tab, text),
                Req::Commands => desk.borrow_mut().commands(tab),
                Req::Model(id) => desk.borrow_mut().pick_model(tab, &id),
                Req::Mode(id) => desk.borrow_mut().pick_mode(tab, &id, now),
                Req::Older => {
                    let older = desk.borrow_mut().older(tab);
                    if let Some(m) = older {
                        self.web.chat_post(&m.to_string());
                    }
                }
                Req::Link(url) => self.open_web_link(tab, &url),
                Req::Copy(text) => {
                    (self.deps.clipboard)(&text);
                    let done = json!({"t": "copied", "chat": tab, "ok": true});
                    self.web.chat_post(&done.to_string());
                }
                Req::Changes => {
                    self.open_convo_panel(tab, flare_surfaces::PanelKind::Changes);
                }
                // Pictures, files and file links are a later part (the plan's 13).
                Req::PickFiles | Req::Paste | Req::Open { .. } => self.ask_note(CHAT_CANNOT),
                // The view fills a page that is new by itself. The others are for controls that the page has only when the
                // chat offers them, and the app's shortcuts reach the window by themselves.
                Req::Ready | Req::DropFile(_) | Req::Side(_) | Req::Key { .. } => {}
            }
        }

        // ---- what goes out --------------------------------------------------------------------------------------------

        /// Does what the chats want done.
        fn chat_acts(&mut self, desk: &RefCell<Desk>) {
            loop {
                let acts = desk.borrow_mut().acts();
                if acts.is_empty() {
                    let told = |c: &mut Chats| std::mem::take(&mut c.told);
                    if !self.chats.as_mut().is_some_and(told) {
                        return;
                    }
                    self.chat_told();
                    continue;
                }
                for a in acts {
                    self.chat_act(desk, a);
                }
            }
        }

        fn chat_act(&mut self, desk: &RefCell<Desk>, a: Act) {
            match a {
                Act::Shell(tab) => self.chat_shell(desk, &tab),
                Act::List(tab) => self.chat_list(desk, &tab),
                Act::Save(tab, session) => {
                    if let Some(chat) = self.model.chat_of(&tab) {
                        let agent = chat.agent;
                        self.set_tab_chat(&tab, Some(ChatTab { agent, session }));
                    }
                }
                Act::Mode(session, mode) => keep_chat_mode(&self.prefs, &session, mode.name()),
                Act::Trust(folder) => trust_folder(&self.prefs, &folder),
                Act::Touch(tab) => self.chat_touch(desk, &tab),
                Act::Insert(tab, words) => {
                    self.web.chat_insert(&tab, &words);
                    self.chat_settle();
                }
                Act::Words(tab, words) => {
                    if self.chat_front().as_deref() == Some(&tab) || self.chat_shows(desk, &tab) {
                        self.web.chat_insert(&tab, &words);
                    } else {
                        desk.borrow_mut().draft_more(&tab, &words);
                    }
                }
                Act::Past(tab) => {
                    if self.chat_shows(desk, &tab) {
                        // The page hears of all else first: these are numbered from there.
                        self.chat_news(desk);
                        let came = desk.borrow_mut().came(&tab);
                        if let Some(m) = came {
                            self.web.chat_post(&m.to_string());
                        }
                    }
                }
                Act::Back(tab, all) => {
                    if self.chat_shows(desk, &tab) {
                        // The page marks them first.
                        self.chat_news(desk);
                        if let Some(m) = back_message(&tab, &all) {
                            self.web.chat_post(&m.to_string());
                        }
                    } else {
                        desk.borrow_mut().draft_more(&tab, &back_words(&all));
                    }
                }
            }
        }

        /// The page draws this chat now. Also behind a terminal tab: nothing fills the page anew when its tab comes back, so
        /// it hears all there too.
        fn chat_shows(&self, desk: &RefCell<Desk>, tab: &str) -> bool {
            self.web.chat_draws(tab) && desk.borrow().page.chat() == tab
        }

        /// The chat of `front` may have come back in front in a page that drew it all the time. A question that came
        /// meanwhile is new to the person: a click that was meant for something else is no answer.
        pub(in crate::appctl) fn chat_came(&mut self, front: Option<&str>) {
            let Some(c) = &mut self.chats else { return };
            if c.front.as_deref() == front {
                return;
            }
            c.front = front.map(str::to_string);
            if let Some(tab) = front.filter(|t| self.web.chat_draws(t)) {
                let hold = json!({"t": "hold", "chat": tab, "ms": BACK_HOLD_MS});
                self.web.chat_post(&hold.to_string());
            }
        }

        /// The tab's mark, its question's words, its context and its model are what the chat says.
        fn chat_tells(&mut self, desk: &RefCell<Desk>, tab: &str) {
            let (says, context, model) = {
                let mut d = desk.borrow_mut();
                let says = d.says(tab);
                (says, d.context(tab), d.model_name(tab))
            };
            if let Some((mark, ask)) = says {
                let limit = matches!(&mark, ChatMark::Failed { kind: Some(k) } if k == LIMIT);
                self.hub.on_chat_state(tab, mark, ask);
                if let Some(c) = &mut self.chats {
                    c.told = true;
                }
                // Codex says it by itself, and Claude's numbers say nothing about it.
                if limit && !desk.borrow().is_codex(tab) {
                    // For when it resets, if the usage is read now.
                    self.quick.api.poke();
                }
            }
            self.set_context(tab, context.map_or(ContextNews::Forget, ContextNews::Used));
            if let Some(name) = model {
                let news = AboutNews {
                    model: WordNews::Is(flare_ctl::text::clean_text(&name, 40)),
                    effort: WordNews::Keep,
                };
                self.set_about(tab, news);
            }
        }

        /// A chat's mark moved: the row, the notifications, the PC kept awake, and what waits for an agent that rests.
        fn chat_told(&mut self) {
            if self.hub.take_changed() {
                self.sync_model_agents();
                self.close_flow
                    .set_busy(holds_window_close(self.hub.working_count()));
            }
            self.refresh();
            self.chat_limits();
            self.claude_step();
            self.kick();
        }

        /// A chat that stopped at a limit says when it resets, as soon as the quick view's own numbers tell it.
        pub(in crate::appctl) fn chat_limits(&mut self) {
            let Some(desk) = self.desk() else { return };
            let tabs = desk.borrow().limited();
            for tab in tabs {
                let now = self.auto_msg.now();
                let at = if desk.borrow().is_codex(&tab) {
                    desk.borrow().resets(&tab).filter(|at| *at > now)
                } else if self.report_is_for_active_account(&tab) {
                    let model = self.usage.about_of(&tab).and_then(|a| a.model.as_deref());
                    let fable = model.is_some_and(|m| m.to_ascii_lowercase().contains("fable"));
                    self.usage.spent_until(fable, now)
                } else {
                    None
                };
                let Some(at) = at else {
                    continue;
                };
                let words = format!("The usage limit resets at {}.", self.auto_time(at));
                desk.borrow_mut().limit_note(&tab, &words);
                self.chat_acts(&desk);
            }
        }

        // ---- the account ------------------------------------------------------------------------------------------------

        /// The agent of this chat runs under another Claude account than the one in use, and would not follow it by itself:
        /// its shell has an account's own folder, or an old relay's address. One that reads the live login follows with its
        /// next message (rule 1734), so its process stays.
        fn chat_other_account(&self, tab: &str) -> bool {
            let claude = |c: &ChatTab| c.agent == AgentKind::Claude;
            let Some(hub) = &self.accounts else {
                return false;
            };
            if !self.model.chat_of(tab).is_some_and(claude) || !self.tab_runs_here(tab) {
                return false;
            }
            let h = hub.borrow();
            let of = self.tab_claude_account(tab);
            // Its conversation went with the folder (rule 1602).
            let lost = h.claude_gone(&of) && self.hub.claude_session(tab).is_some();
            let other = if h.live_mode() {
                !self.tab_follows_live(tab)
            } else {
                of != h.store().active_id("claude")
            };
            h.loaded() && other && !lost
        }

        fn chat_tabs_all(&self) -> Vec<String> {
            let all = self.model.state.tabs.iter().map(|t| t.id.clone());
            all.filter(|id| self.is_chat(id)).collect()
        }

        /// Claude's account in use changed: the chats that do not follow by themselves are to go on under it.
        pub(in crate::appctl) fn chat_accounts_switch(&mut self) {
            let mut all = self.chat_tabs_all();
            all.retain(|id| self.chat_other_account(id));
            if let Some(c) = &mut self.chats {
                c.moves = all.into_iter().collect();
            }
        }

        /// Moves them on: a chat at rest ends its process, and its next message starts one under the new account that goes
        /// on in the same session.
        pub(in crate::appctl) fn chat_accounts_step(&mut self) {
            let Some(desk) = self.desk() else { return };
            // One whose account is not listed any more goes on under the one in use as well (rule 1602).
            let crossed = self.accounts.as_ref().is_some_and(|h| {
                let h = h.borrow();
                h.loaded() && h.store().claude.crossed
            });
            if crossed {
                let mut all = self.chat_tabs_all();
                all.retain(|id| !desk.borrow().is_codex(id));
                for id in all {
                    let of = self.tab_claude_account(&id);
                    let hub = self.accounts.as_ref();
                    let lost = hub.is_some_and(|h| !h.borrow().store().claude.knows(&of));
                    if lost && let Some(c) = &mut self.chats {
                        c.moves.insert(id);
                    }
                }
            }
            let moves: Vec<String> = match &self.chats {
                Some(c) => c.moves.iter().cloned().collect(),
                None => return,
            };
            if moves.is_empty() {
                return;
            }
            for tab in moves {
                self.chat_account(&desk, &tab);
            }
            self.chat_acts(&desk);
            self.chat_arm(&desk);
        }

        fn chat_account(&mut self, desk: &RefCell<Desk>, tab: &str) {
            let waits = self.chats.as_ref().is_some_and(|c| c.moves.contains(tab));
            if !waits {
                return;
            }
            let wanted = self.chat_other_account(tab);
            if wanted {
                let block = self.accounts.as_ref().and_then(|h| {
                    let h = h.borrow();
                    h.move_block("claude", h.store().active_id("claude"))
                });
                let now = self.now();
                if block.is_some() || !desk.borrow_mut().rests(tab, now) {
                    return;
                }
            }
            // No new shell: it is tried again with the next message.
            if wanted && !self.chat_shell_again(tab) {
                return;
            }
            if let Some(c) = &mut self.chats {
                c.moves.remove(tab);
            }
        }

        /// The shell behind the chat `tab` starts again under the account in use, as a plain one: the chat's agent gets
        /// its variables, and the tab is saved with that account.
        fn chat_shell_again(&mut self, tab: &str) -> bool {
            let mut all = self.model.state.tabs.iter();
            let Some(cwd) = all.find(|t| t.id == tab).map(|t| t.cwd.clone()) else {
                return false;
            };
            let Some(to) = self.accounts.as_ref().map(|h| {
                let h = h.borrow();
                h.store().active_id("claude").to_string()
            }) else {
                return false;
            };
            let mut picks = crate::accounts::picks_of_env(&self.deps.host.tab_env_of(tab));
            picks.retain(|(ai, _)| ai != "claude");
            picks.push(("claude".to_string(), to));
            let env = self.restored_account_env(&picks);
            if !self.deps.host.respawn_with(tab, &cwd, None, env) {
                return false;
            }
            crate::diag_ctl::crumb("account-move", &[("tab", crate::diag_ctl::txt(tab))]);
            if let Some(h) = self.handle_of(tab) {
                h.hold_typing(true);
            }
            self.note_spawn(tab, &cwd, false);
            self.hub.on_chat_shell(tab, &cwd);
            self.refresh();
            true
        }

        fn chat_touch(&mut self, desk: &RefCell<Desk>, tab: &str) {
            self.chat_tells(desk, tab);
            let shows = self.chat_shows(desk, tab);
            let Some(c) = self.chats.as_mut().filter(|c| shows && !c.news) else {
                return;
            };
            c.news = true;
            self.chat_timer(NEWS_TIMER, NEWS_MS, || ChatMsg::News);
        }

        fn chat_timer(&self, name: &'static str, ms: u64, m: fn() -> ChatMsg) {
            let post = Arc::clone(&self.deps.post);
            crate::timer_registry::set(name, ms, false, move || {
                // untimed: it only queues
                post(UiMsg::Chat(ChatMsgBox(m())));
            });
        }

        /// The page gets what changed in the chat it draws.
        fn chat_news(&mut self, desk: &RefCell<Desk>) {
            if let Some(c) = &mut self.chats {
                c.news = false;
            }
            crate::timer_registry::clear(NEWS_TIMER);
            let tab = desk.borrow().page.chat().to_string();
            if !self.chat_shows(desk, &tab) {
                return;
            }
            let now = self.now();
            self.chat_title(desk, &tab);
            let all = desk.borrow_mut().news(&tab, now);
            for m in all {
                self.web.chat_post(&m.to_string());
            }
        }

        fn chat_arm(&mut self, desk: &RefCell<Desk>) {
            let now = self.now();
            let Some(ms) = desk.borrow().due(now) else {
                return;
            };
            let Some(c) = &mut self.chats else { return };
            let at = now + ms;
            // One that is set for later is moved; one for sooner looks and sets the next.
            if c.quiet_at.is_none_or(|had| at < had) {
                c.quiet_at = Some(at);
                self.chat_timer(QUIET_TIMER, ms.max(1), || ChatMsg::Quiet);
            }
        }

        fn chat_shell(&mut self, desk: &RefCell<Desk>, tab: &str) {
            // A message while its process ended for another account: the next one has that account already.
            self.chat_account(desk, tab);
            let parts = self.chat_parts(desk, tab);
            let now = self.now();
            if !desk.borrow_mut().shell(tab, parts, now) {
                self.chat_timer(SHELL_TIMER, SHELL_MS, || ChatMsg::Shell);
            }
        }

        fn chat_list(&mut self, desk: &RefCell<Desk>, tab: &str) {
            let parts = self.chat_parts(desk, tab);
            let now = self.now();
            if !desk.borrow_mut().list(tab, parts, now) {
                self.chat_timer(SHELL_TIMER, SHELL_MS, || ChatMsg::Shell);
            }
        }

        /// What an agent beside the shell of `tab` gets. None: that shell does not run yet.
        fn chat_parts(&self, desk: &RefCell<Desk>, tab: &str) -> Option<Parts> {
            let (env, plugin) = self.deps.host.agent_env(tab)?;
            let desk = desk.borrow();
            let talk = desk.talk(tab)?;
            let has = |id: &str| {
                let theirs = self.hub.claude_session(id);
                id != tab && theirs.is_some() && theirs == talk.session()
            };
            let mut ids = self.model.state.tabs.iter().map(|t| &t.id);
            let mut hidden = self.model.hidden().iter().map(|h| &h.tab.id);
            Some(Parts {
                env,
                plugin,
                home: PathBuf::from(&self.deps.home),
                trusted: folder_trusted(&self.prefs, talk.folder()),
                taken: ids.any(|id| has(id)) || hidden.any(|id| has(id)),
            })
        }

        // ---- the page -------------------------------------------------------------------------------------------------

        /// The page's document, before it is opened the first time.
        pub(in crate::appctl) fn chat_page_doc(&mut self) {
            if self.chats.as_ref().is_none_or(|c| c.doc) || !self.model.has_chats() {
                return;
            }
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            let doc = document(&nonce, &self.chat_theme());
            self.web.set_chat_doc(&doc);
            if let Some(c) = &mut self.chats {
                c.doc = true;
            }
        }

        /// The chat's title is the name that the person gave the tab. An automatic one is only the folder again, which
        /// stands beside it. True: it changed.
        fn chat_title(&self, desk: &RefCell<Desk>, tab: &str) -> bool {
            let name = self.model.name_of(tab).unwrap_or_default();
            let mut d = desk.borrow_mut();
            let Some(t) = d.talk_mut(tab).filter(|t| t.head.title != name) else {
                return false;
            };
            t.head.title = name.to_string();
            true
        }

        /// The person may have named the tab whose chat the page draws.
        pub(in crate::appctl) fn chat_named(&mut self) {
            let Some(desk) = self.desk() else { return };
            let tab = desk.borrow().page.chat().to_string();
            if !tab.is_empty() && self.chat_title(&desk, &tab) {
                self.chat_touch(&desk, &tab);
            }
        }

        /// This window can show a chat. The page of one has no place in a Mac's window yet.
        pub(in crate::appctl) fn chats_here(&self) -> bool {
            self.chats.as_ref().is_some_and(|c| c.drawn)
        }

        /// New tabs of this window are chats: the person chose it, and this computer can show one.
        pub(in crate::appctl) fn new_tabs_are_chats(&self) -> bool {
            self.chats_here() && new_tab_opens_in(&self.prefs) == NewTabIn::Chat
        }

        /// The page wants the chat of `tab`: all of it, with its draft.
        pub(in crate::appctl) fn chat_fill(&mut self, tab: &str) {
            let Some(desk) = self.desk() else { return };
            if !self.chat_open(&desk, tab) {
                return;
            }
            self.chat_title(&desk, tab);
            let theme = self.chat_theme();
            let now = self.now();
            let (all, draft) = {
                let mut d = desk.borrow_mut();
                d.page.show(tab);
                let draft = d.draft_shown(tab);
                (d.news(tab, now), draft)
            };
            let look = theme.message(tab).to_string();
            if let Some(c) = &mut self.chats {
                c.theme = Some(theme);
            }
            let draft = json!({"t": "draft", "chat": tab, "text": draft, "files": []}).to_string();
            let mut all = all.iter().map(ToString::to_string);
            if let Some(chat) = all.next() {
                self.web.chat_show(tab, Some(&look), &chat, Some(&draft));
            }
            for m in all {
                self.web.chat_post(&m);
            }
        }

        fn chat_theme(&self) -> Theme {
            let font = self.font.as_ref();
            // As much bigger or smaller as the person made the terminal's text.
            let px = font.map_or(PAGE_PX, |f| {
                PAGE_PX * f.px() as f32 / base_font_px(100) as f32
            });
            let Some(app) = self.app() else {
                return Theme {
                    dark: true,
                    tokens: Vec::new(),
                    font_px: px,
                };
            };
            let t = crate::Theme::get(&app);
            Theme {
                dark: !t.get_light(),
                tokens: vec![
                    ("accent".into(), colour(t.get_accent_solid())),
                    ("onAccent".into(), colour(t.get_on_accent())),
                ],
                font_px: px,
            }
        }

        /// The theme or the text size changed.
        pub(in crate::appctl) fn chat_look(&mut self) {
            let Some(desk) = self.desk() else { return };
            let tab = desk.borrow().page.chat().to_string();
            if tab.is_empty() || !self.chat_shows(&desk, &tab) {
                return;
            }
            let theme = self.chat_theme();
            let Some(c) = &mut self.chats else { return };
            if c.theme.as_ref() != Some(&theme) {
                self.web.chat_post(&theme.message(&tab).to_string());
                c.theme = Some(theme);
            }
        }

        // ---- the end --------------------------------------------------------------------------------------------------

        /// The tab is gone, or shows its terminal: its agent ends now.
        pub(in crate::appctl) fn chat_ends(&self, tab: &str) {
            if let Some(desk) = self.desk() {
                desk.borrow_mut().close(tab);
            }
            // What waits for its account finds no chat any more (`chat_other_account`).
        }

        /// Flare closes: every agent of a chat ends, and none starts any more.
        pub(in crate::appctl) fn chats_close(&self) {
            for name in [NEWS_TIMER, QUIET_TIMER, SHELL_TIMER] {
                crate::timer_registry::clear(name);
            }
            if let Some(desk) = self.desk() {
                desk.borrow().runs().close();
            }
        }

        /// Waits for them, `max` at most.
        pub(in crate::appctl) fn chats_gone(&self, max: Duration) {
            let runs = self.desk().map(|d| d.borrow().runs());
            // sync-ok: Flare closes, and it waits `max` at most
            if runs.is_some_and(|r| !r.wait(max)) {
                log::warn!("an agent of a chat was still there at the end");
            }
        }
    }
}
