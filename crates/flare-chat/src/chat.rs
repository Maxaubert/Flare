//! The chat as the page draws it, built from a tool's [`Event`]s. Pure.

use std::collections::HashSet;

use crate::event::{Ask, AskKind, Command, End, Event, Mode, Refusal, Reply, Usage};
use crate::input::Input;
use crate::step::{Diff, Kind};

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub input: Input,
    /// What it changes, file by file.
    pub diffs: Vec<Diff>,
    /// `None` while it runs.
    pub ok: Option<bool>,
}

/// A piece of an answer. They stand in the order in which things happened.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Markdown.
    Text(String),
    /// Steps with no text between them.
    Steps(Vec<Step>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Mine {
        id: String,
        text: String,
        /// The names of the files that went with it.
        with: Vec<String>,
        /// The tool never took it: a stop or its end came first.
        unsent: bool,
    },
    Answer {
        parts: Vec<Part>,
        /// `None` while it is written.
        end: Option<End>,
        /// How long its turn took, in ms. `None` while it is written, and for an answer that a message cut in two: the
        /// time stands at the turn's last one.
        took: Option<u64>,
    },
    /// Questions the tool asked, each with the person's answer (empty: skipped). For a secret one only the word
    /// [`ANSWERED`]: the answer itself is never in here. What the tool says next is an answer of its own.
    Asked(Vec<(String, String)>),
    /// The app's own line between them ("Codex goes on from here").
    Note(String),
}

/// What stands in the chat for the answer to a secret question.
pub const ANSWERED: &str = "Answered";

/// A message that the tool never took, for the person to have back ([`Chat::take_unsent`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub id: String,
    pub text: String,
    /// The names of its files. The app knows the files by the message's id.
    pub with: Vec<String>,
}

/// What the list in the sidebar shows of a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Working,
    NeedsYou,
}

#[derive(Debug, Default)]
pub struct Chat {
    pub items: Vec<Item>,
    pub asks: Vec<Ask>,
    pub commands: Vec<Command>,
    pub session: String,
    pub model: String,
    pub mode: Option<Mode>,
    pub usage: Usage,
    /// The first words of the person's in the whole session, when `items` may not begin there.
    pub begins: Option<String>,
    /// There is more from before the first item, and it is not read yet.
    pub more: bool,
    /// The number of the first item ([`Chat::first`]).
    first: usize,
    /// The model that the person picked and the tool has not said yes to, and the last one it did.
    wanted: Option<String>,
    picked: Option<String>,
    /// The messages the tool has not taken yet, and whether a turn for one it took runs.
    sent: Vec<String>,
    /// Those it had not taken when it was stopped: it drops them (seen with 2.1.358), but may still take one.
    stopped: Vec<String>,
    /// Those of them, and of an ended process, that the person did not get back yet.
    back: Vec<String>,
    running: bool,
    /// The app's clock in ms ([`Chat::tick`]), and when the work that runs began.
    now: Option<u64>,
    began: Option<u64>,
    /// When each open question came.
    came: Vec<(String, Option<u64>)>,
}

/// What the person reads when something was refused.
fn refusal(r: &Refusal) -> String {
    // A line of ours, whatever the tool says about it.
    let short = |why: &str| {
        let one: Vec<&str> = why.split_whitespace().collect();
        let why = crate::claude::cut(&one.join(" "), 300);
        if why.is_empty() {
            String::new()
        } else {
            format!(": {why}")
        }
    };
    match r {
        Refusal::Form(of) => {
            let who = if of.is_empty() { "A tool" } else { of };
            format!("{who} sent a form. The chat cannot show forms, so it got no answer.")
        }
        Refusal::Answers => {
            "A command needed an answer that the chat cannot give, so it got a no.".into()
        }
        Refusal::Model { id, why } => {
            let id = crate::offers::model_name(id);
            format!(
                "The model {id} was refused, so the one before stays{}",
                short(why)
            )
        }
        Refusal::Mode { mode, why } => {
            let mode = crate::page::mode_name(mode);
            format!(
                "The mode {mode} was refused, so the one before stays{}",
                short(why)
            )
        }
    }
}

/// The text of an answer, without its steps.
pub fn text(parts: &[Part]) -> String {
    let all = parts.iter().filter_map(|p| match p {
        Part::Text(t) => Some(t.as_str()),
        Part::Steps(_) => None,
    });
    all.collect::<Vec<_>>().join("\n\n")
}

/// The steps of an answer, in their order.
pub fn steps(parts: &[Part]) -> impl Iterator<Item = &Step> {
    parts.iter().flat_map(|p| match p {
        Part::Text(_) => &[][..],
        Part::Steps(s) => s,
    })
}

/// The number of the first item in a chat that goes on with a session: what was said before gets the numbers under it.
const GOES_ON: usize = 1 << 30;

impl Chat {
    /// A chat in a session that has something in it. [`Chat::before`] brings that.
    pub fn goes_on() -> Chat {
        Chat {
            first: GOES_ON,
            ..Chat::default()
        }
    }

    /// The number of the first item. An item keeps its number, also when older ones come in above it.
    pub fn first(&self) -> usize {
        self.first
    }

    /// Puts what was said before above all others. A message that is here already is not taken again, nor what came after it:
    /// the chat has that as it happened. `more`: there is still more before these.
    pub fn before(&mut self, mut old: Vec<Item>, more: bool) {
        let id = |i: &Item| match i {
            Item::Mine { id, .. } if !id.is_empty() => Some(id.clone()),
            _ => None,
        };
        let here: HashSet<String> = self.items.iter().filter_map(id).collect();
        let twice = |i: &Item| id(i).is_some_and(|i| here.contains(&i));
        old.truncate(old.iter().position(twice).unwrap_or(old.len()));
        // They fit: the numbers under the first one are more than any session has messages.
        old.drain(..old.len().saturating_sub(self.first));
        self.first -= old.len();
        self.items.splice(0..0, old);
        self.more = more;
    }

    /// What time it is, in ms of any clock that only goes forward. Say it before [`Chat::sent`] and [`Chat::apply`]:
    /// without it no time is known.
    pub fn tick(&mut self, now: u64) {
        self.now = Some(now);
    }

    /// How long the work that runs has taken, in ms.
    pub fn since(&self) -> Option<u64> {
        Some(self.now?.saturating_sub(self.began?))
    }

    /// How long the question `id` has been open, in ms.
    pub fn asked(&self, id: &str) -> Option<u64> {
        let (_, came) = self.came.iter().find(|(c, _)| c == id)?;
        Some(self.now?.saturating_sub((*came)?))
    }

    /// The tool has not taken the message `id` yet.
    pub fn waits(&self, id: &str) -> bool {
        self.sent.iter().any(|s| s == id)
    }

    fn begin(&mut self) {
        self.began = self.began.or(self.now);
    }

    /// The person's message went to the tool.
    pub fn sent(&mut self, id: &str, text: &str) {
        self.sent_with(id, text, Vec::new());
    }

    /// The same, with files ([`crate::Attachments::names`]).
    pub fn sent_with(&mut self, id: &str, text: &str, with: Vec<String>) {
        self.begin();
        self.sent.push(id.to_string());
        self.items.push(Item::Mine {
            id: id.to_string(),
            text: text.to_string(),
            with,
            unsent: false,
        });
    }

    /// The person picked this model (`Run::model`). It shows at once, and goes away again when the tool refuses it.
    pub fn pick_model(&mut self, id: &str) {
        self.wanted = Some(id.to_string());
    }

    /// The id of the pick that is on, or about to be. `None`: the one that the tool was started with.
    pub fn model_pick(&self) -> Option<&str> {
        self.wanted.as_deref().or(self.picked.as_deref())
    }

    /// The messages that the tool never took and that the person did not get back yet, each once. Their text belongs in
    /// the field again: call it after each [`Event::TurnEnd`] and [`Event::Closed`].
    pub fn take_unsent(&mut self) -> Vec<Unsent> {
        let back = std::mem::take(&mut self.back);
        let all = self.items.iter().filter_map(|i| match i {
            Item::Mine { id, text, with, .. } if back.contains(id) => Some(Unsent {
                id: id.clone(),
                text: text.clone(),
                with: with.clone(),
            }),
            _ => None,
        });
        all.collect()
    }

    /// Marks the messages `ids` as not taken, or as taken after all.
    fn mark(&mut self, ids: &[String], not: bool) {
        for i in &mut self.items {
            if let Item::Mine { id, unsent, .. } = i
                && ids.contains(id)
            {
                *unsent = not;
            }
        }
        self.back.retain(|b| !ids.contains(b));
        if not {
            self.back.extend_from_slice(ids);
        }
    }

    /// The app kept the message `id` itself and gives it to nobody: it is one that was not taken. A turn that runs goes on.
    pub fn kept_back(&mut self, id: &str) {
        self.apply(Event::NotTaken(id.to_string()));
        self.stopped.retain(|s| s != id);
        if self.state() == State::Idle {
            self.began = None;
        }
    }

    pub fn note(&mut self, text: &str) {
        self.items.push(Item::Note(text.to_string()));
    }

    /// The person's reply to the question `id` went to the tool (`Run::reply` said yes). Questions stay in the chat with
    /// their answers.
    pub fn replied(&mut self, id: &str, how: &Reply) {
        let ask = self.asks.iter().find(|a| a.id == id);
        if let Some(AskKind::Questions(all)) = ask.map(|a| &a.kind) {
            let said = |n: usize, secret: bool| match how {
                Reply::Answers(a) => match a.get(n) {
                    Some(a) if secret && !a.is_empty() => ANSWERED.to_string(),
                    a => a.cloned().unwrap_or_default(),
                },
                _ => String::new(),
            };
            let all = all.iter().enumerate();
            let all = all.map(|(n, q)| (q.text.clone(), said(n, q.secret)));
            let asked = Item::Asked(all.collect());
            self.between(asked);
        }
        self.answered(id);
    }

    /// Puts `i` under what was said so far and above the messages that wait. What comes next is an answer of its own, under
    /// it.
    fn between(&mut self, i: Item) {
        let at = match self.writing() {
            Some(at) => {
                self.close(End::Done, None);
                at + 1
            }
            None => self.waits_at().unwrap_or(self.items.len()),
        };
        self.items.insert(at, i);
    }

    /// The first message that waits.
    fn waits_at(&self) -> Option<usize> {
        let waits = |i: &Item| matches!(i, Item::Mine { id, .. } if self.sent.contains(id));
        self.items.iter().position(waits)
    }

    /// The question `id` is closed. For an answer to it: [`Chat::replied`].
    pub fn answered(&mut self, id: &str) {
        self.asks.retain(|a| a.id != id);
        self.came.retain(|(c, _)| c != id);
    }

    pub fn state(&self) -> State {
        if !self.asks.is_empty() {
            State::NeedsYou
        } else if self.running || !self.sent.is_empty() || self.open() {
            // An answer that is being written is work too when no message began it: a task of its own woke it.
            State::Working
        } else {
            State::Idle
        }
    }

    pub fn apply(&mut self, e: Event) {
        match e {
            Event::Ready { session, model } => (self.session, self.model) = (session, model),
            Event::Session(id) => self.session = id,
            Event::Mode(m) => self.mode = Some(m),
            Event::Model(id) => {
                self.wanted.take_if(|w| *w == id);
                // How much the other one takes comes with its first answer.
                if self.picked.as_ref() != Some(&id) {
                    self.usage.window = None;
                }
                self.picked = Some(id);
            }
            Event::Refused(r) => {
                if let Refusal::Model { id, .. } = &r {
                    self.wanted.take_if(|w| w == id);
                }
                self.between(Item::Note(refusal(&r)));
            }
            Event::Usage(u) => {
                self.usage = Usage {
                    turn: u.turn.or(self.usage.turn),
                    ..u
                }
            }
            // The app reads what it knows of these.
            Event::Other { .. } | Event::Models(_) => {}
            Event::Commands(c) => self.commands = c,
            Event::Took(id) => {
                let before = self.sent.len() + self.stopped.len();
                self.sent.retain(|s| *s != id);
                self.stopped.retain(|s| *s != id);
                if self.sent.len() + self.stopped.len() == before {
                    return;
                }
                self.mark(std::slice::from_ref(&id), false);
                self.running = true;
                self.begin();
                // Taken into the turn that runs: what comes now answers this message, and stands under it.
                let mine = |i: &Item| matches!(i, Item::Mine { id: m, .. } if *m == id);
                let at = self.items.iter().position(mine);
                if at > self.writing() && self.writing().is_some() {
                    self.close(End::Done, None);
                }
            }
            Event::NotTaken(id) => {
                let before = self.sent.len();
                self.sent.retain(|s| *s != id);
                if self.sent.len() < before {
                    self.mark(std::slice::from_ref(&id), true);
                    self.stopped.push(id);
                }
            }
            Event::Text(t) => {
                let parts = self.answer();
                if let Some(Part::Text(had)) = parts.last_mut() {
                    had.push_str(&t);
                    return;
                }
                // A tool puts line ends between two texts, also with steps between them.
                let t = t.trim_start();
                if !t.is_empty() {
                    parts.push(Part::Text(t.to_string()));
                }
            }
            Event::Step {
                id,
                title,
                kind,
                input,
                diffs,
            } => {
                let step = Step {
                    id,
                    title,
                    kind,
                    input,
                    diffs,
                    ok: None,
                };
                let parts = self.answer();
                if let Some(Part::Steps(had)) = parts.last_mut() {
                    had.push(step);
                } else {
                    parts.push(Part::Steps(vec![step]));
                }
            }
            Event::StepDone { id, ok } => {
                let answers = self.items.iter_mut().rev().filter_map(|i| match i {
                    Item::Answer { parts, .. } => Some(parts),
                    Item::Mine { .. } | Item::Asked(_) | Item::Note(_) => None,
                });
                let steps = answers.flatten().filter_map(|p| match p {
                    Part::Steps(s) => Some(s),
                    Part::Text(_) => None,
                });
                if let Some(s) = steps.flatten().find(|s| s.id == id) {
                    s.ok = Some(ok);
                }
            }
            Event::Ask(a) => {
                self.came.push((a.id.clone(), self.now));
                self.asks.push(a);
            }
            Event::AskGone(id) => self.answered(&id),
            Event::TurnEnd(end) => {
                // The end of a stop stands above what was said after it.
                self.running |= end == End::Stopped;
                // A turn of its own (after a resume, say) that said nothing is not the answer to a message.
                if self.running || end != End::Done || self.open() {
                    self.close(end, self.since());
                    self.began = None;
                }
                self.running = false;
                // A message that waits gets a turn of its own.
                if self.sent.is_empty() {
                    self.began = None;
                } else {
                    self.begin();
                }
                self.no_asks();
            }
            Event::Closed { error } => {
                let owed = self.state() != State::Idle;
                let how = End::Failed(error.unwrap_or_default());
                let open = self.open();
                self.running = false;
                if let Some(Item::Answer {
                    parts,
                    end: Some(end @ End::Failed(_)),
                    ..
                }) = self.items.last_mut()
                    && owed
                    && parts.is_empty()
                {
                    // It said that it failed, and then ended: that is one answer.
                    *end = how;
                } else if owed || open {
                    self.close(how, self.since());
                }
                self.began = None;
                let sent = std::mem::take(&mut self.sent);
                self.mark(&sent, true);
                self.stopped.clear();
                self.no_asks();
            }
            // For who holds the session (`crate::writer`), and for who ends a quiet process.
            Event::Gone | Event::Behind(_) | Event::Why(_) | Event::Resets(_) => {}
        }
    }

    /// [`Event::Closed`] of a process whose session goes on in another one: the messages `keep` were said for that one, so
    /// they go on waiting and nobody gets them back.
    pub fn closed_before(&mut self, keep: &[String], error: Option<String>) {
        let sent = std::mem::take(&mut self.sent);
        let (kept, sent) = sent.into_iter().partition(|s| keep.contains(s));
        self.sent = sent;
        self.apply(Event::Closed { error });
        self.sent = kept;
        if !self.sent.is_empty() {
            self.begin();
        }
    }

    fn no_asks(&mut self) {
        self.asks.clear();
        self.came.clear();
    }

    /// An answer is being written.
    fn open(&self) -> bool {
        self.writing().is_some()
    }

    /// The answer that is being written, above messages that wait.
    fn writing(&self) -> Option<usize> {
        let open = |i: &Item| matches!(i, Item::Answer { end: None, .. });
        self.items.iter().rposition(open)
    }

    fn answer(&mut self) -> &mut Vec<Part> {
        self.begin();
        // A message the tool has not taken yet stands under the answer: that answer goes on, or begins, above it.
        let at = self.writing().unwrap_or_else(|| {
            // With no turn for a message, it is about all that wait (a start that failed).
            let at = self.waits_at().filter(|_| self.running);
            let at = at.unwrap_or(self.items.len());
            self.items.insert(
                at,
                Item::Answer {
                    parts: Vec::new(),
                    end: None,
                    took: None,
                },
            );
            at
        });
        match &mut self.items[at] {
            Item::Answer { parts, .. } => parts,
            Item::Mine { .. } | Item::Asked(_) | Item::Note(_) => unreachable!("`at` is an answer"),
        }
    }

    fn close(&mut self, how: End, time: Option<u64>) {
        self.answer();
        for i in self.items.iter_mut().rev() {
            if let Item::Answer { parts, end, took } = i
                && end.is_none()
            {
                for p in parts {
                    if let Part::Steps(steps) = p {
                        for s in steps.iter_mut().filter(|s| s.ok.is_none()) {
                            s.ok = Some(how == End::Done);
                        }
                    }
                }
                (*end, *took) = (Some(how), time);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::AskKind;

    fn play(c: &mut Chat, events: &[Event]) {
        events.iter().for_each(|e| c.apply(e.clone()));
    }

    fn answer(text: &str, end: Option<End>) -> Item {
        let text = Some(text).filter(|t| !t.is_empty());
        Item::Answer {
            parts: text.map(|t| Part::Text(t.into())).into_iter().collect(),
            end,
            took: None,
        }
    }

    fn step(id: &str) -> Event {
        Event::Step {
            id: id.into(),
            title: format!("Read {id}"),
            kind: Kind::Read,
            input: Input::default(),
            diffs: Vec::new(),
        }
    }

    fn not(id: &str) -> Event {
        Event::NotTaken(id.into())
    }

    fn unsent(c: &Chat) -> Vec<&str> {
        let all = c.items.iter().filter_map(|i| match i {
            Item::Mine {
                id, unsent: true, ..
            } => Some(id.as_str()),
            _ => None,
        });
        all.collect()
    }

    fn questions(all: &[(&str, bool)]) -> Event {
        let one = |(text, secret): &(&str, bool)| crate::event::Question {
            text: text.to_string(),
            secret: *secret,
            ..crate::event::Question::default()
        };
        Event::Ask(Ask {
            id: "q".into(),
            kind: AskKind::Questions(all.iter().map(one).collect()),
        })
    }

    #[test]
    fn what_was_not_taken_at_a_stop_is_marked_and_comes_back_once() {
        let mut c = Chat::default();
        c.sent("a", "One");
        play(&mut c, &[Event::Took("a".into()), Event::Text("x".into())]);
        c.sent_with("b", "Two", vec!["p.png".into()]);
        // Said after the stop: it is the next turn's, and is not given back.
        c.sent("d", "Three");
        play(&mut c, &[not("b"), Event::TurnEnd(End::Stopped)]);
        assert_eq!((unsent(&c), c.state()), (vec!["b"], State::Working));
        assert!(c.waits("d") && !c.waits("b"));
        let back = Unsent {
            id: "b".into(),
            text: "Two".into(),
            with: vec!["p.png".into()],
        };
        assert_eq!(c.take_unsent(), [back]);
        assert_eq!(c.take_unsent(), []);
        assert_eq!(c.items[1], answer("x", Some(End::Stopped)));
        play(
            &mut c,
            &[Event::Took("d".into()), Event::TurnEnd(End::Done)],
        );
        assert_eq!((unsent(&c), c.state()), (vec!["b"], State::Idle));
        // Taken after all.
        play(&mut c, &[Event::Took("b".into())]);
        assert_eq!((unsent(&c), c.state()), (vec![], State::Working));

        // Taken before anybody asked for the text: there is nothing to give back.
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(&mut c, &[not("a"), Event::Took("a".into())]);
        assert_eq!(c.take_unsent(), []);
    }

    #[test]
    fn the_end_of_a_stop_stands_above_what_was_said_after_it() {
        let mut c = Chat::default();
        c.sent("a", "One");
        c.sent("b", "Two");
        play(&mut c, &[not("a"), Event::TurnEnd(End::Stopped)]);
        assert_eq!(c.items[1], answer("", Some(End::Stopped)));
        assert!(matches!(&c.items[2], Item::Mine { id, .. } if id == "b"));
    }

    #[test]
    fn what_an_ended_process_did_not_take_comes_back_too() {
        let mut c = Chat::default();
        c.sent("a", "One");
        play(&mut c, &[Event::Took("a".into())]);
        c.sent("b", "Two");
        play(&mut c, &[Event::Closed { error: None }, Event::Gone]);
        assert_eq!((unsent(&c), c.state()), (vec!["b"], State::Idle));
        let back: Vec<String> = c.take_unsent().into_iter().map(|u| u.text).collect();
        assert_eq!(back, ["Two"]);
    }

    #[test]
    fn a_message_for_the_next_process_waits_over_the_end_of_the_one_before() {
        let mut c = Chat::default();
        c.sent("a", "One");
        play(
            &mut c,
            &[Event::Took("a".into()), Event::TurnEnd(End::Done)],
        );
        // The quiet process is on its way out when the person writes.
        let had = c.items.len();
        c.sent("b", "Two");
        c.closed_before(&["b".to_string()], Some(String::new()));
        assert_eq!((c.items.len(), c.state()), (had + 1, State::Working));
        assert!(c.waits("b") && unsent(&c).is_empty());
        assert_eq!(c.take_unsent(), []);
        // One that was for the process that ended does come back.
        c.sent("d", "Three");
        c.closed_before(&["b".to_string()], None);
        assert_eq!(unsent(&c), ["d"]);
        assert!(c.waits("b") && !c.waits("d"));
    }

    #[test]
    fn what_follows_a_question_is_an_answer_of_its_own() {
        let mut c = Chat::default();
        c.tick(1000);
        c.sent("a", "Help");
        let (took, first) = (Event::Took("a".into()), Event::Text("First.".into()));
        play(&mut c, &[took, first, questions(&[("Which?", false)])]);
        c.sent("b", "And this");
        c.replied("q", &Reply::Answers(vec!["The red".into()]));
        assert_eq!((c.state(), c.asks.len()), (State::Working, 0));
        play(&mut c, &[Event::Text("Then.".into())]);
        assert_eq!(c.items[1], answer("First.", Some(End::Done)));
        let asked = vec![("Which?".to_string(), "The red".to_string())];
        assert_eq!(c.items[2], Item::Asked(asked));
        assert_eq!(c.items[3], answer("Then.", None));
        assert!(matches!(&c.items[4], Item::Mine { id, .. } if id == "b"));
        // The turn's time stands at its last answer.
        c.tick(3000);
        play(&mut c, &[Event::TurnEnd(End::Done)]);
        let Item::Answer { took, .. } = &c.items[3] else {
            panic!("no answer");
        };
        assert_eq!(*took, Some(2000));
        // A question with nothing said before it, skipped.
        let mut c = Chat::default();
        c.sent("a", "Help");
        play(
            &mut c,
            &[Event::Took("a".into()), questions(&[("Which?", false)])],
        );
        c.replied("q", &Reply::Deny);
        let asked = vec![("Which?".to_string(), String::new())];
        assert_eq!(c.items[1..], [Item::Asked(asked)]);
    }

    #[test]
    fn the_answer_to_a_secret_question_is_nowhere_in_the_chat() {
        let mut c = Chat::default();
        c.sent("a", "Sign in");
        let all = questions(&[("Password?", true), ("Name?", false), ("Pin?", true)]);
        play(&mut c, &[Event::Took("a".into()), all]);
        let answers = ["hunter2", "Ann", ""].map(String::from).to_vec();
        c.replied("q", &Reply::Answers(answers));
        let asked = [("Password?", ANSWERED), ("Name?", "Ann"), ("Pin?", "")];
        let asked = asked.map(|(q, a)| (q.to_string(), a.to_string())).to_vec();
        assert_eq!(c.items[1], Item::Asked(asked));
        assert!(!format!("{c:?}").contains("hunter2"));
        let copy = crate::handoff::copy(&c.items).expect("a copy");
        assert!(copy.contains("Ann") && !copy.contains("hunter2"), "{copy}");
    }

    #[test]
    fn another_model_has_another_window_and_the_same_one_keeps_it() {
        let mut c = Chat::default();
        let used = Event::Usage(Usage {
            context: Some(50),
            window: Some(100),
            ..Usage::default()
        });
        play(&mut c, &[Event::Model("a".into()), used]);
        play(&mut c, &[Event::Model("a".into())]);
        assert_eq!(c.usage.window, Some(100));
        play(&mut c, &[Event::Model("b".into())]);
        assert_eq!((c.usage.context, c.usage.window), (Some(50), None));
    }

    #[test]
    fn a_refused_model_goes_back_to_the_last_one_that_was_taken() {
        let mut c = Chat::default();
        assert_eq!(c.model_pick(), None);
        c.pick_model("claude-nova-7");
        assert_eq!(c.model_pick(), Some("claude-nova-7"), "it shows at once");
        let no = |id: &str| {
            Event::Refused(Refusal::Model {
                id: id.into(),
                why: "Not\nyours".into(),
            })
        };
        play(&mut c, &[no("claude-nova-7")]);
        assert_eq!(c.model_pick(), None);
        let Some(Item::Note(n)) = c.items.last() else {
            panic!("nobody was told");
        };
        assert!(
            n.contains("model Nova 7 was") && n.ends_with(": Not yours"),
            "{n}"
        );
        c.pick_model("b");
        play(&mut c, &[Event::Model("b".into())]);
        c.pick_model("d");
        c.pick_model("e");
        // The no to one is not a no to the next.
        play(&mut c, &[no("d")]);
        assert_eq!(c.model_pick(), Some("e"));
        play(&mut c, &[no("e")]);
        assert_eq!(c.model_pick(), Some("b"));
    }

    #[test]
    fn a_refusal_in_the_middle_of_an_answer_stands_where_it_came() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(&mut c, &[Event::Took("a".into()), Event::Text("x".into())]);
        c.sent("b", "Two");
        c.apply(Event::Mode(Mode::Ask));
        play(
            &mut c,
            &[
                Event::Refused(Refusal::Form("maps".into())),
                Event::Text("y".into()),
                Event::Refused(Refusal::Mode {
                    mode: Mode::Bypass,
                    why: String::new(),
                }),
                Event::TurnEnd(End::Done),
            ],
        );
        assert_eq!(c.items[1], answer("x", Some(End::Done)));
        assert!(matches!(&c.items[2], Item::Note(n) if n.starts_with("maps sent a form.")));
        assert_eq!(c.items[3], answer("y", Some(End::Done)));
        assert!(matches!(&c.items[4], Item::Note(n) if n.contains("Full access was refused")));
        assert_eq!(c.mode, Some(Mode::Ask), "what is on stays on");
        assert!(matches!(&c.items[c.items.len() - 1], Item::Mine { id, .. } if id == "b"));
    }

    #[test]
    fn text_and_steps_stand_in_the_order_they_came() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        let t = |t: &str| Event::Text(t.into());
        let done = |id: &str, ok| Event::StepDone { id: id.into(), ok };
        play(
            &mut c,
            &[
                Event::Took("a".into()),
                t("\n\n"),
                t("I look."),
                step("1"),
                // Only line ends: no text between the two steps.
                t("\n\n"),
                step("2"),
                done("1", true),
                t("\n\nFo"),
                t("und."),
                t("\n\nMore."),
                step("3"),
                done("2", false),
                Event::TurnEnd(End::Stopped),
            ],
        );
        let Item::Answer { parts, .. } = &c.items[1] else {
            panic!("no answer");
        };
        let short: Vec<String> = parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => t.clone(),
                Part::Steps(s) => s.iter().map(|s| format!("{}{:?} ", s.id, s.ok)).collect(),
            })
            .collect();
        assert_eq!(
            short,
            [
                "I look.",
                "1Some(true) 2Some(false) ",
                "Found.\n\nMore.",
                "3Some(false) "
            ]
        );
        assert_eq!(text(parts), "I look.\n\nFound.\n\nMore.");
        assert_eq!(steps(parts).count(), 3);
    }

    #[test]
    fn a_turn_has_its_time_also_when_a_message_came_into_it() {
        let mut c = Chat::default();
        let took = |c: &Chat, n: usize| match &c.items[n] {
            Item::Answer { took, .. } => *took,
            _ => panic!("no answer"),
        };
        c.tick(1000);
        assert_eq!(c.since(), None);
        c.sent("a", "One");
        c.tick(1500);
        play(&mut c, &[Event::Took("a".into()), Event::Text("x".into())]);
        c.sent("b", "Two");
        c.tick(3000);
        play(&mut c, &[Event::Took("b".into()), Event::Text("y".into())]);
        assert_eq!(c.since(), Some(2000), "one turn");
        c.sent("d", "Three");
        assert!(c.waits("d") && !c.waits("b"));
        c.tick(4000);
        play(&mut c, &[Event::TurnEnd(End::Done)]);
        assert_eq!((took(&c, 1), took(&c, 3)), (None, Some(3000)));
        c.tick(4250);
        assert_eq!(c.since(), Some(250), "the one that waited has its own");
        play(
            &mut c,
            &[Event::Took("d".into()), Event::TurnEnd(End::Done)],
        );
        assert_eq!((took(&c, 5), c.since()), (Some(250), None));
        // No clock, no time.
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(
            &mut c,
            &[Event::Took("a".into()), Event::TurnEnd(End::Done)],
        );
        assert_eq!(took(&c, 1), None);
    }

    #[test]
    fn a_question_knows_how_long_it_is_open() {
        let mut c = Chat::default();
        c.tick(100);
        let ask = Event::Ask(Ask {
            id: "q".into(),
            kind: AskKind::Questions(Vec::new()),
        });
        play(&mut c, &[ask]);
        c.tick(700);
        assert_eq!((c.asked("q"), c.asked("r")), (Some(600), None));
        c.answered("q");
        assert_eq!(c.asked("q"), None);
    }

    #[test]
    fn a_stop_before_the_message_was_taken_ends_it() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(&mut c, &[not("a"), Event::TurnEnd(End::Stopped)]);
        assert_eq!((c.state(), c.items.len()), (State::Idle, 2));
        c.sent("b", "Again");
        assert_eq!(c.state(), State::Working);
        play(
            &mut c,
            &[Event::Took("b".into()), Event::TurnEnd(End::Done)],
        );
        assert_eq!(c.state(), State::Idle);
        // Taken after all: it works on it.
        play(&mut c, &[Event::Took("a".into())]);
        assert_eq!(c.state(), State::Working);
    }

    #[test]
    fn a_message_works_until_its_own_turn_ends() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        assert_eq!(c.state(), State::Working);
        // An empty turn before the message is taken (after a resume) answers nothing.
        play(&mut c, &[Event::TurnEnd(End::Done)]);
        assert_eq!((c.state(), c.items.len()), (State::Working, 1));
        play(
            &mut c,
            &[
                Event::Took("a".into()),
                Event::Text("Hel".into()),
                Event::Text("lo".into()),
            ],
        );
        assert_eq!(c.items[1], answer("Hello", None));
        play(&mut c, &[Event::TurnEnd(End::Done)]);
        assert_eq!(
            (c.state(), &c.items[1]),
            (State::Idle, &answer("Hello", Some(End::Done)))
        );
    }

    #[test]
    fn a_turn_that_no_message_began_is_work_while_it_writes() {
        let mut c = Chat::default();
        play(&mut c, &[Event::Text("The build is done".into())]);
        assert_eq!(c.state(), State::Working);
        play(&mut c, &[Event::TurnEnd(End::Done)]);
        assert_eq!((c.state(), c.items.len()), (State::Idle, 1));
    }

    #[test]
    fn a_question_needs_the_person_until_it_is_answered_or_gone() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        let ask = |id: &str| {
            Event::Ask(Ask {
                id: id.into(),
                kind: AskKind::Questions(Vec::new()),
            })
        };
        play(&mut c, &[Event::Took("a".into()), ask("1"), ask("2")]);
        assert_eq!(c.state(), State::NeedsYou);
        c.answered("1");
        play(&mut c, &[Event::AskGone("2".into())]);
        assert_eq!(c.state(), State::Working);
    }

    #[test]
    fn a_message_taken_into_the_running_turn_has_its_answer_under_it() {
        let mut c = Chat::default();
        c.sent("a", "One");
        play(&mut c, &[Event::Took("a".into()), Event::Text("x".into())]);
        c.sent("b", "Two");
        c.sent("d", "Three");
        play(&mut c, &[Event::Took("b".into()), Event::Text("y".into())]);
        assert_eq!(c.items[1], answer("x", Some(End::Done)));
        assert_eq!(c.items[3], answer("y", None));
        assert!(matches!(&c.items[4], Item::Mine { id, .. } if id == "d"));
        // The third one gets a turn of its own.
        play(
            &mut c,
            &[
                Event::TurnEnd(End::Done),
                Event::Took("d".into()),
                Event::Text("z".into()),
                Event::TurnEnd(End::Done),
            ],
        );
        assert_eq!(c.items[3], answer("y", Some(End::Done)));
        assert_eq!(c.items[5], answer("z", Some(End::Done)));
        assert_eq!((c.items.len(), c.state()), (6, State::Idle));
    }

    #[test]
    fn a_message_sent_meanwhile_does_not_split_the_answer() {
        let mut c = Chat::default();
        c.sent("a", "One");
        play(&mut c, &[Event::Took("a".into()), Event::Text("x".into())]);
        c.sent("b", "Two");
        play(
            &mut c,
            &[Event::Text("y".into()), Event::TurnEnd(End::Done)],
        );
        assert_eq!(c.items[1], answer("xy", Some(End::Done)));
        assert_eq!(
            (c.items.len(), c.state()),
            (3, State::Working),
            "the second one waits"
        );
    }

    #[test]
    fn a_start_that_fails_twice_over_is_one_answer() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(
            &mut c,
            &[
                Event::TurnEnd(End::Failed(String::new())),
                Event::Closed {
                    error: Some("why".into()),
                },
            ],
        );
        assert_eq!(c.items[1..], [answer("", Some(End::Failed("why".into())))]);
        assert_eq!(c.state(), State::Idle);
    }

    #[test]
    fn a_tool_that_ends_leaves_nothing_waiting() {
        let mut c = Chat::default();
        c.sent("a", "Hi");
        play(
            &mut c,
            &[
                Event::Took("a".into()),
                step("s"),
                Event::Closed {
                    error: Some("gone".into()),
                },
            ],
        );
        assert_eq!(c.state(), State::Idle);
        let Item::Answer { parts, end, .. } = &c.items[1] else {
            panic!("no answer");
        };
        assert_eq!(
            (steps(parts).next().and_then(|s| s.ok), end),
            (Some(false), &Some(End::Failed("gone".into())))
        );
        // With nothing owed, the end of the process is no news.
        let mut c = Chat::default();
        play(&mut c, &[Event::Closed { error: None }]);
        assert!(c.items.is_empty());
    }

    #[test]
    fn what_is_no_word_of_the_answer_changes_no_item() {
        use crate::event::Tokens;
        let mut c = Chat::default();
        let turn = Some(Tokens::default());
        let used = |turn, context| {
            Event::Usage(Usage {
                turn,
                context,
                window: Some(9),
            })
        };
        let other = Event::Other {
            kind: "system/new".into(),
            raw: serde_json::Value::Null,
        };
        play(
            &mut c,
            &[
                Event::Session("s".into()),
                Event::Mode(Mode::Plan),
                used(turn, Some(3)),
                used(None, Some(4)),
                other,
            ],
        );
        assert!(c.items.is_empty());
        assert_eq!(c.state(), State::Idle);
        assert_eq!((c.session.as_str(), &c.mode), ("s", &Some(Mode::Plan)));
        assert_eq!(
            (c.usage.turn, c.usage.context, c.usage.window),
            (turn, Some(4), Some(9)),
            "the last turn's numbers stay until the next one has some"
        );
    }
}
