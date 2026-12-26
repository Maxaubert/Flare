//! flare-base: the small helpers the lower crates share: the known folders, who owns a loopback
//! port, atomic file writes and the debounced file. It depends on nothing of the window
//! (flare-win) or the settings (flare-settings); both give these modules on at their old paths.

pub mod atomic;
pub mod debounce;
pub mod paths;
pub mod tcp_owner;
