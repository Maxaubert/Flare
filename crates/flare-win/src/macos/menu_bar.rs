//! The Mac menu bar (port phase 3, step 2): builds the `NSMenu` main menu from a `menu_spec` list
//! and hands the app's own items to one callback by their tag.
//!
//! Every app item targets one small `FlareMenuTarget` object, whose `flareMenuItem:` reads the
//! item's tag and calls the handler `install` was given. Standard items (Hide, Minimize, Bring All
//! to Front) send their AppKit action up the responder chain with no target, as Cocoa apps do.
//! The App menu gets the Services submenu, the Window and Help menus are registered with
//! `NSApplication`, so the system adds the window list and its help search there.
//!
//! The menu replaces winit's default one: `install` runs once the window exists, after winit has
//! set its own at launch. A key equivalent is handled by the menu before the window sees the key,
//! so each app item's key is the same Cmd chord the keymap answers to (`flare::mac_menu`), and the
//! handler acts as that key press would. It also hears whether that key is repeating (held down), so
//! an item that acts once does not act again.
//!
//! Calls refuse (false, none) off the main thread.

use crate::menu_spec::{
    Entry, ItemAction, LiveItem, MenuRole, MenuSpec, Mods, Tick, title_with_hint,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueMixed, NSControlStateValueOff, NSControlStateValueOn, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuDelegate, NSMenuItem,
};
use objc2_foundation::{NSObjectProtocol, NSString};
use std::cell::RefCell;
use std::rc::Rc;

/// What an app item calls: its tag, and whether its key equivalent came from a key held down.
pub type MenuHandler = Rc<dyn Fn(isize, bool)>;

/// A live menu's items as they are now (rule 1972); None leaves the items it shows.
pub type LiveSource = Rc<dyn Fn() -> Option<Vec<LiveItem>>>;
/// What a live item calls, with its id.
pub type LiveHandler = Rc<dyn Fn(usize)>;

thread_local! {
    static HANDLER: RefCell<Option<MenuHandler>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<MenuTarget>>> = const { RefCell::new(None) };
    static LIVE: RefCell<Option<(LiveSource, LiveHandler)>> = const { RefCell::new(None) };
    static LIVE_DELEGATE: RefCell<Option<Retained<LiveDelegate>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `MenuTarget` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FlareMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(flareMenuItem:))]
        fn flare_menu_item(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            // The handler is cloned out first: it may install a new menu, which sets the handler.
            let h = HANDLER.with(|h| h.borrow().clone());
            if let Some(h) = h {
                let app = NSApplication::sharedApplication(self.mtm());
                h(tag, is_key_repeat(app.currentEvent().as_deref()));
            }
        }

        #[unsafe(method(flareLiveItem:))]
        fn flare_live_item(&self, sender: &NSMenuItem) {
            let Ok(id) = usize::try_from(sender.tag()) else {
                return;
            };
            let h = LIVE.with(|l| l.borrow().as_ref().map(|(_, h)| h.clone()));
            if let Some(h) = h {
                h(id);
            }
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `LiveDelegate` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FlareLiveMenuDelegate"]
    struct LiveDelegate;

    unsafe impl NSObjectProtocol for LiveDelegate {}

    unsafe impl NSMenuDelegate for LiveDelegate {
        /// The menu is about to open: its items are made again from the source.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let source = LIVE.with(|l| l.borrow().as_ref().map(|(s, _)| s.clone()));
            if let Some(items) = source.and_then(|s| s())
                && let Some(mtm) = MainThreadMarker::new()
            {
                fill_live(mtm, menu, &items);
            }
        }
    }
);

impl LiveDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's plain init on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// The selector every live item sends.
pub fn live_item_selector() -> Sel {
    sel!(flareLiveItem:)
}

/// AppKit's state for a tick.
pub fn tick_state(t: Tick) -> isize {
    match t {
        Tick::Off => NSControlStateValueOff,
        Tick::On => NSControlStateValueOn,
        Tick::Mixed => NSControlStateValueMixed,
    }
}

/// Puts `items` in `menu` in place of what it holds: greyed items stay greyed (the menu does not enable its items
/// itself), a hint is the subtitle where AppKit has one (macOS 14.4) and follows the title elsewhere.
pub fn fill_live(mtm: MainThreadMarker, menu: &NSMenu, items: &[LiveItem]) {
    menu.setAutoenablesItems(false);
    menu.removeAllItems();
    let target = target(mtm);
    for i in items {
        if i.separator_before && menu.numberOfItems() > 0 {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        let action = i.id.map(|_| live_item_selector());
        // SAFETY: a menu item made on the main thread; the action is one the target answers with one object argument.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(&i.title),
                action,
                &NSString::from_str(""),
            )
        };
        if !i.hint.is_empty() {
            if item.respondsToSelector(sel!(setSubtitle:)) {
                item.setSubtitle(Some(&NSString::from_str(&i.hint)));
            } else {
                item.setTitle(&NSString::from_str(&title_with_hint(&i.title, &i.hint)));
            }
        }
        if let Some(id) = i.id {
            item.setTag(isize::try_from(id).unwrap_or(isize::MAX));
            let obj: &AnyObject = &target;
            // SAFETY: the target lives for the thread (`TARGET`), so the weak reference AppKit keeps never dangles.
            unsafe { item.setTarget(Some(obj)) };
        }
        item.setState(tick_state(i.tick));
        item.setEnabled(i.enabled);
        if !i.children.is_empty() {
            let sub = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(&i.title));
            fill_live(mtm, &sub, &i.children);
            item.setSubmenu(Some(&sub));
        }
        menu.addItem(&item);
    }
}

/// Makes the main menu's menu `title` a live one: each time it opens its items are made again from `source`, and a
/// chosen item calls `handler` with its id. One live menu per thread; a second call replaces it. False off the main
/// thread or with no such menu.
pub fn make_live(title: &str, source: LiveSource, handler: LiveHandler) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(menu) = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .and_then(|bar| bar.itemWithTitle(&NSString::from_str(title)))
        .and_then(|top| top.submenu())
    else {
        return false;
    };
    LIVE.with(|l| *l.borrow_mut() = Some((source, handler)));
    let delegate = LIVE_DELEGATE.with(|d| {
        d.borrow_mut()
            .get_or_insert_with(|| LiveDelegate::new(mtm))
            .clone()
    });
    menu.setAutoenablesItems(false);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    true
}

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's plain init on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// True for the autorepeat of a held key; false for a press, for the mouse and for no event at all.
/// The type is read first: AppKit raises when any other event is asked whether it is a repeat.
pub fn is_key_repeat(ev: Option<&NSEvent>) -> bool {
    ev.is_some_and(|e| e.r#type() == NSEventType::KeyDown && e.isARepeat())
}

/// The selector every app item sends.
pub fn app_item_selector() -> Sel {
    sel!(flareMenuItem:)
}

/// AppKit's modifier mask for a key equivalent.
pub fn modifier_mask(m: Mods) -> NSEventModifierFlags {
    let mut f = NSEventModifierFlags::empty();
    if m.cmd {
        f |= NSEventModifierFlags::Command;
    }
    if m.shift {
        f |= NSEventModifierFlags::Shift;
    }
    if m.option {
        f |= NSEventModifierFlags::Option;
    }
    if m.ctrl {
        f |= NSEventModifierFlags::Control;
    }
    f
}

/// The shared target of the app items, made once per thread.
fn target(mtm: MainThreadMarker) -> Retained<MenuTarget> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| MenuTarget::new(mtm))
            .clone()
    })
}

/// One menu of the bar, its items made from the spec. The Services submenu, when the spec has
/// one, is returned too so the app can register it.
fn build_menu(
    mtm: MainThreadMarker,
    spec: &MenuSpec,
) -> (Retained<NSMenu>, Option<Retained<NSMenu>>) {
    let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(&spec.title));
    let mut services = None;
    let target = target(mtm);
    for entry in &spec.entries {
        let item = match entry {
            Entry::Separator => NSMenuItem::separatorItem(mtm),
            Entry::Item(i) => {
                let action = match &i.action {
                    ItemAction::Tag(_) => Some(app_item_selector()),
                    ItemAction::Selector(s) => Some(Sel::register(
                        &std::ffi::CString::new(*s).unwrap_or_default(),
                    )),
                    ItemAction::Services => None,
                };
                // SAFETY: a menu item made on the main thread; the action is a selector the target
                // (or the responder chain) answers to with one object argument.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(&i.title),
                        action,
                        &NSString::from_str(&i.key),
                    )
                };
                if !i.key.is_empty() {
                    item.setKeyEquivalentModifierMask(modifier_mask(i.mods));
                }
                match &i.action {
                    ItemAction::Tag(tag) => {
                        item.setTag(*tag);
                        let obj: &AnyObject = &target;
                        // SAFETY: the target lives for the thread (`TARGET`), so the weak
                        // reference AppKit keeps never dangles.
                        unsafe { item.setTarget(Some(obj)) };
                    }
                    ItemAction::Services => {
                        let sub = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(&i.title));
                        item.setSubmenu(Some(&sub));
                        services = Some(sub);
                    }
                    ItemAction::Selector(_) => {}
                }
                item
            }
        };
        menu.addItem(&item);
    }
    (menu, services)
}

/// The whole bar: one top item per menu, each holding its submenu. The menus with a role, in spec
/// order, come back with it so the app can register them.
pub fn build(
    mtm: MainThreadMarker,
    specs: &[MenuSpec],
) -> (Retained<NSMenu>, Vec<(MenuRole, Retained<NSMenu>)>) {
    let bar = NSMenu::new(mtm);
    let mut roles = Vec::new();
    for spec in specs {
        let (menu, services) = build_menu(mtm, spec);
        let top = NSMenuItem::new(mtm);
        top.setTitle(&NSString::from_str(&spec.title));
        top.setSubmenu(Some(&menu));
        bar.addItem(&top);
        if let Some(s) = services {
            roles.push((MenuRole::Plain, s));
        }
        if spec.role != MenuRole::Plain {
            roles.push((spec.role, menu));
        }
    }
    (bar, roles)
}

/// Makes the spec the app's main menu and `handler` the receiver of its app items. False off the
/// main thread. A second call replaces both.
pub fn install(specs: &[MenuSpec], handler: MenuHandler) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    HANDLER.with(|h| *h.borrow_mut() = Some(handler));
    let (bar, roles) = build(mtm, specs);
    let app = NSApplication::sharedApplication(mtm);
    app.setMainMenu(Some(&bar));
    for (role, menu) in &roles {
        match role {
            // The Services submenu is the one Plain entry `build` hands back.
            MenuRole::Plain => app.setServicesMenu(Some(menu)),
            MenuRole::Window => app.setWindowsMenu(Some(menu)),
            MenuRole::Help => app.setHelpMenu(Some(menu)),
            MenuRole::App => {}
        }
    }
    true
}
