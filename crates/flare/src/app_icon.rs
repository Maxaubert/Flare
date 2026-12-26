//! The app icon picker's artwork and how the running app wears the pick (rules 1230 and 1231, 2026-11-13).
//!
//! The shipped icon stays the original Flare icon on both systems (the bundle's `Flare.icns`, the exe's resource 1).
//! A pick in Settings > Appearance > App icon changes only what the running app shows:
//! - macOS: `NSApplication.applicationIconImage` (the Dock and the app switcher), set at start and on every change;
//!   the original clears it, so the bundle's icon shows again. The signed bundle is never written to (setting a
//!   custom icon on `Flare.app` breaks its code signature), so Finder keeps the original.
//! - Windows: the window's big and small icons (`WM_SETICON`), set when the window has its handle, on every DPI change
//!   and on every pick. They show in the title bar and Alt+Tab. The taskbar button does not follow `WM_SETICON` while
//!   the window's id is the Start menu shortcut's: it draws the shortcut's icon. So a custom pick also gives the window
//!   its own taskbar id with no shortcut (`ship_ctl::window_aumid`, rule 1265), and the original gives it back the
//!   shortcut's id. This profile's Start menu shortcut wears the pick too: a worker points its icon at a `.ico` drawn
//!   from the pick, and back at the exe's icon for the original (`start_menu_icon`, rule 1272). The exe and the
//!   installer keep the original.
//!
//! - macOS, while Flare is closed (rule 1276): a pick is also put, as a PNG, at
//!   `~/Library/Application Support/Flare/app-icon.png` (removed for the original), and a distributed notification
//!   says so. The Dock tile plugin in `Flare.app/Contents/PlugIns` draws it on a pinned Flare, and Huddle draws it on
//!   Flare's tile. Neither writes to the signed bundle.
//!
//! The dictation widget is a tool window with no icon (off the taskbar, never in the Dock), and Settings is a tab of
//! the main window, so the main window is the only one that wears the icon.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[cfg(test)]
use flare_settings::app_icon::APP_ICONS;
use flare_settings::app_icon::{
    AppIcon, ORIGINAL, SHARED_ICON_FILE, app_icon, icon_of, on_app_icon_change,
};
use flare_settings::kv::{PrefStore, Subscription};

/// The original Flare icon (the in-app mark is the same artwork).
const ORIGINAL_SVG: &[u8] = include_bytes!("../../../assets/icon/flare-color.svg");

/// The artwork of an icon on this system: its SVG source. Liquid Glass is the owner's static vector of the Icon
/// Composer icon on macOS and #199's Windows counterpart elsewhere; an unknown id is the original.
pub fn svg(id: &str) -> &'static [u8] {
    match id {
        "liquid-glass" if cfg!(target_os = "macos") => {
            include_bytes!("../../../assets/icon/app-icons/liquid-glass.svg")
        }
        "liquid-glass" => include_bytes!("../../../assets/icon/app-icons/liquid-glass-windows.svg"),
        "high-voltage" => include_bytes!("../../../assets/icon/app-icons/high-voltage.svg"),
        "daybreak" => include_bytes!("../../../assets/icon/app-icons/daybreak.svg"),
        "hazard-reverse" => include_bytes!("../../../assets/icon/app-icons/hazard-reverse.svg"),
        "safety-orange" => include_bytes!("../../../assets/icon/app-icons/safety-orange.svg"),
        "blue-enamel" => include_bytes!("../../../assets/icon/app-icons/blue-enamel.svg"),
        "raspberry-lacquer" => {
            include_bytes!("../../../assets/icon/app-icons/raspberry-lacquer.svg")
        }
        "lemon-ink" => include_bytes!("../../../assets/icon/app-icons/lemon-ink.svg"),
        "jade-glass" => include_bytes!("../../../assets/icon/app-icons/jade-glass.svg"),
        "citrus-punch" => include_bytes!("../../../assets/icon/app-icons/citrus-punch.svg"),
        "cobalt-electric" => include_bytes!("../../../assets/icon/app-icons/cobalt-electric.svg"),
        _ => ORIGINAL_SVG,
    }
}

thread_local! {
    /// The picker's tile pictures, parsed once per thread (Slint draws them at the tile's size).
    static TILES: RefCell<HashMap<&'static str, slint::Image>> = RefCell::new(HashMap::new());
}

/// The picker tile's picture of an icon: its SVG, drawn by Slint at the tile's size.
pub fn tile_image(id: &str) -> slint::Image {
    let icon = flare_settings::app_icon::icon_of(id);
    TILES.with(|t| {
        t.borrow_mut()
            .entry(icon.id)
            .or_insert_with(|| {
                slint::Image::load_from_svg_data(svg(icon.id)).unwrap_or_else(|e| {
                    log::warn!("app icon {}: {e}", icon.id);
                    slint::Image::default()
                })
            })
            .clone()
    })
}

/// An icon drawn at `px` by `px`: straight (not premultiplied) RGBA rows, top row first. None for a size of 0 or an
/// SVG that does not parse.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn render_rgba(id: &str, px: u32) -> Option<Vec<u8>> {
    let pixmap = render(id, px)?;
    let mut out = Vec::with_capacity((px * px * 4) as usize);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(out)
}

/// An icon drawn at `px` by `px` as a PNG file's bytes (what AppKit's NSImage reads).
pub fn render_png(id: &str, px: u32) -> Option<Vec<u8>> {
    render(id, px)?.encode_png().ok()
}

/// An icon as a Windows `.ico` file's bytes (rule 1272): one PNG image per size of
/// `start_menu_icon::ICO_SIZES`, smallest first, each entry naming its size (0 means 256).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn render_ico(id: &str) -> Option<Vec<u8>> {
    let sizes = crate::start_menu_icon::ICO_SIZES;
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&px| render_png(id, px).map(|png| (px, png)))
        .collect::<Option<_>>()?;
    let count = u16::try_from(images.len()).ok()?;
    let mut out = Vec::new();
    // ICONDIR: reserved, type 1 (icon), count.
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (px, png) in &images {
        let side = if *px >= 256 { 0 } else { *px as u8 };
        // ICONDIRENTRY: width, height, colours, reserved, planes, bits, size, offset.
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&u32::try_from(png.len()).ok()?.to_le_bytes());
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_le_bytes());
        offset += png.len();
    }
    for (_, png) in images {
        out.extend_from_slice(&png);
    }
    Some(out)
}

fn render(id: &str, px: u32) -> Option<resvg::tiny_skia::Pixmap> {
    let tree = resvg::usvg::Tree::from_data(svg(id), &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let scale = (px as f32 / size.width()).min(px as f32 / size.height());
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// What wears the icon: the system in the app, a recorder in the tests.
pub trait IconPort {
    fn wear(&self, icon: &'static AppIcon);
}

/// Wears the pick in force, once per change. Nothing is done for the original at start: the bundle and the exe
/// already show it.
pub struct IconCtl {
    port: Rc<dyn IconPort>,
    worn: &'static str,
}

impl IconCtl {
    pub fn new(port: Rc<dyn IconPort>) -> Self {
        IconCtl {
            port,
            worn: ORIGINAL,
        }
    }

    /// The pick in `prefs` is worn (an unknown stored word wears the original).
    pub fn sync(&mut self, prefs: &PrefStore) {
        let want = app_icon(prefs);
        if want.id != self.worn {
            self.port.wear(want);
            self.worn = want.id;
        }
    }

    /// The id worn now.
    #[cfg(test)]
    pub fn worn(&self) -> &'static str {
        self.worn
    }
}

/// The running app's icon port.
pub struct SystemIcon;

impl IconPort for SystemIcon {
    fn wear(&self, icon: &'static AppIcon) {
        wear_system(icon.id);
    }
}

thread_local! {
    static CTL: RefCell<Option<IconCtl>> = const { RefCell::new(None) };
}

/// The shared picture's side in pixels (rule 1276): the largest Dock tile at 2x; Huddle and the Dock scale it down.
pub const SHARED_PX: u32 = 1024;

/// Puts the picture of `id` at `<support>/Flare/app-icon.png`, or removes it for the original (rule 1276). It is
/// written beside and renamed over, so a reader never sees half a file, and left alone when it already holds this
/// picture. True when the file changed.
pub fn share_in(support: &Path, id: &str) -> std::io::Result<bool> {
    let file = support.join(SHARED_ICON_FILE);
    if icon_of(id).id == ORIGINAL {
        // sync-ok: the sharer's worker (`Sharer::spawn`), never the UI thread
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        };
    }
    let png = render_png(id, SHARED_PX).ok_or_else(|| std::io::Error::other("not drawn"))?;
    // sync-ok: as above
    if std::fs::read(&file).is_ok_and(|have| have == png) {
        return Ok(false);
    }
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?; // sync-ok: as above
    let tmp = dir.join(".app-icon.png.part");
    std::fs::write(&tmp, &png)?; // sync-ok: as above
    std::fs::rename(&tmp, &file)?; // sync-ok: as above
    Ok(true)
}

/// The worker that shares the pick (rule 1276): one thread, the newest pick wins, the notification after each change.
#[derive(Clone)]
pub struct Sharer(std::sync::mpsc::Sender<&'static str>);

impl Sharer {
    /// A worker that shares into `support` and calls `changed` after each change of the file.
    pub fn spawn(support: PathBuf, changed: fn()) -> Option<Sharer> {
        let (tx, rx) = std::sync::mpsc::channel::<&'static str>();
        std::thread::Builder::new()
            .name("app-icon-share".into())
            .spawn(move || {
                // sync-ok: the worker's own thread waits for the next pick
                while let Ok(mut id) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        id = newer;
                    }
                    match share_in(&support, id) {
                        Ok(true) => changed(),
                        Ok(false) => {}
                        Err(e) => log::warn!("app icon {id}: not shared: {e}"),
                    }
                }
            })
            .map_err(|e| log::warn!("no app icon sharer: {e}"))
            .ok()?;
        Some(Sharer(tx))
    }

    pub fn share(&self, id: &'static str) {
        let _ = self.0.send(id);
    }
}

/// This run's sharer: a Mac app bundle that is not an end-to-end run (rule 1276); none elsewhere, so a dev or test
/// run never touches the real Application Support folder.
pub fn sharer_for_run(ship: &crate::ship_ctl::Ship) -> Option<Sharer> {
    if !cfg!(target_os = "macos") || !ship.bundled || ship.e2e {
        return None;
    }
    Sharer::spawn(flare_win::paths::local_app_data()?, post_shared_note)
}

/// Tells the Dock tile plugin and Huddle the shared picture changed (rule 1276).
#[cfg(target_os = "macos")]
fn post_shared_note() {
    use objc2_foundation::{NSDistributedNotificationCenter, NSString};
    let name = NSString::from_str(flare_settings::app_icon::SHARED_ICON_NOTE);
    // SAFETY: Foundation's distributed center is safe to post to from any thread; no object, no user info.
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .postNotificationName_object_userInfo_deliverImmediately(&name, None, None, true);
    }
}

#[cfg(not(target_os = "macos"))]
fn post_shared_note() {}

/// Starts the app's icon on the UI thread: wears the pick in force now and after every change. The returned listener
/// lives as long as the window. `start_menu` (Windows, an installed run) also puts the pick on this profile's Start
/// menu shortcut, on its own worker, now and after every change (rule 1272). `share` (a Mac app bundle) puts its
/// picture where the Dock tile plugin and Huddle read it, now and after every change (rule 1276).
pub fn start(
    prefs: &PrefStore,
    start_menu: Option<crate::start_menu_icon::Worker>,
    share: Option<Sharer>,
) -> Subscription {
    CTL.with(|c| {
        let mut ctl = IconCtl::new(Rc::new(SystemIcon));
        ctl.sync(prefs);
        *c.borrow_mut() = Some(ctl);
    });
    // At start too, so a shortcut an update rewrote wears the pick again.
    if let Some(w) = &start_menu {
        w.wear(app_icon(prefs).id);
    }
    // At start too: a pick made by another profile, or a file somebody removed, is put right.
    if let Some(s) = &share {
        s.share(app_icon(prefs).id);
    }
    let store = prefs.clone();
    on_app_icon_change(prefs, move || {
        if let Some(w) = &start_menu {
            w.wear(app_icon(&store).id);
        }
        if let Some(s) = &share {
            s.share(app_icon(&store).id);
        }
        let store = store.clone();
        // A change is heard on the thread that stored it; AppKit and the window are the UI thread's.
        let _ = slint::invoke_from_event_loop(move || {
            CTL.with(|c| {
                if let Some(ctl) = c.borrow_mut().as_mut() {
                    ctl.sync(&store);
                }
            });
        });
    })
}

/// Every icon id the picker offers, in its order.
#[cfg(test)]
pub fn ids() -> impl Iterator<Item = &'static str> {
    APP_ICONS.iter().map(|i| i.id)
}

// ---- the systems -------------------------------------------------------------------------------------------------

/// The Dock and app switcher size AppKit scales down from (the largest Dock tile at 2x).
#[cfg(target_os = "macos")]
const DOCK_PX: u32 = 512;

/// macOS: the app's icon image, or none for the original (the bundle's icon shows again).
#[cfg(target_os = "macos")]
fn wear_system(id: &'static str) {
    use objc2::AllocAnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("app icon: not on the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if id == ORIGINAL {
        // SAFETY: AppKit's own setter, on the main thread; nil restores the bundle's icon.
        unsafe { app.setApplicationIconImage(None) };
        return;
    }
    let Some(png) = render_png(id, DOCK_PX) else {
        log::warn!("app icon {id}: not drawn");
        return;
    };
    let data = NSData::with_bytes(&png);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        log::warn!("app icon {id}: AppKit read no image");
        return;
    };
    // SAFETY: as above; the image is retained by AppKit.
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

/// Windows: the pick is kept for the window icon, then put on the window now.
#[cfg(windows)]
fn wear_system(id: &'static str) {
    crate::ship_ctl::set_worn_icon(id);
}

/// Elsewhere (Linux builds of the tests): nothing wears an icon.
#[cfg(not(any(windows, target_os = "macos")))]
fn wear_system(_id: &'static str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_settings::app_icon::{KEY, set_app_icon_word};
    use std::cell::RefCell;

    #[derive(Default)]
    struct Recorder(RefCell<Vec<&'static str>>);

    impl IconPort for Recorder {
        fn wear(&self, icon: &'static AppIcon) {
            self.0.borrow_mut().push(icon.id);
        }
    }

    fn ctl() -> (Rc<Recorder>, IconCtl) {
        let rec = Rc::new(Recorder::default());
        let port: Rc<dyn IconPort> = rec.clone();
        (rec, IconCtl::new(port))
    }

    /// Rule 1230: a fresh profile wears the original, which the app already shows, so nothing is set at start.
    #[test]
    fn the_default_is_the_original_and_needs_nothing_at_start() {
        let prefs = PrefStore::memory();
        let (rec, mut c) = ctl();
        c.sync(&prefs);
        assert_eq!(c.worn(), ORIGINAL);
        assert!(rec.0.borrow().is_empty());
    }

    /// A stored pick is worn at start, a new pick once, the same pick never twice, and the original again on the way
    /// back (which clears the custom icon).
    #[test]
    fn a_pick_is_worn_once_and_the_original_brings_the_shipped_icon_back() {
        let prefs = PrefStore::memory();
        set_app_icon_word(&prefs, "daybreak");
        let (rec, mut c) = ctl();
        c.sync(&prefs);
        c.sync(&prefs);
        set_app_icon_word(&prefs, "liquid-glass");
        c.sync(&prefs);
        set_app_icon_word(&prefs, "original");
        c.sync(&prefs);
        assert_eq!(
            *rec.0.borrow(),
            ["daybreak", "liquid-glass", "original"],
            "each change worn once"
        );
    }

    /// Rule 1276: a pick's picture is put where the Dock tile plugin and Huddle read it, left alone when unchanged,
    /// replaced by another pick, and removed for the original, so both show the bundle's icon again.
    #[test]
    fn a_pick_is_shared_as_a_picture_and_the_original_removes_it() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join(SHARED_ICON_FILE);
        assert!(!share_in(dir.path(), ORIGINAL).expect("nothing to remove"));
        assert!(share_in(dir.path(), "daybreak").expect("shared"));
        let png = std::fs::read(&file).expect("the picture");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(
            u32::from_be_bytes(png[16..20].try_into().unwrap()),
            SHARED_PX
        );
        assert!(
            !share_in(dir.path(), "daybreak").expect("same"),
            "the same pick is not written again"
        );
        assert!(share_in(dir.path(), "jade-glass").expect("another"));
        assert_ne!(std::fs::read(&file).expect("the picture"), png);
        assert!(share_in(dir.path(), ORIGINAL).expect("removed"));
        assert!(!file.exists());
        let left: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert!(left.is_empty(), "no part file left: {left:?}");
    }

    /// Rule 1276: the Dock tile plugin reads the same file and hears the same notification Flare posts.
    #[test]
    fn the_dock_tile_plugin_reads_the_shared_picture_and_hears_the_note() {
        let source = include_str!("../../flare-cef/src/macos/FlareDockTile.m");
        assert!(source.contains(&format!(
            "@\"Library/Application Support/{SHARED_ICON_FILE}\""
        )));
        assert!(source.contains(&format!(
            "@\"{}\"",
            flare_settings::app_icon::SHARED_ICON_NOTE
        )));
    }

    /// An unknown stored word (an older or newer build's icon) wears the original.
    #[test]
    fn an_unknown_stored_icon_falls_back_to_the_original() {
        let prefs = PrefStore::memory();
        set_app_icon_word(&prefs, "jade-glass");
        let (rec, mut c) = ctl();
        c.sync(&prefs);
        prefs.set(KEY, "neon-sign");
        c.sync(&prefs);
        assert_eq!(*rec.0.borrow(), ["jade-glass", "original"]);
        assert_eq!(c.worn(), ORIGINAL);
    }

    /// Every icon's artwork parses and draws at the sizes the systems ask for: an opaque body in the middle and a
    /// transparent corner (the rounded square never fills the frame), and each design differs from the original.
    #[test]
    fn every_icon_draws_at_the_system_sizes() {
        let original = render_rgba(ORIGINAL, 32).expect("the original draws");
        for id in ids() {
            for px in [16u32, 32, 48, 256] {
                let rgba = render_rgba(id, px).unwrap_or_else(|| panic!("{id} at {px}"));
                assert_eq!(rgba.len(), (px * px * 4) as usize);
                let at = |x: u32, y: u32| {
                    let i = ((y * px + x) * 4) as usize;
                    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
                };
                assert_eq!(
                    at(px / 2, px / 2)[3],
                    255,
                    "{id} at {px}: the middle is opaque"
                );
                assert_eq!(at(0, 0)[3], 0, "{id} at {px}: the corner is clear");
            }
            if id != ORIGINAL {
                assert_ne!(
                    render_rgba(id, 32).unwrap(),
                    original,
                    "{id} is its own design"
                );
            }
        }
        let png = render_png("daybreak", 64).expect("a png");
        assert_eq!(&png[1..4], b"PNG");
    }

    /// Rule 1272: the Start menu's `.ico` holds every size from 16 to 256 as a PNG image, each entry naming its size
    /// (0 for 256) and pointing at a whole PNG inside the file.
    #[test]
    fn the_ico_holds_every_size_as_a_png() {
        let ico = render_ico("daybreak").expect("drawn");
        let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]);
        assert_eq!((u16_at(0), u16_at(2)), (0, 1), "an icon file");
        let sizes = crate::start_menu_icon::ICO_SIZES;
        assert_eq!(sizes, [16, 24, 32, 48, 64, 128, 256]);
        assert_eq!(usize::from(u16_at(4)), sizes.len());
        for (n, px) in sizes.iter().enumerate() {
            let e = 6 + 16 * n;
            let side = if *px == 256 { 0 } else { *px as u8 };
            assert_eq!((ico[e], ico[e + 1]), (side, side), "entry {n}");
            assert_eq!((u16_at(e + 4), u16_at(e + 6)), (1, 32));
            let (len, at) = (u32_at(e + 8) as usize, u32_at(e + 12) as usize);
            let png = &ico[at..at + len];
            assert_eq!(&png[1..4], b"PNG", "entry {n}");
            // The PNG's IHDR width is the entry's size.
            assert_eq!(
                u32::from_be_bytes([png[16], png[17], png[18], png[19]]),
                *px
            );
        }
        assert_ne!(render_ico("daybreak"), render_ico(ORIGINAL));
    }

    /// Liquid Glass is the static vector of the Icon Composer icon on the Mac and #199's Windows icon elsewhere; an
    /// unknown id draws the original.
    #[test]
    fn liquid_glass_has_one_artwork_per_system_and_unknown_is_the_original() {
        let glass = std::str::from_utf8(svg("liquid-glass")).unwrap();
        if cfg!(target_os = "macos") {
            assert!(glass.contains("Liquid Glass"), "{}", &glass[..200]);
        } else {
            assert!(
                glass.contains("Flare app icon (Windows)"),
                "{}",
                &glass[..200]
            );
        }
        assert_eq!(svg("nothing"), ORIGINAL_SVG);
        assert_eq!(svg(ORIGINAL), ORIGINAL_SVG);
    }
}
