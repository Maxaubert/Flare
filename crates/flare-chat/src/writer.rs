//! Who writes to a session now ([`Writers`]): the terminal, the chat, or nobody. Pure.
//!
//! Two processes on one Claude Code session lose messages with no word about it (measured 2026-12-27, 2.1.358), and
//! nothing in Claude Code stops them. So inside one Flare a session has one writer, and the next one starts only when the
//! process of the one before is really gone ([`crate::Event::Gone`], or the end of the terminal's own process). The end of
//! the chat's talk ([`crate::Event::Closed`]) is not enough: a process that the system cannot end may still write.
//!
//! 1. The chat takes the session: [`Take::Wait`], as the terminal has it. The app ends the terminal's process.
//! 2. That process is gone: [`Writers::gone`] with the terminal's ticket gives the chat's, and only now the chat starts.
//!
//! It knows nothing of a tool that runs outside this Flare.

use std::collections::HashMap;

use crate::event::Event;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Terminal,
    Chat,
}

/// One start of one process. A late word about an old process holds an old ticket, and changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Take {
    /// It writes from now on: start its process.
    Yours(Ticket),
    /// `from` writes. End its process, and start only when [`Writers::gone`] names this ticket.
    Wait { mine: Ticket, from: Side },
    /// `from` writes, and somebody waits for it already.
    Busy { from: Side },
}

#[derive(Debug, Clone, Copy)]
struct Held {
    side: Side,
    ticket: Ticket,
    next: Option<(Side, Ticket)>,
}

/// The sessions of one Flare that have a writer, by their id.
#[derive(Debug, Default)]
pub struct Writers {
    held: HashMap<String, Held>,
    tickets: u64,
}

impl Writers {
    /// `side` wants to write to `session`. A second tab of the same side is another writer too.
    pub fn take(&mut self, session: &str, side: Side) -> Take {
        self.tickets += 1;
        let ticket = Ticket(self.tickets);
        if let Some(h) = self.held.get_mut(session) {
            if h.next.is_some() {
                return Take::Busy { from: h.side };
            }
            h.next = Some((side, ticket));
            return Take::Wait {
                mine: ticket,
                from: h.side,
            };
        }
        let new = Held {
            side,
            ticket,
            next: None,
        };
        self.held.insert(session.to_string(), new);
        Take::Yours(ticket)
    }

    /// Who writes to it now. It stays the one before until that one's process is gone.
    pub fn who(&self, session: &str) -> Option<Side> {
        self.held.get(session).map(|h| h.side)
    }

    /// Whether this ticket's process may write now.
    pub fn may_write(&self, session: &str, ticket: Ticket) -> bool {
        self.held.get(session).is_some_and(|h| h.ticket == ticket)
    }

    /// The process of `ticket` is really gone, or never started. The one that waited for it writes from now on: its
    /// side and ticket, to start its process.
    pub fn gone(&mut self, ticket: Ticket) -> Option<(Side, Ticket)> {
        let session = self.session_of(ticket)?;
        let h = self.held.get_mut(&session)?;
        let Some((side, ticket)) = h.next.take() else {
            self.held.remove(&session);
            return None;
        };
        (h.side, h.ticket) = (side, ticket);
        Some((side, ticket))
    }

    /// The chat's process of `ticket` said `e`: [`Writers::gone`], once that is what it means.
    pub fn heard(&mut self, ticket: Ticket, e: &Event) -> Option<(Side, Ticket)> {
        matches!(e, Event::Gone)
            .then(|| self.gone(ticket))
            .flatten()
    }

    /// The one that waits does not want it any more. True when it did wait: the one before keeps the session, but its
    /// process may be on its way out already, so [`Writers::gone`] still comes. False for one that writes.
    pub fn no_more(&mut self, ticket: Ticket) -> bool {
        let waits = |h: &&mut Held| h.next.is_some_and(|(_, t)| t == ticket);
        match self.held.values_mut().find(waits) {
            Some(h) => {
                h.next = None;
                true
            }
            None => false,
        }
    }

    /// The process of `ticket` goes on in the session `to` ([`crate::Event::Session`]). False when another one has that
    /// session: this process must end then. Whoever waited for the old session gets it: nobody writes there now.
    pub fn moved(&mut self, ticket: Ticket, to: &str) -> (bool, Option<(Side, Ticket)>) {
        let Some(from) = self.session_of(ticket) else {
            return (false, None);
        };
        if from == to {
            return (true, None);
        }
        if self.held.contains_key(to) {
            return (false, None);
        }
        let side = self.held[&from].side;
        let next = self.gone(ticket);
        let new = Held {
            side,
            ticket,
            next: None,
        };
        self.held.insert(to.to_string(), new);
        (true, next)
    }

    fn session_of(&self, ticket: Ticket) -> Option<String> {
        let mut all = self.held.iter();
        all.find(|(_, h)| h.ticket == ticket)
            .map(|(s, _)| s.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yours(t: Take) -> Ticket {
        match t {
            Take::Yours(t) => t,
            other => panic!("{other:?}"),
        }
    }

    fn waits(t: Take) -> Ticket {
        match t {
            Take::Wait { mine, .. } => mine,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_next_one_writes_only_when_the_one_before_is_gone() {
        let mut w = Writers::default();
        assert_eq!(w.who("s"), None);
        let term = yours(w.take("s", Side::Terminal));
        let got = w.take("s", Side::Chat);
        assert!(matches!(
            got,
            Take::Wait {
                from: Side::Terminal,
                ..
            }
        ));
        let chat = waits(got);
        assert_eq!(w.who("s"), Some(Side::Terminal));
        assert!(w.may_write("s", term) && !w.may_write("s", chat));
        assert_eq!(w.gone(term), Some((Side::Chat, chat)));
        assert!(!w.may_write("s", term) && w.may_write("s", chat));
        // The same end, said again, takes nothing from the chat.
        assert_eq!(w.gone(term), None);
        assert_eq!(w.who("s"), Some(Side::Chat));
        // And back.
        let term = waits(w.take("s", Side::Terminal));
        assert_eq!(w.gone(chat), Some((Side::Terminal, term)));
        assert_eq!(w.gone(term), None);
        assert_eq!(w.who("s"), None);
    }

    #[test]
    fn the_end_of_the_talk_does_not_free_the_session() {
        let mut w = Writers::default();
        let chat = yours(w.take("s", Side::Chat));
        let term = waits(w.take("s", Side::Terminal));
        let closed = Event::Closed {
            error: Some("It did not end.".into()),
        };
        assert_eq!(w.heard(chat, &closed), None);
        assert!(w.may_write("s", chat) && !w.may_write("s", term));
        assert_eq!(w.heard(chat, &Event::Gone), Some((Side::Terminal, term)));
        assert!(w.may_write("s", term));
    }

    #[test]
    fn one_waits_at_most_and_may_give_up() {
        let mut w = Writers::default();
        let one = yours(w.take("s", Side::Chat));
        // A second chat of the same session is a second writer.
        let two = waits(w.take("s", Side::Chat));
        assert_eq!(w.take("s", Side::Terminal), Take::Busy { from: Side::Chat });
        assert!(!w.no_more(one), "it writes: only its end gives it back");
        assert!(w.no_more(two));
        assert!(!w.no_more(two));
        assert_eq!(w.gone(two), None, "it never had it");
        assert!(w.may_write("s", one));
        assert_eq!(w.gone(one), None);
        assert_eq!(w.who("s"), None);
    }

    #[test]
    fn a_session_that_goes_on_under_another_id_takes_its_writer_along() {
        let mut w = Writers::default();
        let chat = yours(w.take("a", Side::Chat));
        let other = yours(w.take("b", Side::Terminal));
        assert_eq!(w.moved(chat, "a"), (true, None));
        assert_eq!(w.moved(chat, "b"), (false, None), "somebody writes there");
        let term = waits(w.take("a", Side::Terminal));
        assert_eq!(w.moved(chat, "c"), (true, Some((Side::Terminal, term))));
        assert!(w.may_write("c", chat) && w.may_write("a", term) && w.may_write("b", other));
        assert_eq!(w.gone(chat), None);
        assert_eq!(w.moved(chat, "d"), (false, None), "it is gone");
        assert_eq!((w.who("c"), w.who("d")), (None, None));
    }
}
