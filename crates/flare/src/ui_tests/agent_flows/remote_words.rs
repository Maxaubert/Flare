//! Dictation into a remote tab, through the real window: the real send rules, the real look at the tab's process and
//! the tab's own link end. What leaves for the host is read from the link's outbox, so a word that is counted as sent
//! and never leaves is seen here (rules 182, 224, 1650, 1798).

use flare_term::handle::RemoteIntent;
use flare_term::remote_pty::{HostStatus, LinkState, RemoteIo, RemoteLive};
use flare_win::clipboard_port::ClipboardPort;

use super::*;
use crate::dictation_ctl::fixture::WindowDict;

const SESSION: &str = "b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9";

/// Claude's question with its cursor on an option row.
const PICKER: [&str; 6] = [
    "\u{25cf} Which colour do you prefer?",
    "",
    "  \u{276f} 1. Red",
    "    2. Type something.",
    "",
    "Enter to select \u{b7} \u{2191}/\u{2193} to navigate \u{b7} Esc to cancel",
];

/// The same with its cursor in the typed-answer row.
const TYPED_ROW: [&str; 6] = [
    "\u{25cf} Which colour do you prefer?",
    "",
    "    1. Red",
    "  \u{276f} 2. Type something.",
    "",
    "enter to submit \u{b7} ctrl+g to edit in Notepad \u{b7} esc to cancel",
];

fn prompt_box() -> String {
    let rule = "\u{2500}".repeat(40);
    paint(&[&rule, "\u{276f} ", &rule])
}

/// A remote tab in front and the dictation of this window.
struct Far {
    f: Fx,
    id: String,
    live: RemoteLive,
    io: Arc<RemoteIo>,
    d: WindowDict,
    out: Vec<RemoteIntent>,
}

impl Far {
    fn new() -> Far {
        let f = Fx::new();
        let id = f.ctl.borrow_mut().open_remote("mac", "/work/p", None, true);
        f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
        f.pump_until("its handle", |f| f.ctl.borrow().handle_of(&id).is_some());
        let live = f
            .ctl
            .borrow()
            .model()
            .remote_live(&id)
            .expect("remote")
            .clone();
        live.set_link(LinkState::Live);
        let io = f.remote.made()[0].1.clone();
        let d = WindowDict::new(&f.ctl, &f.h.comp);
        Far {
            f,
            id,
            live,
            io,
            d,
            out: Vec::new(),
        }
    }

    fn says(&self, state: &str) {
        self.live.set_status(HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            session: Some(SESSION.into()),
            ..HostStatus::default()
        });
        self.f.ctl.borrow_mut().host_wake();
    }

    fn print(&self, s: &str) {
        self.io.push_output(s.as_bytes());
    }

    fn state(&self) -> Option<String> {
        let tabs = self.f.ctl.borrow().dictation_tabs();
        tabs.iter()
            .find(|t| t.id == self.id)
            .and_then(|t| t.state.clone())
    }

    fn screen_has(&self, what: &'static str) {
        let id = self.id.clone();
        self.f.pump_until(what, |f| {
            let h = f.ctl.borrow().handle_of(&id).expect("a handle");
            h.screen_rows().join("\n").contains(what)
        });
    }

    fn dictate(&mut self, text: &str) {
        let id = self.id.clone();
        self.d.dictate(&id, text);
    }

    /// The words leave at once (the tab's writer thread hands them to the link).
    fn leaves(&mut self, text: &str) {
        self.until("the words to leave", |r| !r.out.is_empty());
        self.turns(3);
        assert_eq!(std::mem::take(&mut self.out), paste(text));
    }

    /// The words wait, and nothing left for the host.
    fn waits(&mut self) {
        self.turns(8);
        assert!(self.out.is_empty(), "into the question: {:?}", self.out);
        assert_eq!(self.d.held(), 1);
    }

    fn take(&mut self) {
        self.out
            .extend(self.io.take_outgoing(Duration::ZERO).intents);
    }

    /// One turn of the window: its own work, what the delivery workers posted, a look at the held tabs.
    fn turn(&mut self) {
        self.f.step(10);
        self.d.turn();
        self.take();
        std::thread::sleep(Duration::from_millis(4));
    }

    fn until(&mut self, what: &str, cond: impl Fn(&Far) -> bool) {
        let t = Instant::now();
        while !cond(self) {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "timed out waiting for {what}; the note says {:?}, sent {:?}",
                self.d.note(),
                self.out
            );
            self.turn();
        }
    }

    fn turns(&mut self, n: usize) {
        for _ in 0..n {
            self.turn();
        }
    }

    fn copied(&self) -> Option<String> {
        self.f.clip.read_text()
    }

    /// Claude asks, by the host's word and on the mirrored screen.
    fn asks(&mut self) {
        self.says("question");
        self.print(&paint(&PICKER));
        self.screen_has("Esc to cancel");
        assert_eq!(self.state().as_deref(), Some("question"));
    }

    /// The question is answered on the host.
    fn answered(&mut self) {
        self.says("idle");
        self.print(&prompt_box());
        self.screen_has("\u{2500}\u{2500}");
        assert_ne!(self.state().as_deref(), Some("question"));
    }
}

fn paste(s: &str) -> Vec<RemoteIntent> {
    vec![RemoteIntent::Paste(s.into())]
}

/// The report: words dictated while a remote Claude asks never came, not in the question and not after it. They wait,
/// and once it is answered they leave for the host as one paste, with no Enter.
#[test]
fn words_for_an_asking_remote_claude_are_placed_after_the_answer() {
    let mut r = Far::new();
    r.asks();
    r.dictate("blue please ");
    r.waits();
    r.answered();
    r.until("the words", |r| !r.out.is_empty());
    r.until("the note", |r| r.d.note().starts_with("Words placed in "));
    r.turns(5);
    assert_eq!(r.out, paste("blue please "), "one paste, never Enter");
    assert_eq!(r.copied(), None);
    assert_eq!(r.d.held(), 0);
}

/// Rule 182: words that take an Enter with them need the system's own word for the agent, right before the Enter. The
/// host's word is seconds old, so they are copied, and the note does not say that the agent ended.
#[test]
fn a_send_with_an_enter_never_goes_by_the_hosts_word() {
    let mut r = Far::new();
    r.asks();
    let id = r.id.clone();
    r.d.pick(&id, "blue");
    r.answered();
    r.until("the copy", |r| r.copied().is_some());
    r.turns(8);
    assert_eq!(r.copied().as_deref(), Some("blue"));
    assert!(r.out.is_empty(), "{:?}", r.out);
    assert!(r.d.note().starts_with("Not sent to "), "{}", r.d.note());
}

/// Held words wait while the link is down: nothing the screen shows then is the host's, and typing kept for a link is
/// dropped after half a minute.
#[test]
fn held_words_wait_for_the_link_of_a_remote_tab() {
    let mut r = Far::new();
    r.asks();
    r.dictate("blue ");
    r.answered();
    r.live.set_link(LinkState::Down);
    r.turns(12);
    assert!(r.out.is_empty(), "{:?}", r.out);
    assert_eq!((r.d.held(), r.copied()), (1, None), "they still wait");
    r.live.set_link(LinkState::Live);
    r.until("the words", |r| !r.out.is_empty());
    assert_eq!(r.out, paste("blue "));
}

/// The tab's session ended: held words are copied, not kept for ten minutes.
#[test]
fn held_words_are_copied_when_the_remote_session_ends() {
    let mut r = Far::new();
    r.asks();
    r.dictate("blue ");
    r.live.set_link(LinkState::Ended);
    r.until("the copy", |r| r.copied().is_some());
    assert_eq!(r.copied().as_deref(), Some("blue "));
    assert!(r.d.note().ends_with("ended. Words copied."));
    assert!(r.out.is_empty());
}

/// A host too old to name the agent it runs: nothing is typed on this screen's word alone. The words are copied, and
/// the note does not say that the agent ended.
#[test]
fn a_host_that_names_no_agent_gets_nothing_typed_and_the_words_are_copied() {
    let mut r = Far::new();
    // The marks come from the program's own signals in the output.
    r.f.step(5000);
    r.print(&format!(
        "\x1b]777;flare-agent;state=working;session={SESSION}\x07"
    ));
    r.until("the agent", |r| {
        r.f.ctl
            .borrow()
            .dictation_tabs()
            .iter()
            .any(|t| t.id == r.id && t.agent.as_deref() == Some("claude") && t.session.is_some())
    });
    r.print(Q);
    r.print(&paint(&PICKER));
    r.until("the question", |r| r.state().as_deref() == Some("question"));
    r.dictate("blue ");
    assert_eq!(r.d.held(), 1);
    r.print(D);
    r.print(&prompt_box());
    r.until("the copy", |r| r.copied().is_some());
    r.turns(3);
    assert_eq!(r.copied().as_deref(), Some("blue "));
    assert!(r.out.is_empty(), "{:?}", r.out);
    let note = r.d.note();
    assert!(
        note.starts_with("Not sent to ") && note.ends_with("Words copied."),
        "{note:?}"
    );
}

/// The host's word comes 1.5 s late and an answer key here takes the mark down at once, so the mark can be down with a
/// question on the screen. The words are held all the same, and no mark is raised for it (rule 289).
#[test]
fn a_question_on_a_remote_screen_holds_the_words_before_the_mark_says_so() {
    let mut r = Far::new();
    r.says("working");
    r.print(&paint(&PICKER));
    r.screen_has("Esc to cancel");
    r.dictate("blue ");
    r.waits();
    assert!(
        !r.f.ctl.borrow().hub().question_tabs().contains(&r.id),
        "no mark comes from a mirrored screen"
    );
    r.answered();
    r.until("the words", |r| !r.out.is_empty());
    assert_eq!(r.out, paste("blue "));
}

/// Two questions in a row, the first answered with the keyboard here: the second is on the screen before the host says
/// so.
#[test]
fn words_for_the_second_of_two_remote_questions_are_held() {
    let mut r = Far::new();
    r.asks();
    r.f.ctl
        .borrow_mut()
        .hub_mut()
        .on_host_events(&[crate::tab_host::HostEvent::AnswerKey {
            id: r.id.clone(),
            key: "1".into(),
        }]);
    r.until("the mark down", |r| {
        !r.f.ctl.borrow().hub().question_tabs().contains(&r.id)
    });
    r.dictate("blue ");
    r.waits();
}

/// Rule 1809 on a remote tab: with the cursor in the typed-answer row the words go in at once.
#[test]
fn words_go_into_a_remote_questions_typed_row_at_once() {
    let mut r = Far::new();
    for state in ["question", "working"] {
        r.says(state);
        r.print(&paint(&TYPED_ROW));
        r.screen_has("ctrl+g");
        r.dictate("blue ");
        r.leaves("blue ");
        assert_eq!(r.d.held(), 0, "the host says {state}");
    }
}

/// Words for a tab whose link is not up are copied at once and the note says so: kept for the link they could be
/// dropped half a minute later, or land in a question that nobody here has seen.
#[test]
fn words_for_a_tab_with_no_link_are_copied_and_the_note_says_so() {
    let mut r = Far::new();
    r.says("idle");
    r.print(&prompt_box());
    r.screen_has("\u{2500}\u{2500}");
    r.live.set_link(LinkState::Down);
    r.dictate("blue ");
    r.until("the copy", |r| r.copied().is_some());
    assert_eq!(r.copied().as_deref(), Some("blue "));
    assert_eq!(r.d.note(), "Not connected. Words copied.");
    assert!(r.out.is_empty(), "{:?}", r.out);
    r.live.set_link(LinkState::Live);
    r.dictate("red ");
    r.leaves("red ");
}

/// What the link says it could not send is handed to dictation, which copies its own words of it and says so. A paste
/// by hand is on the clipboard already and is left alone.
#[test]
fn words_the_link_could_not_send_are_copied() {
    let mut r = Far::new();
    r.says("idle");
    r.print(&prompt_box());
    r.screen_has("\u{2500}\u{2500}");
    r.dictate("blue ");
    r.leaves("blue ");
    r.live.add_unsent(vec!["pasted by hand".into()]);
    let news = r.f.ctl.borrow().take_unsent_words();
    assert_eq!(news, [(r.id.clone(), vec!["pasted by hand".to_string()])]);
    r.d.unsent(news);
    r.turns(3);
    assert_eq!(r.copied(), None);
    r.live.add_unsent(vec!["blue ".into()]);
    let news = r.f.ctl.borrow().take_unsent_words();
    r.d.unsent(news.clone());
    r.until("the copy", |r| r.copied().is_some());
    assert_eq!(r.copied().as_deref(), Some("blue "));
    let note = r.d.note();
    assert!(note.starts_with("Not sent to "), "{note:?}");
    // Told once.
    r.f.clip.set_text("mine");
    r.d.unsent(news);
    r.turns(3);
    assert_eq!(r.copied().as_deref(), Some("mine"));
}

/// The same for words that waited for an answer: placed, given up by the link, copied.
#[test]
fn placed_words_the_link_could_not_send_are_copied() {
    let mut r = Far::new();
    r.asks();
    r.dictate("blue ");
    r.answered();
    r.until("the words", |r| !r.out.is_empty());
    r.until("the hold over", |r| r.d.held() == 0);
    r.live.add_unsent(vec!["blue ".into()]);
    let news = r.f.ctl.borrow().take_unsent_words();
    r.d.unsent(news);
    r.until("the copy", |r| r.copied().is_some());
    assert_eq!(r.copied().as_deref(), Some("blue "));
}
