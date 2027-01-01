//! The chat's page in the window (`web_ctl::chat`): which tabs show their chat, who has the keyboard, and what becomes
//! of a key that reaches the window while the chat should have it.
//!
//! Two things keep a key from the shell behind a chat, and neither trusts the other:
//! - **The gate.** While the tab in front shows its chat, its own terminal is typed in by nobody
//!   (`window::typing_now`), and a key, an input method's text and a paste go to [`AppCtl::chat_key`] and
//!   [`AppCtl::chat_text`] in its place. They reach the page's field in order, also when the page is not there yet.
//! - **The keyboard.** [`AppCtl::chat_settle`] is the one place that gives the page the keyboard or takes it back. It
//!   runs after everything that may have moved it, asks for nothing twice, and leaves it with a dialog, a menu, a field
//!   of the window, the panel or the second shell while one of them has it.
//!
//! With the `chat` feature off nothing here does anything.

#[cfg(any(test, feature = "chat"))]
pub use on::ChatTabs;

#[cfg(not(any(test, feature = "chat")))]
mod off {
    use flare_tabs::keymap::KeyContext;
    use flare_term::keys::KeyEvent;

    use crate::appctl::AppCtl;

    impl AppCtl {
        pub(in crate::appctl) fn chat_key(&mut self, _ev: &KeyEvent) -> bool {
            false
        }
        pub(crate) fn chat_ime(&mut self, _text: &str) -> bool {
            false
        }
        pub(in crate::appctl) fn chat_takes_focus(&mut self) -> bool {
            false
        }
        pub(in crate::appctl) fn chat_key_context(&self, ctx: KeyContext) -> KeyContext {
            ctx
        }
        pub(in crate::appctl) fn chat_sync(&mut self) {}
        pub(in crate::appctl) fn chat_settle(&mut self) {}
        pub(in crate::appctl) fn chat_window_back(&self) {}
        pub(in crate::appctl) fn chat_new_tab(&mut self, _id: &str) {}
        pub(in crate::appctl) fn chat_tab_begins(&mut self, _id: &str) {}
        pub(in crate::appctl) fn chat_tab_gone(&mut self, _id: &str) {}
        pub(in crate::appctl) fn chat_shown(&mut self, _id: &str, _on: bool) {}
    }
}

#[cfg(any(test, feature = "chat"))]
mod on {
    use std::rc::Rc;
    use std::sync::Arc;

    use flare_agent::kinds::AgentKind;
    use flare_tabs::keymap::KeyContext;
    use flare_tabs::restore::ChatTab;
    use flare_term::keys::KeyEvent;
    use flare_web::KeyPress;
    use serde_json::json;

    use crate::appctl::{AppCtl, UiMsg};
    use crate::shell_drawer::Typing;
    use crate::web_ctl::chat::{begins_a_letter, chat_context, edit_key, typed_text};
    use crate::web_ctl::{WebMsg, WebMsgBox, key_event_for};
    use crate::{AppWindow, window};

    /// Set to `1`: a tab that the person opens is a chat in the place of a terminal, for a try by hand. `codex`: one
    /// with Codex.
    const TEST_VAR: &str = "FLARE_CHAT_TEST";

    /// A question to the system about the window with this handle (None: a window that is not the system's).
    pub type AskSystem = Rc<dyn Fn(Option<isize>) -> bool>;

    /// What the view asks from outside. Which tabs show their chat is in the tabs themselves (`TabModel::chat_of`).
    pub struct ChatTabs {
        /// New tabs are chats ([`TEST_VAR`]).
        pub test: bool,
        /// Who they are with.
        pub test_agent: AgentKind,
        /// The system's keyboard focus is on the window itself, not on a page in it and not with another app.
        pub window_has_keyboard: AskSystem,
        /// Ctrl is down now, whoever heard it go down.
        pub ctrl_down: AskSystem,
    }

    /// On Windows a page is a window of its own, and what it says about the keyboard comes late. The system knows now.
    fn window_has_keyboard(hwnd: Option<isize>) -> bool {
        #[cfg(windows)]
        if let Some(h) = hwnd {
            return flare_win::system_caret::has_focus(h);
        }
        let _ = hwnd;
        true
    }

    fn ctrl_down(hwnd: Option<isize>) -> bool {
        #[cfg(windows)]
        if hwnd.is_some() {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
            // SAFETY: a plain read of a key state.
            return (unsafe { GetAsyncKeyState(i32::from(VK_CONTROL)) } as u16) & 0x8000 != 0;
        }
        let _ = hwnd;
        true
    }

    /// A chat in which nothing was said yet.
    fn no_session(agent: AgentKind) -> ChatTab {
        ChatTab {
            agent,
            session: None,
        }
    }

    impl ChatTabs {
        pub fn from_env() -> Self {
            let set = std::env::var_os(TEST_VAR);
            let codex = set.as_ref().is_some_and(|v| v == "codex");
            Self {
                test: codex || set.is_some_and(|v| v == "1"),
                test_agent: if codex {
                    AgentKind::Codex
                } else {
                    AgentKind::Claude
                },
                window_has_keyboard: Rc::new(window_has_keyboard),
                ctrl_down: Rc::new(ctrl_down),
            }
        }
    }

    impl AppCtl {
        // ---- which tabs ---------------------------------------------------------------------------------------------

        /// The tab shows its chat (true: one of Claude's with no session yet) or its terminal, which goes on behind it.
        // For [`TEST_VAR`] and the tests; the switch between the two brings a session along.
        pub(crate) fn set_chat_tab(&mut self, id: &str, on: bool) {
            self.set_chat_tab_of(id, on.then_some(AgentKind::Claude));
        }

        /// The same with this agent. None: the terminal.
        pub(crate) fn set_chat_tab_of(&mut self, id: &str, agent: Option<AgentKind>) {
            self.set_tab_chat(id, agent.map(no_session));
            self.focus_terminal();
        }

        /// Tab `id` became a chat (`on`) or a terminal: the page side of `AppCtl::chat_applied`.
        pub(in crate::appctl) fn chat_shown(&mut self, id: &str, on: bool) {
            if !on {
                self.chat_ends(id);
                self.web.chat_forget(id);
            } else if self.term.find_is_open() && self.chat_front().as_deref() == Some(id) {
                // A find bar over the terminal would hide the chat and keep its keys.
                self.term.find_close();
                self.push_term();
            }
        }

        /// The tab in front, when it shows its chat.
        pub(crate) fn chat_front(&self) -> Option<String> {
            let t = self.model.active_shell()?;
            self.is_chat(&t.id).then(|| t.id.clone())
        }

        /// Tab `id` was just opened by the person, in any way that says neither chat nor terminal (`AppCtl::open_place`): a
        /// chat when new tabs open in Chat (owner, 2027-01-01). The keyboard is the caller's to give.
        pub(in crate::appctl) fn chat_new_tab(&mut self, id: &str) {
            if self.chat_tabs.test {
                self.set_tab_chat(id, Some(no_session(self.chat_tabs.test_agent)));
            } else if self.new_tabs_are_chats() {
                self.chat_tab_begins(id);
            }
        }

        /// The new tab `id` is a chat with Claude.
        pub(in crate::appctl) fn chat_tab_begins(&mut self, id: &str) {
            self.set_tab_chat(id, Some(no_session(AgentKind::Claude)));
        }

        pub(in crate::appctl) fn chat_tab_gone(&mut self, id: &str) {
            self.chat_ends(id);
            self.web.chat_forget(id);
        }

        // ---- the page -----------------------------------------------------------------------------------------------

        /// The chat's page follows the window, and the keyboard goes where it belongs.
        pub(in crate::appctl) fn chat_sync(&mut self) {
            let Some(app) = self.app() else { return };
            let front = self.chat_front();
            let any = self.model.has_chats();
            let ctx = self.key_context();
            self.chat_page_doc();
            self.chat_named();
            // Before the page is on screen again.
            self.chat_came(front.as_deref());
            self.web.sync_chat(&app, front.as_deref(), any, ctx);
            let wants = self.web.chat_wants().map(str::to_string);
            if let Some(tab) = wants.filter(|_| self.web.chat_is_heard()) {
                self.chat_fill(&tab);
            } else if let Some(tab) = self.web.chat_wants().map(str::to_string) {
                // The test page is Flare's own to fill: it only hears which tab it draws.
                let empty = json!({ "t": "chat", "chat": tab, "all": true, "len": 0, "set": [] });
                self.web.chat_show(&tab, None, &empty.to_string(), None);
            }
            self.chat_settle();
        }

        /// Try again, in the place of a page that stopped.
        pub(in crate::appctl) fn chat_again(&mut self) {
            self.web.chat_again();
            self.web_moved();
        }

        // ---- the keyboard -------------------------------------------------------------------------------------------

        /// Is Flare's window the one in use? With no window of the system's (the tests) the last word it had.
        fn chat_window_in_use(&self) -> bool {
            let native = self.app().and_then(|a| window::native_view_of(&a));
            match native {
                Some(_) => self.window_is_foreground(),
                None => self.focused,
            }
        }

        /// Nothing else has the keys: no menu, dialog, field, panel, second shell, and no held Ctrl+Tab (its release has
        /// to reach the window).
        fn chat_may_have_keys(&self, app: &AppWindow) -> bool {
            !app.get_chat_covered()
                && !app.get_chrome_has_focus()
                && !app.get_find_input_focused()
                && !app.get_panel_has_focus()
                && !app.get_panel_device_focused()
                && !self.web.has_focus()
                && !self.web.panel_was_asked()
                && self.menu.is_none()
                && window::typing_now(app) != Typing::Second
                && !self.model.walking()
        }

        /// Gives the page the keyboard when it is its, takes it back when it is not.
        pub(in crate::appctl) fn chat_settle(&mut self) {
            let Some(app) = self.app() else { return };
            // Another app has the keyboard: it is not Flare's to move.
            if !self.chat_window_in_use() {
                return;
            }
            let hwnd = window::hwnd_of(&app);
            // A quick Ctrl+Tab in a page: its Ctrl went up in the page, before the window had the keyboard to hear it.
            if self.model.walking() && !(self.chat_tabs.ctrl_down)(hwnd) {
                self.model.commit_walk();
            }
            let give = self.chat_front().is_some()
                && self.web.chat_can_have_keys()
                && self.chat_may_have_keys(&app);
            match (give, self.web.chat_has_keys()) {
                // Only from the window itself. When the person clicked in the web panel or went to another app, the chat's
                // page says that it lost the keyboard before anyone says who has it: taking it back would fight them.
                (true, false) if (self.chat_tabs.window_has_keyboard)(hwnd) => {
                    self.web.chat_focus();
                }
                (false, true) => self.web.release_focus(hwnd),
                _ => {}
            }
        }

        /// "The keys go back to the terminal", said on a chat tab: they go to the chat. True when this is one.
        pub(in crate::appctl) fn chat_takes_focus(&mut self) -> bool {
            if self.chat_front().is_none() {
                return false;
            }
            let Some(app) = self.app() else { return false };
            if self.web.has_focus() || self.web.panel_was_asked() {
                let hwnd = window::hwnd_of(&app);
                self.web.release_focus(hwnd);
            }
            // The window's own fields let go (or an open popup takes the keys, rule 1825).
            app.invoke_focus_terminal();
            self.chat_settle();
            true
        }

        /// The window has the keyboard again (Alt+Tab back gives it to the window, never to the page). Looked at on the
        /// next message, not inside the system's own focus change.
        pub(in crate::appctl) fn chat_window_back(&self) {
            if self.chat_front().is_some() {
                (self.deps.post)(UiMsg::Web(WebMsgBox(WebMsg::ChatSettle)));
            }
        }

        /// The person clicked in the page: whatever had the keys lets go.
        pub(in crate::appctl) fn chat_clicked(&mut self) {
            let Some(app) = self.app() else { return };
            if app.get_chat_covered() {
                return;
            }
            self.keys_to_main();
            self.close_menu_quietly();
            app.invoke_focus_terminal();
        }

        /// A chord of Flare's, pressed in the page. The window has the keyboard while it runs (it may open a field, and a
        /// held Ctrl+Tab ends with a release the window has to hear); the sync after this gives it back.
        pub(in crate::appctl) fn chat_chord(&mut self, k: &KeyPress) {
            let Some(ev) = key_event_for(k, &self.key_context()) else {
                return;
            };
            let hwnd = self.app().and_then(|a| window::hwnd_of(&a));
            self.web.release_focus(hwnd);
            let _ = self.on_key(&ev);
        }

        /// The chord table's context while the chat has the keys: nothing of the hidden shell counts.
        pub(in crate::appctl) fn chat_key_context(&self, ctx: KeyContext) -> KeyContext {
            if self.chat_front().is_some() && !self.drawer_has_keys() {
                chat_context(ctx)
            } else {
                ctx
            }
        }

        /// A key that reached the window and is the chat's: its text goes to the page's field, and the page is given the
        /// keyboard. True when the tab in front shows its chat, whatever the key: none of them is the shell's.
        pub(in crate::appctl) fn chat_key(&mut self, ev: &KeyEvent) -> bool {
            let Some(tab) = self.chat_front() else {
                return false;
            };
            if !ev.pressed {
                return true;
            }
            // A walk whose Ctrl was let go in the page never ended.
            if self.model.walking() && !ev.ctrl {
                self.model.commit_walk();
            }
            let plain = !ev.ctrl && !ev.alt && !ev.meta;
            // The letter it begins comes to the window too: moving the keyboard now would lose it.
            if begins_a_letter(ev) {
                return true;
            }
            let mac = self.key_os.is_mac();
            let command = if mac { ev.meta } else { ev.ctrl };
            if (command && !ev.alt && ev.key.eq_ignore_ascii_case("v"))
                || (plain && ev.shift && ev.key == "Insert")
            {
                self.chat_paste(&tab);
            } else if plain && ev.key == "Enter" {
                // A new line, never a send: the person did not see what would go out.
                self.web.chat_insert(&tab, "\n");
            } else if let Some(k) = edit_key(ev, mac) {
                self.web.chat_edit(&tab, k);
            } else if let Some(t) = typed_text(ev) {
                self.web.chat_insert(&tab, &t);
            }
            self.web.chat_missed();
            self.chat_settle();
            true
        }

        /// Text an input method made in the window: the page did not have the keyboard, whatever was said before.
        pub(crate) fn chat_ime(&mut self, text: &str) -> bool {
            if self.chat_front().is_some() {
                self.web.chat_missed();
            }
            self.chat_text(text)
        }

        /// Text for the chat (an input method's, dictation, a note): taken when the tab in front shows it.
        pub(crate) fn chat_text(&mut self, text: &str) -> bool {
            let Some(tab) = self.chat_front() else {
                return false;
            };
            self.web.chat_insert(&tab, text);
            self.chat_settle();
            true
        }

        /// Ctrl+V while the page does not have the keyboard: the clipboard is read on a worker, and what is typed
        /// meanwhile waits behind it.
        fn chat_paste(&mut self, tab: &str) {
            let id = self.web.chat_paste_begins(tab);
            let (port, post) = (
                Arc::clone(&self.deps.term.clip_port),
                Arc::clone(&self.deps.post),
            );
            let read = std::thread::Builder::new()
                .name("flare-chat-paste".into())
                .spawn(move || {
                    let text = port.read_text().unwrap_or_default().replace("\r\n", "\n");
                    post(UiMsg::Web(WebMsgBox(WebMsg::ChatPaste { id, text })));
                });
            if read.is_err() {
                (self.deps.post)(UiMsg::Web(WebMsgBox(WebMsg::ChatPaste {
                    id,
                    text: String::new(),
                })));
            }
        }
    }
}
