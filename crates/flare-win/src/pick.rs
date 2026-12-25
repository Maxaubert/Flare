//! The system's file and folder pickers, parented to the window and off the UI thread (Task 17).

use std::num::NonZeroIsize;
use std::path::{Path, PathBuf};
use std::thread;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle,
};

/// The window a picker is parented to, as an integer: its HWND on Windows, its content `NSView`'s pointer on macOS.
/// The `HasWindowHandle` below always calls it a Win32 handle, so only Windows may give it to rfd; the macOS sheet
/// ([`pick_attach`]) reads `hwnd` itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentWindow {
    pub hwnd: isize,
}

impl HasWindowHandle for ParentWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.hwnd).ok_or(HandleError::Unavailable)?;
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
        // SAFETY: the caller keeps the window alive while the picker it parents is open; the
        // picker is modal to that window and is gone before the window closes.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for ParentWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

#[derive(Clone, Debug, Default)]
pub struct PickOptions {
    pub parent: Option<ParentWindow>,
    pub default_dir: Option<PathBuf>,
    /// Where the picker opens when `default_dir` is unset or no longer a folder (a plugin zip: Downloads). Without
    /// either, Windows opens the folder it used last, which may be any folder of any app.
    pub fallback_dir: Option<PathBuf>,
    /// Set only under --e2e: the answer, with no dialog.
    pub seam: Option<String>,
}

/// The e2e seam: None when there is no seam, Some(None) for a cancel (an empty value), and
/// Some(Some(path)) for the path the seam names.
pub fn pick_seam(env: Option<&str>) -> Option<Option<PathBuf>> {
    env.map(|s| (!s.is_empty()).then(|| PathBuf::from(s)))
}

/// The folder a picker opens in: `default_dir` when it is a folder, else `fallback_dir` when it is, else None. It
/// looks at the disk through `is_dir`, so the pickers call it on their worker, never on the UI thread.
pub fn start_dir(opts: &PickOptions, is_dir: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    [opts.default_dir.as_ref(), opts.fallback_dir.as_ref()]
        .into_iter()
        .flatten()
        .find(|d| is_dir(d))
        .cloned()
}

/// Shows the folder picker without blocking the caller: a worker thread runs the dialog and calls
/// `done` with the folder, or None on a cancel. A seam answers at once with no dialog.
pub fn pick_folder(opts: PickOptions, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    if let Some(answer) = pick_seam(opts.seam.as_deref()) {
        done(answer);
        return;
    }
    thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some(parent) = &opts.parent {
            dialog = dialog.set_parent(parent);
        }
        // sync-ok: the existence check runs on this worker thread, never on the UI thread
        if let Some(dir) = start_dir(&opts, |d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        done(dialog.pick_folder());
    });
}

/// Shows the file picker for one file of the kind `filter` names (a label and its extensions, no dot), as
/// [`pick_folder`] does: on a worker, `done` with the file or None on a cancel, a seam answering at once.
pub fn pick_file(
    opts: PickOptions,
    filter: (&'static str, &'static [&'static str]),
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    pick_one(opts, Some(filter), done);
}

/// The system's Open dialog for any one file (the panel launcher's "Open a file...", rule 1386), as [`pick_file`]
/// does with no filter: on a worker, `done` with the file or None on a cancel, a seam answering at once.
pub fn pick_any_file(opts: PickOptions, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    pick_one(opts, None, done);
}

fn pick_one(
    opts: PickOptions,
    filter: Option<(&'static str, &'static [&'static str])>,
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    if let Some(answer) = pick_seam(opts.seam.as_deref()) {
        done(answer);
        return;
    }
    thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some((label, exts)) = filter {
            dialog = dialog.add_filter(label, exts);
        }
        if let Some(parent) = &opts.parent {
            dialog = dialog.set_parent(parent);
        }
        // sync-ok: the existence check runs on this worker thread, never on the UI thread
        if let Some(dir) = start_dir(&opts, |d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        done(dialog.pick_file());
    });
}

/// What [`pick_attach`] asks for: Windows has no dialog that picks files and folders together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickWhat {
    /// One file or more, of any kind.
    Files,
    /// One folder.
    Folder,
}

/// The e2e seam of [`pick_attach`]: None when there is no seam, else the paths it names with a `|` between them (none
/// at all for an empty value, which is a cancel).
fn attach_seam(env: Option<&str>) -> Option<Vec<PathBuf>> {
    env.map(|s| {
        s.split('|')
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect()
    })
}

/// The picker of the terminal's Attach rows (issue #66), without blocking the caller: `done` gets the chosen paths once,
/// none on a cancel or a failure. A seam answers at once with no dialog. On Windows a worker runs the dialog, modal to
/// the parent only, and calls `done`. On macOS it is a sheet on the parent's window, never an app-modal loop, and the
/// sheet calls `done` on the main thread; without a parent there is no window to put it on, so the worker answers none.
pub fn pick_attach(
    opts: PickOptions,
    what: PickWhat,
    done: impl FnOnce(Vec<PathBuf>) + Send + 'static,
) {
    if let Some(answer) = attach_seam(opts.seam.as_deref()) {
        done(answer);
        return;
    }
    thread::spawn(move || {
        // sync-ok: the existence check runs on this worker thread, never on the UI thread
        let dir = start_dir(&opts, |d| d.is_dir());
        #[cfg(target_os = "macos")]
        sheet::open(opts.parent, dir, what, done);
        #[cfg(not(target_os = "macos"))]
        done(attach_dialog(opts.parent, dir, what));
    });
}

/// Runs the dialog on the calling worker until the person answers it.
#[cfg(not(target_os = "macos"))]
fn attach_dialog(
    parent: Option<ParentWindow>,
    dir: Option<PathBuf>,
    what: PickWhat,
) -> Vec<PathBuf> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(parent) = &parent {
        dialog = dialog.set_parent(parent);
    }
    if let Some(dir) = dir {
        dialog = dialog.set_directory(dir);
    }
    match what {
        PickWhat::Files => dialog.pick_files().unwrap_or_default(),
        PickWhat::Folder => dialog.pick_folder().into_iter().collect(),
    }
}

/// The macOS picker as a sheet: AppKit shows it and answers later, so the main thread keeps running (rfd's blocking
/// call would run an app-modal loop there).
#[cfg(target_os = "macos")]
mod sheet {
    use std::cell::Cell;
    use std::path::PathBuf;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    use super::{ParentWindow, PickWhat};

    /// Any thread: hands the sheet to the main queue and returns.
    pub(super) fn open(
        parent: Option<ParentWindow>,
        dir: Option<PathBuf>,
        what: PickWhat,
        done: impl FnOnce(Vec<PathBuf>) + Send + 'static,
    ) {
        let Some(view) = parent.map(|p| p.hwnd).filter(|v| *v != 0) else {
            log::warn!("attach: no window to show the picker on");
            return done(Vec::new());
        };
        dispatch2::DispatchQueue::main().exec_async(move || show(view, dir, what, done));
    }

    /// Main thread: begins the sheet; its completion block gives the one answer.
    fn show(
        view: isize,
        dir: Option<PathBuf>,
        what: PickWhat,
        done: impl FnOnce(Vec<PathBuf>) + 'static,
    ) {
        let window = MainThreadMarker::new()
            .and_then(|mtm| Some((mtm, crate::ns_window::window_of(view, mtm)?)));
        let Some((mtm, window)) = window else {
            log::warn!("attach: the picker's window is gone");
            return done(Vec::new());
        };
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(what == PickWhat::Files);
        panel.setCanChooseDirectories(what == PickWhat::Folder);
        panel.setAllowsMultipleSelection(what == PickWhat::Files);
        if let Some(dir) = dir {
            // Told that it is a folder, so AppKit does not look at the disk here.
            let path = NSString::from_str(&dir.to_string_lossy());
            let url = NSURL::fileURLWithPath_isDirectory(&path, true);
            panel.setDirectoryURL(Some(&url));
        }
        // AppKit's completion block is a `Fn`: the answer is taken out of the cell, once.
        let done = Cell::new(Some(done));
        let read = panel.clone();
        let block = RcBlock::new(move |r: NSModalResponse| {
            let paths: Vec<PathBuf> = if r == NSModalResponseOK {
                read.URLs().iter().filter_map(|u| path_of(&u)).collect()
            } else {
                Vec::new()
            };
            if let Some(done) = done.take() {
                done(paths);
            }
        });
        panel.beginSheetModalForWindow_completionHandler(&window, &block);
    }

    fn path_of(url: &NSURL) -> Option<PathBuf> {
        url.path().map(|p| PathBuf::from(p.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn the_pick_seam_answers_without_a_dialog() {
        assert_eq!(pick_seam(None), None);
        assert_eq!(pick_seam(Some("")), Some(None));
        assert_eq!(pick_seam(Some("C:\\x")), Some(Some(PathBuf::from("C:\\x"))));
    }

    /// Rule 1271: a plugin zip's picker opens where the zip was last installed from while that folder is there, else
    /// in the fallback (Downloads), never in the folder Windows used last.
    #[test]
    fn the_picker_starts_in_the_remembered_folder_then_the_fallback() {
        let remembered = PathBuf::from("C:\\from");
        let downloads = PathBuf::from("C:\\Users\\me\\Downloads");
        let opts = PickOptions {
            default_dir: Some(remembered.clone()),
            fallback_dir: Some(downloads.clone()),
            ..PickOptions::default()
        };
        assert_eq!(start_dir(&opts, |_| true), Some(remembered.clone()));
        assert_eq!(
            start_dir(&opts, |d| d != remembered.as_path()),
            Some(downloads.clone()),
            "a remembered folder that is gone falls back to Downloads"
        );
        assert_eq!(start_dir(&opts, |_| false), None, "neither is there");
        let install = PickOptions {
            fallback_dir: Some(downloads.clone()),
            ..PickOptions::default()
        };
        assert_eq!(
            start_dir(&install, |_| true),
            Some(downloads),
            "Install has no remembered folder: Downloads"
        );
        assert_eq!(start_dir(&PickOptions::default(), |_| true), None);
    }

    #[test]
    fn the_start_folder_is_checked_on_the_disk() {
        let dir = std::env::temp_dir();
        let opts = PickOptions {
            default_dir: Some(dir.join("flare-no-such-folder-1271")),
            fallback_dir: Some(dir.clone()),
            ..PickOptions::default()
        };
        // sync-ok: test code only, never the app
        assert_eq!(start_dir(&opts, |d| d.is_dir()), Some(dir));
    }

    /// Rule 1386: the launcher's "Open a file..." answers from the seam under --e2e, an empty one being a cancel.
    #[test]
    fn pick_any_file_with_a_seam_calls_done_at_once() {
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        pick_any_file(
            PickOptions {
                seam: Some("C:\\x\\a.png".to_string()),
                ..PickOptions::default()
            },
            move |p| {
                let _ = tx.send(p);
            },
        );
        let got = rx.recv_timeout(Duration::from_secs(1)).expect("answered");
        assert_eq!(got, Some(PathBuf::from("C:\\x\\a.png")));
        pick_any_file(
            PickOptions {
                seam: Some(String::new()),
                ..PickOptions::default()
            },
            move |p| {
                let _ = tx2.send(p);
            },
        );
        let got = rx.recv_timeout(Duration::from_secs(1)).expect("answered");
        assert_eq!(got, None);
    }

    #[test]
    fn the_attach_seam_splits_several_paths_and_an_empty_value_is_a_cancel() {
        assert_eq!(attach_seam(None), None, "no seam: the real dialog");
        assert_eq!(attach_seam(Some("")), Some(Vec::new()));
        assert_eq!(
            attach_seam(Some("C:\\a b.txt")),
            Some(vec![PathBuf::from("C:\\a b.txt")])
        );
        assert_eq!(
            attach_seam(Some("C:\\a b.txt||/tmp/c.txt|")),
            Some(vec![
                PathBuf::from("C:\\a b.txt"),
                PathBuf::from("/tmp/c.txt")
            ]),
            "an empty part is no path"
        );
    }

    /// What `pick_attach` answers with this seam.
    fn attached(what: PickWhat, seam: &str) -> Vec<PathBuf> {
        let (tx, rx) = mpsc::channel();
        pick_attach(
            PickOptions {
                seam: Some(seam.to_string()),
                ..PickOptions::default()
            },
            what,
            move |p| {
                let _ = tx.send(p);
            },
        );
        rx.try_recv()
            .expect("answered before the call returned, with no worker")
    }

    /// Issue #66: the Attach rows answer from the seam under --e2e, an empty one being a cancel.
    #[test]
    fn pick_attach_with_a_seam_answers_at_once_with_every_path() {
        assert_eq!(
            attached(PickWhat::Files, "C:\\x\\a b.txt|C:\\x\\c.txt"),
            [
                PathBuf::from("C:\\x\\a b.txt"),
                PathBuf::from("C:\\x\\c.txt")
            ]
        );
        assert_eq!(
            attached(PickWhat::Folder, "C:\\x"),
            [PathBuf::from("C:\\x")]
        );
        assert!(attached(PickWhat::Files, "").is_empty());
        assert!(attached(PickWhat::Folder, "").is_empty());
    }

    /// Issue #66: a sheet needs a window. Without one the answer is none, and no app-modal dialog comes up instead.
    #[cfg(target_os = "macos")]
    #[test]
    fn pick_attach_without_a_window_answers_none() {
        for parent in [None, Some(ParentWindow { hwnd: 0 })] {
            let (tx, rx) = mpsc::channel();
            pick_attach(
                PickOptions {
                    parent,
                    ..PickOptions::default()
                },
                PickWhat::Files,
                move |p| {
                    let _ = tx.send(p);
                },
            );
            let got = rx.recv_timeout(Duration::from_secs(5)).expect("answered");
            assert!(got.is_empty());
        }
    }

    #[test]
    fn pick_folder_with_a_seam_calls_done_at_once() {
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        pick_folder(
            PickOptions {
                seam: Some("C:\\x".to_string()),
                ..PickOptions::default()
            },
            move |p| {
                let _ = tx.send(p);
            },
        );
        let got = rx.recv_timeout(Duration::from_secs(1)).expect("answered");
        assert_eq!(got, Some(PathBuf::from("C:\\x")));

        pick_folder(
            PickOptions {
                seam: Some(String::new()),
                ..PickOptions::default()
            },
            move |p| {
                let _ = tx2.send(p);
            },
        );
        let got = rx.recv_timeout(Duration::from_secs(1)).expect("answered");
        assert_eq!(got, None);
    }
}
