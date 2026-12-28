//! The chat as the page draws it, built from a tool's [`Event`]s. Pure.

use crate::event::{Ask, Command, End, Event, Mode, Usage};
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
    },
    Answer {
        parts: Vec<Part>,
        /// `None` while it is written.
        end: Option<End>,
        /// How long its turn took, in ms. `None` while it is written, and for an answer that a message cut in two: the
        /// time stands at the turn's last one.
        took: Option<u64>,
    },
    /// The app's own line between them ("Codex goes on from here").
    Note(String),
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
    /// The messages the tool has not taken yet, and whether a turn for one it took runs.
    sent: Vec<String>,
    /// Those it had not taken when it was stopped: it drops them (seen with 2.1.358), but may still take one.
    stopped: Vec<String>,
    running: bool,
    /// The app's clock in ms ([`Chat::tick`]), and when the work that runs began.
    now: Option<u64>,
    began: Option<u64>,
    /// When each open question came.
    came: Vec<(String, Option<u64>)>,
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

impl Chat {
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
        });
    }

    pub fn note(&mut self, text: &str) {
        self.items.push(Item::Note(text.to_string()));
    }

    /// The person answered the question `id`.
    pub fn answered(&mut self, id: &str) {
        self.asks.retain(|a| a.id != id);
        self.came.retain(|(c, _)| c != id);
    }

    pub fn state(&self) -> State {
        if !self.asks.is_empty() {
            State::NeedsYou
        } else if self.running || !self.sent.is_empty() {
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
            Event::Usage(u) => {
                self.usage = Usage {
                    turn: u.turn.or(self.usage.turn),
                    ..u
                }
            }
            // The app reads what it knows of these.
            Event::Other { .. } => {}
            Event::Commands(c) => self.commands = c,
            Event::Took(id) => {
                let before = self.sent.len() + self.stopped.len();
                self.sent.retain(|s| *s != id);
                self.stopped.retain(|s| *s != id);
                if self.sent.len() + self.stopped.len() == before {
                    return;
                }
                self.running = true;
                self.begin();
                // Taken into the turn that runs: what comes now answers this message, and stands under it.
                let mine = |i: &Item| matches!(i, Item::Mine { id: m, .. } if *m == id);
                let at = self.items.iter().position(mine);
                if at > self.writing() && self.writing().is_some() {
                    self.close(End::Done, None);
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
                    Item::Mine { .. } | Item::Note(_) => None,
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
                // A turn of its own (after a resume, say) that said nothing is not the answer to a message.
                if end == End::Stopped {
                    self.stopped.append(&mut self.sent);
                }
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
                self.sent.clear();
                self.stopped.clear();
                self.no_asks();
            }
        }
    }

    fn no_asks(&mut self) {
        self.asks.clear();
        self.came.clear();
    }

    /// An answer is being written.
    fn open(&self) -> bool {
        matches!(self.items.last(), Some(Item::Answer { end: None, .. }))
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
            let waits = |i: &Item| matches!(i, Item::Mine { id, .. } if self.sent.contains(id));
            let at = self.items.iter().position(waits);
            // With no turn for a message, it is about all that wait (a start that failed).
            let at = at.filter(|_| self.running).unwrap_or(self.items.len());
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
            Item::Mine { .. } | Item::Note(_) => unreachable!("`at` is an answer"),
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
        play(&mut c, &[Event::TurnEnd(End::Stopped)]);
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
