//! A script or code file the person picked itself (`PanelCtl::show_source`) inside the window controller: shown as
//! coloured text, never run, never handed to its default program, never stored, and still refused by every other way
//! to the panel.

use super::*;
use crate::openers::OpenedRecord;

/// Writes `name` in the test's folder and gives its path.
fn file(f: &Fx, name: &str, body: &str) -> String {
    let path = f.dir.path().join(name);
    std::fs::write(&path, body).unwrap(); // sync-ok: test code only
    path.to_string_lossy().into_owned()
}

fn show_source(f: &Fx, tab: &str, abs: &str) -> bool {
    let shown = f.ctl.borrow_mut().panels.show_source(tab, abs);
    f.ctl.borrow_mut().refresh();
    shown
}

/// The rows on show as their coloured pieces joined, and how many of them have more than one colour.
fn coloured(f: &Fx) -> (Vec<String>, usize) {
    let rows = f.h.comp.get_panel_code_rows();
    let mixed = rows.iter().filter(|r| r.row_count() > 1).count();
    let text = rows
        .iter()
        .map(|r| r.iter().map(|p| p.text.to_string()).collect())
        .collect();
    (text, mixed)
}

fn plain(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_panel_lines();
    rows.iter().map(|r| r.to_string()).collect()
}

#[test]
fn show_source_shows_a_script_as_text_and_opens_nothing() {
    let (f, _h, shell) = live(Opts::default());
    let id = f.ctl.borrow().front_id().unwrap();
    for name in ["run.bat", "a.ps1", "a.sh", "a.js", "a.py", "Makefile"] {
        let abs = file(&f, name, "echo \"hi\"\necho 2\n");
        assert!(show_source(&f, &id, &abs), "{name}");
        f.pump_until("the script", |f| {
            f.h.comp.get_panel_title().as_str() == name && f.h.comp.get_panel_kind() == 2
        });
        assert_eq!(plain(&f)[..2], ["echo \"hi\"", "echo 2"], "{name}");
    }
    assert!(f.openers.records().is_empty(), "{:?}", f.openers.records());
    assert!(shell.written().is_empty(), "the shell heard nothing");
    // A program is no text: nothing opens, and the panel stays as it was.
    let exe = file(&f, "tool.exe", "MZ");
    assert!(!show_source(&f, &id, &exe));
    assert_eq!(f.h.comp.get_panel_title().as_str(), "Makefile");
    assert!(f.openers.records().is_empty());
}

#[test]
fn a_script_is_coloured_with_and_without_wrap_and_a_text_file_is_not() {
    let (f, _h, _) = live(Opts::default());
    let id = f.ctl.borrow().front_id().unwrap();
    let long = format!("x = \"{}\"  # note", "word ".repeat(100));
    let abs = file(&f, "a.py", &format!("def go():\n    return 12\n{long}"));
    assert!(show_source(&f, &id, &abs));
    f.pump_until("the script", |f| f.h.comp.get_panel_kind() == 2);
    let (rows, mixed) = coloured(&f);
    assert!(rows.len() > 3, "the long line is wrapped: {rows:?}");
    assert_eq!(rows, plain(&f), "the colours change no text");
    assert!(mixed >= 2, "{rows:?}");
    // Wrap off: the rows are made again over the same colours.
    f.h.comp.invoke_panel_wrap_toggled();
    f.pump_until("the lines", |f| plain(f).len() == 3);
    let (rows, mixed) = coloured(&f);
    assert_eq!(rows, plain(&f));
    assert_eq!(mixed, 3, "{rows:?}");
    // A text file next: no colours stay behind.
    show_text(&f, "a.txt", "def go():\n    return 12");
    f.pump_until("the text", |f| {
        f.h.comp.get_panel_title().as_str() == "a.txt" && plain(f).len() == 2
    });
    assert!(coloured(&f).0.is_empty());
}

#[test]
fn a_script_on_show_is_not_written_to_panels_json() {
    let (f, _h, _) = live(Opts::default());
    let stored = f.dir.path().join("panels.json");
    let store = Arc::new(flare_surfaces::store::PanelStore::new(
        &stored,
        Duration::from_millis(30),
    ));
    f.ctl.borrow_mut().set_panel_store(store.clone());
    let a = f.ctl.borrow().front_id().unwrap();
    let b = f.ctl.borrow_mut().open_folder("C:\\b");
    f.pump();
    // Tab b holds a text file, so the store has something to write.
    let script = file(&f, "secret.py", "x = 1");
    let kept = file(&f, "kept.txt", "kept");
    assert!(show_source(&f, &b, &kept));
    assert!(show_source(&f, &a, &script));
    store.flush();
    let raw = std::fs::read_to_string(&stored).expect("the store wrote the file"); // sync-ok: test code only
    assert!(raw.contains("kept.txt"), "{raw}");
    assert!(!raw.contains("secret.py"), "{raw}");
    // The same tab with a text file is stored again.
    let note = file(&f, "note.txt", "note");
    assert!(show_source(&f, &a, &note));
    store.flush();
    let raw = std::fs::read_to_string(&stored).unwrap(); // sync-ok: test code only
    assert!(raw.contains("note.txt"), "{raw}");
}

#[test]
fn a_plain_show_of_a_script_is_still_refused() {
    let (f, _h, _) = live(Opts::default());
    let id = f.ctl.borrow().front_id().unwrap();
    let abs = file(&f, "a.py", "x = 1");
    let kind = flare_surfaces::PanelKind::Text;
    assert!(!f.ctl.borrow_mut().panels.show(&id, kind.clone(), &abs));
    f.ctl.borrow_mut().show_preview_asked(&id, kind, &abs, None);
    f.pump();
    assert!(!f.h.comp.get_panel_open());
    // A script on show does not open the way for the next one: only its own pick does.
    assert!(show_source(&f, &id, &abs));
    let other = file(&f, "b.py", "x = 2");
    let kind = flare_surfaces::PanelKind::Text;
    assert!(!f.ctl.borrow_mut().panels.show(&id, kind, &other));
    assert!(f.openers.records().is_empty());
}

#[test]
fn a_script_that_became_something_else_is_not_read() {
    // The name is asked again when the file is read: a folder in its place is no text.
    let (f, _h, _) = live(Opts::default());
    let id = f.ctl.borrow().front_id().unwrap();
    let dir = f.dir.path().join("dir.py");
    std::fs::create_dir(&dir).unwrap(); // sync-ok: test code only
    assert!(show_source(&f, &id, &dir.to_string_lossy()));
    f.pump_until("the refusal", |f| {
        f.h.comp.get_panel_note().as_str().contains("not allowed")
    });
    assert!(plain(&f).is_empty());
}

#[test]
fn open_in_on_a_script_shows_it_in_its_folder() {
    let (f, _h, _) = live(Opts::default());
    let id = f.ctl.borrow().front_id().unwrap();
    let abs = file(&f, "run.bat", "echo hi");
    assert!(show_source(&f, &id, &abs));
    f.pump_until("the script", |f| f.h.comp.get_panel_kind() == 2);
    let label = f.h.comp.get_panel_open_in();
    assert!(label.as_str().starts_with("Show in "), "{label}");
    f.h.comp.invoke_panel_open_in_clicked();
    f.pump_until("the folder", |f| !f.openers.records().is_empty());
    match f.openers.records().as_slice() {
        [OpenedRecord::Reveal(p)] => assert!(p.ends_with("run.bat"), "{p}"),
        other => panic!("{other:?}"),
    }
}
