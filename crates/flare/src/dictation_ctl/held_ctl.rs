//! "Wait, then send" in the copy that owns the tab (2026-12-15 spec, section 6): the effects of `flare_dictation::held`.
//! A hold comes from a pick in another app (through the link or this copy's own send) or from the in-tab paste (Q8).
//! A 250 ms look runs only while something is held; once a tab's question is answered its words go in on the send
//! worker, through the same checks as any send. Every end that is not a delivery copies the words once and says why in
//! the window's toast (never the widget: Max, Q6).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flare_dictation::held::{self, Delivered, Held, HoldMode, Holding, Look, Step, Why, toast};
use flare_dictation::route::{self, Deliver, PromptBox, SendDecision, SendTab};
use serde_json::json;

use super::{Bridge, Dict, DictHost, DictMsg, FarLink, TimerKey};
use flare_dictation::tape::EndKind;

/// How a held tab looks now: the hub's mark, its agent and session, and the agent's prompt box.
fn look(tabs: &[SendTab], h: &Held, host: &dyn DictHost) -> Look {
    let Some(t) = tabs.iter().find(|t| t.id == h.tab) else {
        return Look::Gone;
    };
    // What a remote tab shows without its link is old, and what is written then is dropped after a while: wait.
    match host.far_tab(&h.tab).map(|f| f.link) {
        Some(FarLink::Ended) => return Look::Ended,
        Some(FarLink::Away) => return Look::Asking,
        Some(FarLink::Up) | None => {}
    }
    if t.agent.as_deref() != Some(h.agent.as_str()) {
        return Look::Ended;
    }
    let claude = h.agent == "claude";
    if claude && t.session != h.identity {
        return Look::Ended;
    }
    if t.state.as_deref() == Some("question") {
        return Look::Asking;
    }
    // Codex and agy also wait for the end of a turn until their Enter is proven to queue (spec 5.3, `paste-working`).
    if !claude && t.state.as_deref() == Some("working") {
        return Look::Asking;
    }
    if claude {
        return match host.prompt_draft(&h.tab) {
            Some(false) => Look::Clear,
            Some(true) => Look::Draft,
            // No box to read: a question or a picker may stand where it was.
            None => Look::Asking,
        };
    }
    match host.prompt_box(&h.tab, &h.agent) {
        PromptBox::Empty => Look::Clear,
        PromptBox::Draft(_) => Look::Draft,
        PromptBox::Unread(_) => Look::Asking,
    }
}

impl Dict {
    /// The prompt box of one of this copy's tabs, read with its agent's reader.
    pub(super) fn prompt_box_of(&self, id: &str) -> PromptBox {
        let kind = self
            .host
            .send_tabs()
            .into_iter()
            .find(|t| t.id == id)
            .and_then(|t| t.agent);
        match kind {
            Some(k) => self.host.prompt_box(id, &k),
            None => PromptBox::Unread("no-agent".into()),
        }
    }

    /// Holds `text` for the asking tab `t`. True: the words are this copy's now, to deliver or to copy.
    pub(super) fn hold_words(
        &mut self,
        t: &SendTab,
        text: String,
        identity: Option<String>,
        mode: HoldMode,
    ) -> bool {
        let now = self.host.now_ms();
        let h = Held::new(
            t.id.clone(),
            t.label.clone(),
            t.agent.clone().unwrap_or_default(),
            identity,
            text,
            mode,
            now,
        );
        let how = self.holds.hold(h);
        self.host.crumb(
            "dictate-held",
            &[
                (
                    "hold",
                    json!(match &how {
                        Holding::New => "new",
                        Holding::Joined => "joined",
                        Holding::TooLong(_) => "too long",
                    }),
                ),
                ("mode", json!(format!("{mode:?}").to_lowercase())),
                ("holds", json!(self.holds.len())),
            ],
        );
        if let Holding::TooLong(words) = how {
            self.keep_words(words);
            self.flash_held(toast::TOO_LONG.into(), true);
        }
        self.sync_held_clock();
        self.show_held();
        true
    }

    /// The in-tab paste (Max, Q8): an agent that asks a question in the tab gets nothing typed; its words wait in
    /// place mode (one paste after the answer, never Enter). agy behind its gate copies them. True when the paste is
    /// taken care of here; false: paste as today (a shell, or an agent that does not ask).
    pub(super) fn hold_in_tab(&mut self, session: &str, clean: &str) -> bool {
        let tabs = self.host.send_tabs();
        let Some(t) = tabs.iter().find(|t| t.tab == session || t.id == session) else {
            return false;
        };
        if t.state.as_deref() != Some("question") {
            return false;
        }
        // The cursor is in the question's typed-answer row: the words go in there as a paste would (rule 1809).
        if self.host.question_typed_row(&t.id) {
            return false;
        }
        match route::typeable(t) {
            SendDecision::Wait(t) => {
                let identity = if t.agent.as_deref() == Some("claude") {
                    t.session.clone()
                } else {
                    None
                };
                self.hold_words(&t, clean.to_string(), identity, HoldMode::Place);
                self.paste_end = Some(EndKind::Quiet);
                true
            }
            SendDecision::No(why) if why == route::AGY_SHUT => {
                self.keep_words(clean.to_string());
                self.flash_held(toast::AGY_GATE.into(), true);
                self.paste_end = Some(EndKind::Kept);
                true
            }
            // It asks, but its words cannot be held (a Claude whose session is not known, an agent dictation does not
            // know): copied, never typed into the question (rule 1798).
            _ => {
                self.keep_words(clean.to_string());
                self.flash_held(toast::TIMEOUT.into(), true);
                self.paste_end = Some(EndKind::Kept);
                true
            }
        }
    }

    /// The 250 ms look runs only while something is held.
    fn sync_held_clock(&mut self) {
        let want = !self.holds.is_empty();
        if want == self.held_clock {
            return;
        }
        self.held_clock = want;
        if want {
            self.host.set_timer(TimerKey::Held, held::POLL_MS, true);
        } else {
            self.host.clear_timer(TimerKey::Held);
        }
    }

    /// One look at every held tab.
    pub(super) fn poll_held(&mut self) {
        let now = self.host.now_ms();
        let tabs = self.host.send_tabs();
        let host = Rc::clone(&self.host);
        let mut holds = std::mem::take(&mut self.holds);
        let steps = holds.poll(now, &mut |h| look(&tabs, h, &*host));
        self.holds = holds;
        self.run_held(steps);
    }

    fn run_held(&mut self, steps: Vec<Step>) {
        let mut copies = Vec::new();
        for s in steps {
            match s {
                Step::Deliver(h) => self.deliver_held(h),
                Step::Copy(h, why) => copies.push((h, why)),
            }
        }
        self.copy_held(copies);
        self.sync_held_clock();
        self.show_held();
    }

    /// Words that will not be delivered: one clipboard write for all of them (two writes would race), and the toast.
    fn copy_held(&mut self, copies: Vec<(Held, Why)>) {
        let Some((last, why)) = copies.last().cloned() else {
            return;
        };
        let text = copies
            .iter()
            .map(|(h, _)| h.text.as_str())
            .collect::<Vec<_>>()
            .join(held::WAITING_JOIN);
        self.host.crumb(
            "dictate-held",
            &[
                ("copied", json!(format!("{why:?}").to_lowercase())),
                ("n", json!(copies.len())),
            ],
        );
        self.keep_words(text);
        let (message, warn) = toast::copied(why, &last.label);
        if !message.is_empty() {
            self.flash_held(message, warn);
            if warn {
                self.host.flash();
            }
        }
    }

    /// The question in `h.tab` was answered: its words go in on the send worker.
    fn deliver_held(&mut self, h: Held) {
        self.host.crumb(
            "dictate-held",
            &[
                ("deliver", json!(h.agent)),
                ("chars", json!(h.text.chars().count())),
            ],
        );
        // The holds' own gate: a cancel, a switch-off or a quit closes it, so a delivery out writes nothing after it.
        let bridge = Bridge::new(
            Arc::clone(&self.post),
            Arc::clone(&self.probe),
            Arc::clone(&self.held_gate),
        );
        let bridge = match h.mode {
            HoldMode::Send => bridge,
            HoldMode::Place => bridge.placing(),
        };
        let post = Arc::clone(&self.post);
        let how = match h.mode {
            HoldMode::Send => Deliver::Send,
            HoldMode::Place => Deliver::Place,
        };
        let (tab, text, identity, round) =
            (h.tab.clone(), h.text.clone(), h.identity.clone(), h.round());
        let spawned = std::thread::Builder::new()
            .name("flare-dictation-held".into())
            .spawn(move || {
                let decision = flare_dictation::service::deliver_held(
                    &bridge,
                    &tab,
                    &text,
                    how,
                    identity.as_deref(),
                );
                post(DictMsg::Delivered {
                    tab,
                    round,
                    decision,
                });
            });
        if spawned.is_err() {
            self.on_delivered(
                &h.tab,
                round,
                SendDecision::No("the send could not start".into()),
            );
        }
    }

    /// A delivery answered.
    pub(super) fn on_delivered(&mut self, tab: &str, round: u64, decision: SendDecision) {
        let Some(h) = self
            .holds
            .get(tab)
            .filter(|h| h.delivering() && h.round() == round)
            .cloned()
        else {
            // Cancelled, switched off or quit while it was out: those words were already copied (and newer words held
            // for the tab since are not this delivery's).
            return;
        };
        let how = match &decision {
            SendDecision::Ok(_) | SendDecision::Typed(_) => Delivered::Sent,
            SendDecision::Wait(_) | SendDecision::Held(_) => Delivered::Again,
            // No process of a tab on another machine can be looked at from here: not found is not ended.
            SendDecision::No(r)
                if r.ends_with(&route::ended("")) && self.host.far_tab(tab).is_none() =>
            {
                Delivered::Ended
            }
            SendDecision::No(r) if r == "that tab has closed" => Delivered::Closed,
            SendDecision::No(_) => Delivered::Refused,
        };
        self.host.crumb(
            "dictate-held",
            &[(
                "delivered",
                json!(match &decision {
                    SendDecision::Ok(_) => "sent",
                    SendDecision::Typed(_) => "typed",
                    SendDecision::Wait(_) | SendDecision::Held(_) => "waits again",
                    SendDecision::No(_) => "refused",
                }),
            )],
        );
        if let SendDecision::No(r) = &decision {
            // The reason goes to the log only; the toast stays short (spec 4.1).
            self.host.crumb("dictate-held", &[("why", json!(r))]);
        }
        if how == Delivered::Sent {
            self.note_far(tab, &h.text);
        }
        let now = self.host.now_ms();
        let steps = self.holds.answered(tab, round, how, now);
        match &decision {
            SendDecision::Ok(_) if h.mode == HoldMode::Place => {
                self.flash_held(format!("Words placed in {}", toast::name(&h.label)), false);
            }
            SendDecision::Ok(_) => self.flash_held(toast::sent(&h.label), false),
            SendDecision::Typed(_) => {
                self.flash_held(
                    format!("Typed into {}, press Enter there", toast::name(&h.label)),
                    true,
                );
                self.host.flash();
            }
            _ => {}
        }
        self.run_held(steps);
    }

    /// Every hold ends (a cancel, a switch-off, a quit). On a quit the words are copied on this thread, within a short
    /// bound, before the window closes: no worker outlives the process.
    pub(super) fn end_holds(&mut self, why: Why) {
        // A delivery out stops here: its next look or write finds the gate closed. Its words are copied below.
        self.held_gate.store(true, Ordering::SeqCst);
        self.held_gate = Arc::new(AtomicBool::new(false));
        let steps = self.holds.end_all(why);
        if steps.is_empty() {
            return;
        }
        if why == Why::Quit {
            let text = held::HeldSends::joined(&steps);
            let ok = self.host.copy_now(&text);
            self.host.crumb(
                "dictate-held",
                &[
                    ("copied", json!("quit")),
                    ("n", json!(steps.len())),
                    ("ok", json!(ok)),
                ],
            );
            self.sync_held_clock();
            return;
        }
        let copies = steps
            .into_iter()
            .filter_map(|s| match s {
                Step::Copy(h, w) => Some((h, w)),
                Step::Deliver(_) => None,
            })
            .collect();
        self.copy_held(copies);
        self.sync_held_clock();
        self.show_held();
    }

    /// The held toast's close button: every held text is copied.
    pub fn cancel_held(&mut self) {
        self.end_holds(Why::Cancelled);
    }

    /// A short toast in the window, then the held one again (or nothing).
    pub(super) fn flash_held(&mut self, message: String, warn: bool) {
        let ms = if warn {
            toast::WARN_MS
        } else if message.starts_with("Sent to ") {
            toast::SENT_MS
        } else {
            toast::QUIET_MS
        };
        self.held_flash = Some((message, warn));
        self.host.set_timer(TimerKey::HeldNote, ms, false);
        self.show_held();
    }

    /// What the window's toast says for "Wait, then send".
    pub(super) fn show_held(&mut self) {
        let (note, close) = match &self.held_flash {
            Some((m, _)) => (m.clone(), false),
            None if !self.holds.is_empty() => (toast::held(self.holds.len()), true),
            None => (String::new(), false),
        };
        if self.view.held_note != note || self.view.held_close != close {
            self.view.held_note = note;
            self.view.held_close = close;
            self.publish_view();
        }
    }

    /// The words held now, for the tests: (tab, text).
    #[cfg_attr(not(test), allow(dead_code))] // only the tests read it
    pub fn held_now(&self) -> Vec<(String, String)> {
        self.holds
            .iter()
            .map(|h| (h.tab.clone(), h.text.clone()))
            .collect()
    }
}
