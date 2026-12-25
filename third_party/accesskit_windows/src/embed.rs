// Flare's change to accesskit_windows (see FLARE-PATCH.md): one element of the application's own, in the window's tree.

//! One element that AccessKit did not make, as the last child of a window's root.
//!
//! A window has one root provider, and AccessKit answers for it. An application that draws a control AccessKit cannot
//! describe gives it here. The controls of the AccessKit tree, their order and their events stay as they are.
//!
//! Lock rule: an [`Embedded`] is never called with the registry's lock or AccessKit's tree lock held, so it may call
//! back into this module.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};
use windows::Win32::{
    Foundation::HWND,
    UI::Accessibility::{IRawElementProviderFragment, IRawElementProviderFragmentRoot},
};

use crate::{context::Context, node::PlatformNode};

/// The application's element. UI Automation may ask from any thread.
pub trait Embedded: Send + Sync {
    /// The element, or `None` while it is not there.
    fn fragment(&self) -> Option<IRawElementProviderFragment>;
    /// Whether the element has the keyboard.
    fn has_focus(&self) -> bool;
    /// Whether the element covers this point, in screen pixels.
    fn contains(&self, x: f64, y: f64) -> bool;
    /// AccessKit has just told that the window's root has the focus. An element with the keyboard tells its own focus
    /// again, or a tool stays at the window. Called where the events are raised, so on the window's thread, and
    /// inside its window procedure too.
    fn focus_told(&self) {}
}

#[derive(Default)]
struct Entry {
    embedded: Option<Arc<dyn Embedded>>,
    /// Known once a tool has asked for the window's root.
    context: Option<Weak<Context>>,
}

/// The entries by window handle.
static REGISTRY: Mutex<BTreeMap<isize, Entry>> = Mutex::new(BTreeMap::new());

fn registry() -> MutexGuard<'static, BTreeMap<isize, Entry>> {
    REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
}

fn key(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

/// Gives the window its element, or takes it away with `None`. The entry goes with the window.
pub fn set_embedded(hwnd: HWND, embedded: Option<Arc<dyn Embedded>>) {
    let old = {
        let mut entries = registry();
        let entry = entries.entry(key(hwnd)).or_default();
        let old = std::mem::replace(&mut entry.embedded, embedded);
        if entry.embedded.is_none() && entry.context.is_none() {
            entries.remove(&key(hwnd));
        }
        old
    };
    // Outside the lock: the last reference may run the application's code.
    drop(old);
}

/// The window's root, or `None` until a tool has asked for it.
pub fn root_of(hwnd: HWND) -> Option<IRawElementProviderFragmentRoot> {
    let context = context_of(hwnd)?;
    Some(PlatformNode::current_root(&context).into_interface())
}

/// The last child AccessKit itself has under the root: the element before the embedded one.
pub fn last_child_of_root(hwnd: HWND) -> Option<IRawElementProviderFragment> {
    let context = context_of(hwnd)?;
    let child = PlatformNode::own_last_child_of_root(&context)?;
    Some(child.into_interface())
}

/// A tool asked for this window's root.
pub(crate) fn note_root(hwnd: HWND, context: &Arc<Context>) {
    let context = Arc::downgrade(context);
    let old = registry()
        .entry(key(hwnd))
        .or_default()
        .context
        .replace(context);
    drop(old);
}

/// The window is gone, or AccessKit has left it. A later window may get the same handle.
pub(crate) fn forget(hwnd: HWND) {
    let old = registry().remove(&key(hwnd));
    drop(old);
}

/// The embedded element, if it is there.
pub(crate) fn child(hwnd: HWND) -> Option<IRawElementProviderFragment> {
    embedded(hwnd)?.fragment()
}

/// The embedded element, if it has the keyboard.
pub(crate) fn focused(hwnd: HWND) -> Option<IRawElementProviderFragment> {
    let embedded = embedded(hwnd)?;
    if embedded.has_focus() {
        embedded.fragment()
    } else {
        None
    }
}

/// The embedded element, if it covers this point (screen pixels).
pub(crate) fn at_point(hwnd: HWND, x: f64, y: f64) -> Option<IRawElementProviderFragment> {
    let embedded = embedded(hwnd)?;
    if embedded.contains(x, y) {
        embedded.fragment()
    } else {
        None
    }
}

/// AccessKit told that the window's root has the focus.
pub(crate) fn focus_told(hwnd: HWND) {
    if let Some(embedded) = embedded(hwnd) {
        embedded.focus_told();
    }
}

/// A clone, so the lock is free when the caller uses it.
fn embedded(hwnd: HWND) -> Option<Arc<dyn Embedded>> {
    let entries = registry();
    entries.get(&key(hwnd))?.embedded.clone()
}

fn context_of(hwnd: HWND) -> Option<Arc<Context>> {
    let context = {
        let entries = registry();
        entries.get(&key(hwnd))?.context.clone()?
    };
    context.upgrade()
}
