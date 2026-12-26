//! A page's dialogs (`alert`, `confirm`, `prompt` and the leave-page question), rule 1781.
//!
//! The browser's own dialog is never shown: WebView2 drew it as a window owned by Flare's, which disabled the whole
//! window (every click a "not allowed" ding) and sat where the view was, off the screen while the agent's page was
//! parked, so nobody saw it and only Escape ended it (Max, 2026-12-19). Now the backend holds the page and tells the
//! window (`WebEvent::Dialog`); nothing ever waits for the answer on the UI thread. Who answers:
//!
//! - **The agent's navigation.** A navigate, back, forward or reload call is waiting (`TabWeb::pending`), or the agent
//!   sends the page somewhere while a dialog is up ([`WebCtl::leave_dialogs`]): the leave-page question is answered
//!   Leave at once and any other dialog is dismissed, so driving the page never hangs on "Changes may not be saved".
//! - **The agent.** The agent is using the page (a call, or the hold after one): the call running ends with the
//!   dialog's kind and its cleaned, capped text, and every later call is told the same until the agent answers with
//!   `browser_press Enter` (OK, Leave) or `Escape` (Cancel, Stay), a prompt's text first by `browser_type`. Unanswered,
//!   it is dismissed after [`AGENT_DIALOG_MS`].
//! - **The person.** Otherwise Flare's own dialog asks (`WebOut::PageDialog`, `AppCtl::sync_page_dialog`), with a line
//!   of text for a prompt.
//!
//! The browser's other windows are kept from the page the same way (the backend's `native_ui`): none is ever shown
//! where nobody sees it.
//!
//! - **Sign-in** (HTTP basic authentication): the agent's page cancels it and the agent is told the site asked for a
//!   sign-in (the site only, never a name or password); the person's page gets Flare's sign-in dialog, a user name and
//!   a password, Cancel the default.
//! - **Client certificate**: never picked; the page goes on with none and the agent or the panel's line says so.
//! - **File picker, print, Save As, screen share**: the browser's own only for the person's page on screen
//!   ([`WebCtl::person_on_screen`]); otherwise refused, and the agent or the panel's line says so. An agent's
//!   Control+P and Control+Shift+P are refused before they reach the page.

use flare_web::DialogKind;

use super::*;

/// How long a dialog the agent was told about waits for its answer before it is dismissed (Cancel, Stay).
pub const AGENT_DIALOG_MS: u64 = 30_000;
/// The most characters of a page's message kept (the agent's words and the person's dialog).
pub const DIALOG_TEXT_MAX: usize = 300;
/// How long after the agent's last call or answer a dialog of the page is still the agent's, unless the person used
/// the page meanwhile (an agent's turn between two calls is often longer than the hold).
pub const AGENT_OWNS_MS: u64 = 60_000;

/// The browser's status of a navigation that ended because the site asks for a sign-in
/// (`COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED`); the browser starts it once more.
pub(super) const AUTH_REQUIRED: &str = "17";
/// The longest an agent's navigation waits for its cancelled sign-in to end before the agent is told anyway.
pub const SIGN_IN_END_MS: u64 = 2_000;

/// A page's dialog held for an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageDialog {
    /// The backend's id for it.
    pub id: u64,
    pub kind: DialogKind,
    /// The page's message, cleaned and capped ([`clean_dialog_text`]).
    pub message: String,
    /// A prompt's text as the page gave it, cleaned and capped.
    pub default: String,
    /// The asking page's site.
    pub site: String,
    /// The agent was told (it was using the page): it answers, or the dialog is dismissed at `until`.
    pub agent: bool,
    pub until: u64,
    /// A prompt's answer the agent typed.
    pub text: Option<String>,
    /// Who was using the page when it asked (the agent's hold after an answer names it).
    pub label: String,
}

/// A page's text on one line: control characters and runs of white space become one space, and it ends at
/// [`DIALOG_TEXT_MAX`] characters (with "..." when cut).
pub fn clean_dialog_text(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    let mut n = 0;
    for c in s.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if n >= DIALOG_TEXT_MAX {
            out.push_str("...");
            return out;
        }
        if space {
            out.push(' ');
            n += 1;
            space = false;
        }
        out.push(c);
        n += 1;
    }
    out
}

/// What the agent is told of a dialog on its page: the kind, the site, the message and how to answer.
pub fn dialog_words(d: &PageDialog) -> String {
    let from = if d.site.is_empty() {
        String::new()
    } else {
        format!(" from {}", d.site)
    };
    let said = if d.message.is_empty() {
        String::new()
    } else {
        // The page's words are data: quoted, on one line, and never with a quote of their own.
        format!(": \"{}\"", d.message.replace('"', "'"))
    };
    let secs = AGENT_DIALOG_MS / 1000;
    let how = match d.kind {
        DialogKind::Alert => {
            format!("call browser_press Enter to close it (it closes by itself in {secs} s)")
        }
        DialogKind::Confirm => format!(
            "call browser_press Enter for OK or browser_press Escape for Cancel (Cancel by itself in {secs} s)"
        ),
        DialogKind::Prompt => format!(
            "call browser_type with the answer, then browser_press Enter for OK, or browser_press Escape for Cancel (Cancel by itself in {secs} s)"
        ),
        DialogKind::Leave => format!(
            "call browser_press Enter to leave the page or browser_press Escape to stay (stays by itself in {secs} s)"
        ),
        // Never held for the agent (`page_dialog` refuses them at once); worded for completeness.
        _ => format!("call browser_press Escape to close it (it closes by itself in {secs} s)"),
    };
    let article = if d.kind == DialogKind::Alert {
        "an"
    } else {
        "a"
    };
    format!(
        "the page is showing {article} {} dialog{from}{said}. Nothing else works on the page until it is answered: {how}",
        d.kind.word()
    )
}

/// What the agent's calls are told while the person's dialog is up.
pub const PERSON_DIALOG: &str =
    "the page is showing a dialog to the person; wait for them to answer it, then try again";

/// What an agent's Control+P (or Control+Shift+P) is told: the browser's print window is one that nothing could answer.
pub const PRINT_AGENT: &str = "Flare does not print for agents: Control+P and Control+Shift+P open the browser's print window, which an agent cannot use. Ask the person to print the page";

/// Is `op` one of the browser's print keys: Control+P (the print preview) or Control+Shift+P (the system's print
/// dialog). With Alt or Meta held too it is not, and reaches the page.
pub fn prints(op: &AgentOp) -> bool {
    // The DevTools protocol's modifier bits (Alt 1, Control 2, Meta 4, Shift 8).
    const CONTROL: u32 = 2;
    const SHIFT: u32 = 8;
    matches!(op, AgentOp::Press { key } if key.modifiers & !SHIFT == CONTROL && key.key.eq_ignore_ascii_case("p"))
}

/// What the agent is told when Flare kept a window of the browser's from its page (rule 1781). `site` is the asking
/// page's site; nothing the page or its server wrote is in it.
pub fn withheld_agent_words(kind: DialogKind, site: &str) -> String {
    let site = if site.is_empty() { "the site" } else { site };
    match kind {
        DialogKind::SignIn => format!(
            "{site} asked for a sign-in (a user name and password); Flare cancelled it, since it never signs in for an agent. Ask the person to sign in on the page, then go on"
        ),
        DialogKind::Certificate => format!(
            "{site} asked for a client certificate; Flare went on without one (it never picks one), so the site may refuse the page"
        ),
        DialogKind::File => "the page asked for a file; Flare does not pick files for agents. Ask the person to choose the file".to_string(),
        DialogKind::Print => "the page asked to print; Flare does not print for agents. Ask the person to print the page".to_string(),
        DialogKind::Share => "the page asked to share the screen; Flare does not share the screen for agents. Ask the person to do it on the page".to_string(),
        DialogKind::SaveAs => "the page asked for Save As; Flare does not open Save As for agents. Ask the person to save the page".to_string(),
        other => format!("the page asked for a {} window; Flare kept it from the page", other.word()),
    }
}

/// The panel's line when Flare kept a window of the browser's from the person's page (it was not on screen, or a
/// client certificate).
pub fn withheld_person_words(kind: DialogKind, site: &str) -> String {
    let site = if site.is_empty() { "The site" } else { site };
    match kind {
        DialogKind::Certificate => {
            format!("{site} asked for a client certificate. Flare went on without one.")
        }
        DialogKind::File => {
            "The page asked for a file while it was not on screen. Choose the file again."
                .to_string()
        }
        DialogKind::Print => "The page asked to print while it was not on screen.".to_string(),
        DialogKind::Share => {
            "The page asked to share the screen while it was not on screen. Try again.".to_string()
        }
        DialogKind::SaveAs => "Save As works only while the page is on screen.".to_string(),
        DialogKind::SignIn => format!("{site} asked for a sign-in. Flare cancelled it."),
        other => format!(
            "The page asked for a {} window. Flare kept it from the page.",
            other.word()
        ),
    }
}

/// The panel's line when a file picker was kept from the person's page on screen: it was still the agent's a moment
/// ago, or the page used a file system picker (`showOpenFilePicker`), which Flare never opens.
pub const FILE_AGAIN: &str = "Flare kept a file picker from the page. Click the file button again, or drag the file onto the page.";

/// What an agent call does on a page with a dialog up.
enum AgentAnswer {
    /// OK (or Leave), true; Cancel (or Stay), false.
    Answer(bool),
    /// A prompt's text, kept for the Enter that answers it.
    Text(String),
    /// Refused with these words.
    Refuse(String),
}

impl WebCtl {
    /// The page of `tab` put up a dialog (`WebEvent::Dialog`): answered for the agent's navigation, told to the agent
    /// using the page, or put in front of the person.
    pub(super) fn page_dialog(
        &mut self,
        tab: &str,
        id: u64,
        kind: DialogKind,
        message: &str,
        default: &str,
        site: String,
    ) -> Vec<WebOut> {
        let now = self.now_ms();
        let driving = self.agent_active(tab, now);
        let label = self.tabs.get(tab).and_then(|t| {
            t.agent
                .as_ref()
                .map(|a| a.label.clone())
                .or_else(|| t.hold.as_ref().map(|(l, _)| l.clone()))
                .or_else(|| t.agent_label.clone())
        });
        let on_screen = self.person_on_screen(tab, now);
        let Some(t) = self.tabs.get_mut(tab) else {
            // The page is not here any more: it goes on.
            if let Some(b) = self.backend.as_mut() {
                b.answer_dialog(id, false, "");
            }
            return vec![];
        };
        // The agent asked to go somewhere (its navigate, back, forward or reload is waiting): the leave-page question
        // is its own yes.
        if kind == DialogKind::Leave && t.pending.is_some() {
            log::info!("a page's leave question was answered Leave for the agent's navigation");
            if let Some(b) = self.backend.as_mut() {
                b.answer_dialog(id, true, "");
            }
            return vec![];
        }
        // The agent's: it is using the page, waits for it, or used it last (and the person has not since).
        let agent = driving || t.pending.is_some() || now < t.agent_owns_until;
        // Save As is the browser's own window: let through only for the person's page on screen.
        if kind == DialogKind::SaveAs {
            let through = on_screen;
            if let Some(b) = self.backend.as_mut() {
                b.answer_dialog(id, through, "");
            }
            return if through {
                vec![]
            } else {
                self.withheld_told(tab, kind, &site)
            };
        }
        // The agent's page never signs in: cancelled, and the agent is told the site asked.
        if kind == DialogKind::SignIn && agent {
            if let Some(b) = self.backend.as_mut() {
                b.answer_dialog(id, false, "");
            }
            return self.withheld_told(tab, kind, &site);
        }
        let d = PageDialog {
            id,
            kind,
            message: clean_dialog_text(message),
            default: clean_dialog_text(default),
            site,
            agent,
            until: now + AGENT_DIALOG_MS,
            text: None,
            label: label.unwrap_or_else(|| "Agent".to_string()),
        };
        let words = dialog_words(&d);
        t.dialogs.push(d);
        if !agent {
            return vec![WebOut::PageDialog];
        }
        let mut out = vec![WebOut::Changed];
        // A navigation call waiting while the page asked (an alert as it loads) is answered with the dialog: the load
        // does not finish until it is answered.
        if let Some(p) = t.pending.take() {
            t.loading = false;
            out.push(WebOut::Settle {
                reply: p.reply,
                tab: tab.to_string(),
                result: Err(CtlError::new(code::UNAVAILABLE, words.clone())),
            });
        }
        // The call that made it (a click, a key, a script) ends now, with the dialog: the page answers nothing more.
        if t.agent.is_some() {
            self.finish_agent(
                tab,
                Err(JobError {
                    fail: Fail::Unavailable,
                    message: words,
                }),
            );
        }
        // The timer dismisses it if the agent never answers.
        self.ensure_agent_timer();
        out
    }

    /// A held dialog is over without an answer (its page, pop-up or view went).
    pub(super) fn page_dialog_gone(&mut self, tab: &str, id: u64) -> Vec<WebOut> {
        let Some(t) = self.tabs.get_mut(tab) else {
            return vec![];
        };
        let before = t.dialogs.len();
        t.dialogs.retain(|d| d.id != id);
        if t.dialogs.len() == before {
            return vec![];
        }
        vec![WebOut::PageDialog]
    }

    /// Answers the first dialog of `tab`: OK (Leave) or Cancel (Stay), with a prompt's text.
    fn answer_first_dialog(&mut self, tab: &str, accept: bool, text: Option<String>) {
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        if t.dialogs.is_empty() {
            return;
        }
        let d = t.dialogs.remove(0);
        // Stay: the page is not on its way anywhere, so a look names no address it goes to (rule 1789).
        if d.kind == DialogKind::Leave && !accept {
            t.going = None;
        }
        let text = if accept && d.kind == DialogKind::Prompt {
            text.or(d.text).unwrap_or(d.default)
        } else {
            String::new()
        };
        if let Some(b) = self.backend.as_mut() {
            b.answer_dialog(d.id, accept, &text);
        }
    }

    /// Every dialog of `tab`'s page is let go: the agent sends the page somewhere (its navigate, back, reload, open), so
    /// the leave-page question is answered Leave and any other dialog Cancel. Nothing is held after it.
    pub fn leave_dialogs(&mut self, tab: &str) {
        while let Some(kind) = self
            .tabs
            .get(tab)
            .and_then(|t| t.dialogs.first().map(|d| d.kind))
        {
            self.answer_first_dialog(tab, kind == DialogKind::Leave, None);
        }
    }

    /// Every dialog of `tab` is let go unanswered (the tab or its page went).
    pub(super) fn drop_dialogs(&mut self, tab: &str) {
        let ids: Vec<u64> = self
            .tabs
            .get_mut(tab)
            .map(|t| t.dialogs.drain(..).map(|d| d.id).collect())
            .unwrap_or_default();
        if let Some(b) = self.backend.as_mut() {
            for id in ids {
                b.answer_dialog(id, false, "");
            }
        }
    }

    /// What an agent is told when a dialog is up on `tab`'s page and its call cannot answer it. None: no dialog.
    pub fn dialog_refusal(&self, tab: &str) -> Option<String> {
        let d = self.tabs.get(tab)?.dialogs.first()?;
        Some(if d.agent {
            dialog_words(d)
        } else {
            PERSON_DIALOG.to_string()
        })
    }

    /// An agent call on a page with a dialog up: answered here at once, never sent to the page (which answers
    /// nothing until the dialog is). True when it was.
    pub(super) fn agent_meets_dialog(
        &mut self,
        tab: &str,
        op: &AgentOp,
        reply: &Sender<Result<Value, CtlError>>,
    ) -> bool {
        let Some(d) = self.tabs.get(tab).and_then(|t| t.dialogs.first()) else {
            return false;
        };
        let (kind, word, label) = (d.kind, d.kind.word(), d.label.clone());
        let what = if !d.agent {
            AgentAnswer::Refuse(PERSON_DIALOG.to_string())
        } else {
            match op {
                AgentOp::Press { key } if key.modifiers == 0 && key.key == "Enter" => {
                    AgentAnswer::Answer(true)
                }
                AgentOp::Press { key } if key.modifiers == 0 && key.key == "Escape" => {
                    AgentAnswer::Answer(false)
                }
                AgentOp::Type { text, .. } if kind == DialogKind::Prompt => {
                    AgentAnswer::Text(text.clone())
                }
                _ => AgentAnswer::Refuse(dialog_words(d)),
            }
        };
        let answer = match what {
            AgentAnswer::Refuse(words) => Err(CtlError::new(code::UNAVAILABLE, words)),
            AgentAnswer::Text(text) => {
                let n = text.chars().count();
                if let Some(d) = self.tabs.get_mut(tab).and_then(|t| t.dialogs.first_mut()) {
                    d.text = Some(text);
                }
                Ok(json!({"typed": n, "dialog": word}))
            }
            AgentAnswer::Answer(ok) => {
                self.answer_first_dialog(tab, ok, None);
                let now = self.now_ms();
                // The page goes on: what it does next happens even off the screen, and the page is the agent's again
                // for its hold (a dialog right after, "Deleted", is the agent's too).
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.awake_until = now + PARK_AWAKE_MS;
                    t.hold = Some((label, now + AGENT_HOLD_MS));
                    t.agent_owns_until = now + AGENT_OWNS_MS;
                }
                self.update_parked();
                Ok(json!({"dialog": word, "answer": if ok { "ok" } else { "cancel" }}))
            }
        };
        let _ = reply.send(answer);
        true
    }

    /// The agent timer's turn: a dialog the agent did not answer in time is dismissed. True while one waits.
    pub(super) fn dialogs_tick(&mut self, now: u64) -> bool {
        let late: Vec<String> = self
            .tabs
            .iter()
            .filter(|(_, t)| t.dialogs.first().is_some_and(|d| d.agent && now >= d.until))
            .map(|(k, _)| k.clone())
            .collect();
        for tab in late {
            log::info!("a page's dialog the agent did not answer was dismissed");
            self.answer_first_dialog(&tab, false, None);
        }
        // A cancelled sign-in whose navigation did not end in time: the agent is told now.
        for t in self.tabs.values_mut() {
            let due = |p: &mut Pending| p.told.as_ref().is_some_and(|(_, until)| now >= *until);
            if let Some(p) = t.pending.take_if(due)
                && let Some((words, _)) = p.told
            {
                t.loading = false;
                let _ = p.reply.send(Err(CtlError::new(code::UNAVAILABLE, words)));
            }
        }
        self.tabs.values().any(|t| {
            t.dialogs.iter().any(|d| d.agent)
                || t.pending.as_ref().is_some_and(|p| p.told.is_some())
        })
    }

    /// The dialog waiting for the person on the page in front: what Flare's dialog shows. A tab behind keeps its page
    /// waiting until it comes to the front, as a browser's tab does.
    pub fn person_dialog(&self) -> Option<(String, PageDialog)> {
        let tab = self.shown_tab.as_deref()?;
        let d = self
            .tabs
            .get(tab)
            .and_then(|t| t.dialogs.first())
            .filter(|d| !d.agent)?;
        Some((tab.to_string(), d.clone()))
    }

    /// The person used the page of `tab` (a click or a key in it, the page taking the keyboard): it is not the
    /// agent's any more, and a dialog held for the agent is the person's now (`WebOut::PageDialog` follows).
    pub(super) fn person_takes_dialogs(&mut self, tab: &str) {
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        t.agent_owns_until = 0;
        let mut moved = false;
        for d in t.dialogs.iter_mut().filter(|d| d.agent) {
            d.agent = false;
            moved = true;
        }
        self.dialogs_moved |= moved;
    }

    /// The person used the browser bar on `tab`'s page (an address, back, forward, reload, stop): the page is theirs, so
    /// a leave-page question their step raises is theirs too, never the agent's. True when a dialog is already up on
    /// the page: it is the person's now and is answered first, as a browser's dialog is (the step is not taken).
    pub fn person_steps(&mut self, tab: &str) -> bool {
        if self.shown_tab.as_deref() == Some(tab) {
            // As the person's click in the page: the agent's call is cut short and its hold ends.
            self.user_input();
        } else {
            if let Some(t) = self.tabs.get_mut(tab) {
                t.hold = None;
            }
            self.person_takes_dialogs(tab);
        }
        self.tabs.get(tab).is_some_and(|t| !t.dialogs.is_empty())
    }

    /// The person answered Flare's dialog for the dialog `id` of `tab` (one that went meanwhile is not answered).
    pub fn answer_person_dialog(&mut self, tab: &str, id: u64, accept: bool, text: &str) {
        let first = self
            .tabs
            .get(tab)
            .and_then(|t| t.dialogs.first())
            .is_some_and(|d| d.id == id && !d.agent);
        if first {
            self.answer_first_dialog(tab, accept, Some(text.to_string()));
        }
    }

    /// The person signed in on Flare's sign-in dialog for the dialog `id` of `tab` (both empty is a cancel).
    pub fn answer_person_sign_in(&mut self, tab: &str, id: u64, user: &str, password: &str) {
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        let first = t
            .dialogs
            .first()
            .is_some_and(|d| d.id == id && !d.agent && d.kind == DialogKind::SignIn);
        if !first {
            return;
        }
        let d = t.dialogs.remove(0);
        if let Some(b) = self.backend.as_mut() {
            b.answer_sign_in(d.id, user, password);
        }
    }

    /// The page of `tab` is the person's and on screen: in front, live, not parked for the agent, and neither used by
    /// the agent, waited on by its navigation nor still its own after its last call. Only then may the browser show
    /// a window of its own over it (rule 1781).
    pub fn person_on_screen(&self, tab: &str, now: u64) -> bool {
        self.shown_tab.as_deref() == Some(tab)
            && self.phase == Phase::Live
            && !self.agent_active(tab, now)
            && self.tabs.get(tab).is_some_and(|t| {
                t.ready
                    && t.failed.is_none()
                    && !t.parked
                    && t.pending.is_none()
                    && now >= t.agent_owns_until
            })
    }

    /// Tells the backend which pages may show the browser's own file picker now: the person's on screen only.
    pub(super) fn sync_native_ui(&mut self) {
        let now = self.now_ms();
        let changes: Vec<(String, bool)> = self
            .tabs
            .keys()
            .map(|tab| (tab.clone(), self.person_on_screen(tab, now)))
            .filter(|(tab, on)| self.tabs.get(tab).is_some_and(|t| t.native_ok != *on))
            .collect();
        for (tab, on) in changes {
            if let Some(t) = self.tabs.get_mut(&tab) {
                t.native_ok = on;
            }
            if let Some(b) = self.backend.as_mut() {
                b.allow_native_ui(&tab, on);
            }
        }
    }

    /// Flare kept a window of the browser's from the page of `tab` (`WebEvent::Withheld`): print is shown for the
    /// person's page on screen, a file picker taken a moment after the agent had the page is asked again, and anything
    /// else is told to the agent or on the panel's line.
    pub(super) fn withheld(
        &mut self,
        tab: &str,
        kind: DialogKind,
        site: &str,
        popup: Option<u64>,
    ) -> Vec<WebOut> {
        let now = self.now_ms();
        if self.person_on_screen(tab, now) {
            match kind {
                DialogKind::Print => {
                    if let Some(b) = self.backend.as_mut() {
                        b.show_print(tab, popup);
                    }
                    return vec![];
                }
                // The picker was taken while the page was still the agent's (the backend had not heard yet), or it was a
                // file system picker, which is always refused: the browser's own is allowed now, for the next click.
                DialogKind::File => {
                    self.sync_native_ui();
                    if let Some(t) = self.tabs.get_mut(tab) {
                        t.notice = FILE_AGAIN.to_string();
                    }
                    return vec![WebOut::Changed];
                }
                _ => {}
            }
        }
        self.withheld_told(tab, kind, site)
    }

    /// Tells what Flare kept from the page of `tab`: the agent that has the page (its call running or its navigation
    /// waiting ends with it, else its next look is told), and the person on the panel's line.
    fn withheld_told(&mut self, tab: &str, kind: DialogKind, site: &str) -> Vec<WebOut> {
        let now = self.now_ms();
        let driving = self.agent_active(tab, now);
        let Some(t) = self.tabs.get_mut(tab) else {
            return vec![];
        };
        let agent = driving || t.pending.is_some() || now < t.agent_owns_until;
        log::info!("a page's {} window was kept from it", kind.word());
        t.notice = withheld_person_words(kind, site);
        let mut out = vec![WebOut::Changed];
        if !agent {
            return out;
        }
        let words = withheld_agent_words(kind, site);
        let mut told = false;
        // A cancelled sign-in leaves its navigation to end (some ms): an agent told before that sends the page
        // somewhere at once, and the browser drops that navigation with the old one. So it is told at the end.
        let ends = kind == DialogKind::SignIn;
        if let Some(p) = t.pending.as_mut().filter(|p| ends && p.nav.is_some()) {
            if p.told.is_none() {
                p.told = Some((words.clone(), now + SIGN_IN_END_MS));
            }
            told = true;
            self.ensure_agent_timer();
        } else if let Some(p) = t.pending.take() {
            t.loading = false;
            told = true;
            out.push(WebOut::Settle {
                reply: p.reply,
                tab: tab.to_string(),
                result: Err(CtlError::new(code::UNAVAILABLE, words.clone())),
            });
        }
        if self.tabs.get(tab).is_some_and(|t| t.agent.is_some()) {
            told = true;
            self.finish_agent(
                tab,
                Err(JobError {
                    fail: Fail::Unavailable,
                    message: words.clone(),
                }),
            );
        }
        if !told && let Some(t) = self.tabs.get_mut(tab) {
            t.agent_note = Some(words);
        }
        out
    }

    /// What the backend was last told of the browser's own file picker on `tab`'s page (`web.state`).
    pub fn native_ok(&self, tab: &str) -> bool {
        self.tabs.get(tab).is_some_and(|t| t.native_ok)
    }

    /// The dialogs held on `tab`'s page now (the tests and `web.state`).
    pub fn dialogs_of(&self, tab: &str) -> Vec<PageDialog> {
        self.tabs
            .get(tab)
            .map(|t| t.dialogs.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(kind: DialogKind, message: &str) -> PageDialog {
        PageDialog {
            id: 1,
            kind,
            message: clean_dialog_text(message),
            default: String::new(),
            site: "example.com".into(),
            agent: true,
            until: 0,
            text: None,
            label: "Claude".into(),
        }
    }

    #[test]
    fn a_pages_text_comes_on_one_line_and_capped() {
        assert_eq!(
            clean_dialog_text("  Delete\n\tthis\u{7}  now? "),
            "Delete this now?"
        );
        let long = "a".repeat(DIALOG_TEXT_MAX + 50);
        let c = clean_dialog_text(&long);
        assert_eq!(c.chars().count(), DIALOG_TEXT_MAX + 3);
        assert!(c.ends_with("..."));
        assert_eq!(clean_dialog_text(""), "");
    }

    #[test]
    fn control_p_prints_with_or_without_shift_and_not_with_alt_or_meta() {
        let p = |chord: &str| {
            prints(&AgentOp::Press {
                key: flare_surfaces::agent_web::parse_key(chord).unwrap(),
            })
        };
        for chord in [
            "Control+p",
            "Control+P",
            "Control+Shift+p",
            "Control+Shift+P",
        ] {
            assert!(p(chord), "{chord}");
        }
        for chord in [
            "p",
            "Shift+P",
            "Control+Alt+p",
            "Control+Alt+Shift+p",
            "Control+Meta+p",
            "Control+s",
            "Control+Shift+s",
        ] {
            assert!(!p(chord), "{chord}");
        }
    }

    #[test]
    fn the_agent_is_told_the_kind_the_site_the_text_and_how_to_answer() {
        let w = dialog_words(&dialog(DialogKind::Confirm, "Delete \"all\"?"));
        assert!(w.contains("confirm dialog from example.com"), "{w}");
        assert!(w.contains("\"Delete 'all'?\""), "{w}");
        assert!(
            w.contains("browser_press Enter") && w.contains("Escape"),
            "{w}"
        );
        let w = dialog_words(&dialog(DialogKind::Prompt, "Name?"));
        assert!(w.contains("browser_type"), "{w}");
        let w = dialog_words(&dialog(DialogKind::Leave, ""));
        assert!(
            w.contains("leave-page dialog") && w.contains("to stay"),
            "{w}"
        );
        assert!(!w.contains(": \"\""), "{w}");
        let w = dialog_words(&dialog(DialogKind::Alert, "Saved"));
        assert!(
            w.contains("alert dialog") && w.contains("to close it"),
            "{w}"
        );
    }
}
