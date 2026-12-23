//! `flare-session-bridge`: lets an outside assistant (a ChatGPT dot, through OpenAI's Secure MCP Tunnel) see the
//! Claude sessions in Flare, answer their questions and permission prompts, and send them messages (session bridge,
//! phase 4; design study `research/chatgpt-dots/2026-12-05-claude-session-bridge.md`). Setup: `docs/session-bridge.md`.
//!
//! One program, two roles:
//! - **The helper** (`--helper`): the "Session bridge" plugin's helper program. Flare starts it while the plugin is on,
//!   and only then, with the plugin's token (`FLARE_PLUGIN_TOKEN`, never written anywhere). It speaks Flare's channel
//!   with the plugin's grant (`tabs`, `sessions`, `input`, `process`) and serves an owner-only local pipe
//!   ([`link`]). On that pipe it takes the five bridge tools only, never a raw method ([`relay`]).
//! - **The MCP server** (`--mcp`): what the tunnel's `tunnel-client` starts. It speaks MCP on stdio ([`mcp`]) and
//!   hands each tool call to the helper over the pipe. With the plugin off there is no helper and no pipe, and every
//!   tool says the bridge is off: the plugin's switch in Flare is the bridge's on/off switch.
//!
//! Flare holds every gate (`tabs.answer`, `tabs.send`): a permission prompt gets "allow once" or "deny" only, an answer
//! lands only in the prompt that was listed, a message only in Claude's empty prompt box, and every answer and message
//! is logged in `<profile>\plugins-logs\session-bridge.actions.log`. This program checks what it can too, but never
//! relies on the caller or on ChatGPT having asked anyone.

pub mod link;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mcp;
pub mod relay;

/// The local pipe's tag: `\\.\pipe\flare-session-bridge-<hash of the user>`; on macOS the socket
/// `<per-user temp folder>/flare-ctl/local-<hash of the user>-<hash of the tag>.sock`.
pub const PIPE_TAG: &str = "session-bridge";
/// What every tool says while the helper is not running.
pub const OFF: &str = "The Flare session bridge is off. Max turns it on in Flare: Settings, Plugins, Session bridge. Nothing was done.";
