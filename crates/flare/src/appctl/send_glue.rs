//! The one way Flare types into an agent's tab by itself or for the person ([`AppCtl::send_to_agent`]): into the shell of
//! a terminal, to the chat of a chat tab. See `crate::agent_send`.

use flare_agent::kinds::DetectedAgent;
use flare_ctl::{CtlError, code};
use flare_tabs::restore::ChatTab;
use serde_json::{Value, json};

use super::AppCtl;
use crate::agent_send::{CHAT_CANNOT, ChatSend, Typed};

impl AppCtl {
    /// Tab `tab` is a chat: what runs under its shell is not its agent, and nothing is typed there.
    pub(crate) fn is_chat(&self, tab: &str) -> bool {
        self.model.chat_of(tab).is_some()
    }

    /// Hands `what` to the chat of `tab`; None when the tab is a terminal. A feature asks here before it looks at the
    /// terminal's screen.
    pub(super) fn to_chat(
        &self,
        tab: &str,
        what: ChatSend<'_>,
    ) -> Option<Result<(), &'static str>> {
        self.is_chat(tab).then(|| match &self.chat_port {
            Some(port) => port.send(tab, what),
            None => Err(CHAT_CANNOT),
        })
    }

    /// [`AppCtl::to_chat`] for something the person asked for: a refusal is said over the tab. None for a terminal; true
    /// when the chat took it.
    pub(super) fn to_chat_said(&self, tab: &str, what: ChatSend<'_>) -> Option<bool> {
        self.to_chat(tab, what).map(|r| match r {
            Ok(()) => true,
            Err(why) => {
                self.ask_note(why);
                false
            }
        })
    }

    /// Sends this to the tab's agent: a chat gets `chat` (None: a key of a terminal's own job, which a chat never gets),
    /// a terminal gets `typed` typed. True when something was written or taken; false for a terminal with nothing to
    /// write or no shell.
    pub(crate) fn send_to_agent(
        &self,
        tab: &str,
        chat: Option<ChatSend<'_>>,
        typed: Typed<'_>,
    ) -> Result<bool, &'static str> {
        if self.is_chat(tab) {
            let what = chat.ok_or(CHAT_CANNOT)?;
            return self
                .to_chat(tab, what)
                .unwrap_or(Err(CHAT_CANNOT))
                .map(|()| true);
        }
        let Some(h) = self.handle_of(tab) else {
            return Ok(false);
        };
        Ok(match typed {
            Typed::Session(k) => h.session_key(k),
            Typed::Plugin(p) => h.plugin_input(p),
            Typed::Unsent(t) => {
                h.paste_unsent(t);
                true
            }
            Typed::Paste(t) => {
                h.paste(t);
                true
            }
            Typed::Text(t) => {
                h.send_text(t);
                true
            }
            Typed::Files { paths, remote } => {
                self.term.send_files(tab, &h, remote, paths);
                true
            }
        })
    }

    /// Tab `id` becomes this chat, or a terminal again (None): in the tabs, for its marks, and for its shell, which
    /// takes no typing while it is one. Whatever Flare was about to type there is let go. False when nothing changed.
    // The switch between the two calls it.
    #[cfg(any(test, feature = "chat"))]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_tab_chat(&mut self, id: &str, chat: Option<ChatTab>) -> bool {
        if !self.model.set_chat(id, chat) {
            return false;
        }
        self.chat_applied(id);
        self.refresh();
        true
    }

    /// The marks and the shell of tab `id` follow what the tabs say it is.
    pub(super) fn chat_applied(&mut self, id: &str) {
        let chat = self.model.chat_of(id).cloned();
        if let Some(h) = self.handle_of(id) {
            h.hold_typing(chat.is_some());
        }
        if chat.is_some() {
            self.account_moves.cancel(&[id.to_string()]);
            self.rc_tab_gone(id);
            if let Some(m) = self.mods.as_mut() {
                m.form_runs.remove(id);
            }
        }
        let of = chat.map(|c: ChatTab| (DetectedAgent::from(c.agent), c.session));
        self.hub.set_chat(id, of);
        // A Compact, an End or a line that waits there finds no terminal of its own at its next step, and goes.
        self.kick();
    }

    /// `tabs.send`, `tabs.answer` and their like on a chat tab: logged as the terminal's are, before the chat gets it.
    pub(super) fn chat_action(
        &self,
        plugin: &str,
        tab: &str,
        action: &str,
        words: &str,
        what: ChatSend<'_>,
        done: Value,
    ) -> Result<Value, CtlError> {
        let refuse = |why: &str| Err(CtlError::new(code::UNAVAILABLE, why.to_string()));
        let log = |r: &Result<Value, CtlError>| {
            self.log_plugin_action(plugin, tab, action, words, &json!({"chat": true}), r)
        };
        if self.chat_port.is_none() {
            let r = refuse(CHAT_CANNOT);
            let _ = log(&r);
            return r;
        }
        let done = Ok(done);
        if let Err(why) = log(&done) {
            log::warn!("a plugin's {action} was refused: its log line could not be written: {why}");
            return refuse("the actions log could not be written, so nothing was sent");
        }
        if let Some(Err(why)) = self.to_chat(tab, what) {
            let r = refuse(why);
            let _ = log(&r);
            return r;
        }
        done
    }
}
