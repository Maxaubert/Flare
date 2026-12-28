//! The web panel's browser (Surfaces stage 3): WebView2 (Windows) or CEF (macOS) behind the [`WebBackend`] seam.
//!
//! `host` is the real thing: WebView2 on Windows (`host.rs`, COM), CEF on macOS (`macos/host.rs`, windowless, port
//! phase 5); `fake` is a stand-in with no browser for the panel logic's tests; `backend` is the trait and the events
//! between them and the window.

/// What the web panel's page asks the person, as sheets and a menu on the Mac window.
#[cfg(target_os = "macos")]
#[path = "macos/asks.rs"]
pub mod asks;
pub mod backend;
/// The web host tests' browser process (macOS: run inside a dev bundle by `tests/cef_macos.rs`).
#[cfg(target_os = "macos")]
#[path = "macos/probe/mod.rs"]
pub mod cef_probe;
// The browsers' lives past their host (rule 1788): closing folders and the kept web panel browser.
#[cfg_attr(not(windows), allow(dead_code))]
pub mod engines;
pub mod fake;
#[cfg(windows)]
pub mod host;
#[cfg(target_os = "macos")]
#[path = "macos/host.rs"]
pub mod host;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "stub_host.rs"]
pub mod host;
// The pop-ups' bookkeeping, the Windows and the macOS host's alike (its tests run everywhere).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod popups;
// The page script that keeps print and the file system pickers from the web panel's page (both hosts).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod page_guard;
pub mod remote;
pub mod seal;
pub mod sized;
pub mod walls;

pub use backend::*;
