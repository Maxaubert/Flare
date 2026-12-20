//! The Windows parts: the PawnIO driver client, the pipe (server and Flare's client), the service's main, the elevated
//! install and uninstall, and the UAC relaunch.

pub mod client;
pub mod driver;
pub mod elevate;
pub mod install;
pub mod pipe;
pub mod sd;
pub mod service;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

/// A NUL-ended UTF-16 copy.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// A Win32 error as text, for logs and step failures.
pub fn last_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}
