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
//! No window and no engine in here. The person's own program runs, with its own sign-in: nothing here reads or keeps a
//! token of a tool.

pub mod chat;
pub mod claude;
pub mod codex;
pub mod event;
pub mod handoff;
pub mod run;

pub use chat::Chat;
pub use event::{Ask, AskKind, Command, End, Event, Lost, Question, Reply, lost};
