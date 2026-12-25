//! The second shell's drawer on the UI thread (`crate::shell_drawer`).

use super::AppCtl;

impl AppCtl {
    /// Ctrl+Shift+J (Cmd+Shift+J on a Mac): shows or hides the front tab's second shell. The key is the app's either way.
    /// Nothing opens yet: the drawer's life and its picture come with the next parts.
    pub(crate) fn toggle_drawer(&mut self) {}
}
