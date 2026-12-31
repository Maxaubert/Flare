//! A chat with an AI tool the person has installed, with no terminal between them (docs/surfaces/chat.md).
//!
//! Taken over from the crate `fb-agents` of the same owner's app Flare Browser, at its commit 63088c6 (2026-12-27).
//! Names and shapes are kept, so a later change there can be carried over here by hand, and the other way round.
//!
//! - [`event`]: what a tool says ([`Event`]) and what the person answers ([`Reply`]), the same for every tool.
//! - [`chat`]: the chat as the page draws it, built from those events. Pure.
//! - [`claude`]: Claude Code's own words (JSON lines) to and from events. Pure.
//! - [`codex`]: Codex's own words (JSON-RPC lines), the same way. Pure.
//! - [`handoff`]: a shortened copy of a chat, for the tool that goes on with it. Pure.
//! - [`run`]: the tool's process: threads of its own, so the caller never waits for it.
//!
//! Flare's own, not in `fb-agents` (2026-12-28):
//! - [`attach`]: pictures and files that go with a message.
//! - [`step`]: what a step is, and what an edit changes. Pure.
//! - [`page`]: the page that draws a chat, and what it and the app say to each other. Pure.
//! - [`offers`]: the commands and skills of the "/" menu. Pure. (From Flare Browser's app, 2026-12-29.)
//! - [`history`]: what was said in a session before, from Claude Code's own file. It reads the disk.
//! - [`folder`]: a chat's folder, in the words that a tool takes.
//! - [`input`]: what a step was given, bounded. Pure.
//! - [`writer`]: who writes to a session now, the terminal or the chat. Pure.
//! - `tree`: a process with all that it starts, through `flare_proc`.
//!
//! No window and no engine in here. The person's own program runs, with its own sign-in: nothing here reads or keeps a
//! token of a tool.

pub mod attach;
pub mod chat;
pub mod claude;
pub mod codex;
pub mod event;
pub mod folder;
pub mod handoff;
pub mod history;
pub mod input;
pub mod offers;
pub mod page;
pub mod run;
pub mod step;
mod tree;
pub mod writer;

pub use attach::Attachments;
pub use chat::Chat;
pub use event::{
    Ask, AskKind, Command, End, Event, Lost, Mode, ModelOffer, Question, Refusal, Reply, Tokens,
    Usage, lost,
};
pub use input::Input;
