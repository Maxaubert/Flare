//! Source scans of the chrome's accessible names (general review, ui-3; parity lines 165 and 166).
//!
//! Scan, not a runtime read, for the reason `settings_access.rs` gives: Slint exposes accessible
//! labels only through its testing backend, which replaces the platform. The sidebar's tabs,
//! its New tab button and arrow, the close question's buttons, the right-click menus and the start
//! screen must each be a named control a screen reader can read and press.

use std::fs;
use std::path::PathBuf;

fn ui(rel: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("ui")
        .join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn every_sidebar_tab_is_a_named_tab() {
    let t = squash(&ui("sidebar.slint"));
    assert!(t.contains("accessible-role: AccessibleRole.tab;"));
    assert!(
        t.contains(r#"accessible-label: root.tab.label != "" ? root.tab.label : root.tab.tip;"#)
    );
    assert!(t.contains("accessible-checked: root.tab.active;"));
    assert!(t.contains("accessible-label: root.new-tab-title;"));
    assert!(t.contains("accessible-label: root.folder-title;"));
    // Each of the three can be pressed by a screen reader, not only named.
    assert!(t.matches("accessible-action-default").count() >= 3);
}

/// Slint calls every Image an "image". The grid's would lie over the whole terminal and win the hit test, so a
/// magnifier or a screen reader under the pointer would never reach the terminal's own element (issue #70).
#[test]
fn the_grid_picture_is_no_element_of_its_own() {
    let app = squash(&ui("app.slint"));
    let (_, after) = app
        .split_once("source: root.grid-image;")
        .expect("the grid");
    let (image, _) = after.split_once('}').expect("the end of the Image");
    assert!(image.contains("accessible-role: none;"));
}

#[test]
fn the_close_questions_buttons_are_named_and_space_presses_them() {
    let d = squash(&ui("dialog.slint"));
    assert!(d.contains("accessible-role: button; accessible-label: root.label;"));
    assert!(d.contains("accessible-action-default"));
    assert!(
        d.contains(r#"if e.text == Key.Return || e.text == " " {"#),
        "Space acts like Enter on the focused button"
    );
}

#[test]
fn menu_rows_and_the_start_screen_are_named_buttons() {
    let m = squash(&ui("menus.slint"));
    assert!(m.contains("accessible-label: root.item.label;"));
    assert!(m.contains("accessible-action-default"));
    let s = squash(&ui("start.slint"));
    assert!(s.contains("accessible-label: root.name;"));
    assert!(s.contains(r#"accessible-label: "GitHub";"#));
    assert!(s.matches("accessible-action-default").count() >= 2);
    // The word is a picture of blocks: it says its name.
    assert!(s.contains(r#"accessible-role: image; accessible-label: "Flare";"#));
}

/// The Files view of the side panel: a list with its count, rows that say what they are, where they are and whether they
/// are open or picked, and can be opened by a screen reader; the filter, the switch and the way back are named.
#[test]
fn files_rows_and_the_filter_are_named() {
    let f = squash(&ui("files.slint"));
    assert!(f.contains(
        r#"accessible-role: AccessibleRole.list; accessible-label: "Files"; accessible-item-count: root.item-count;"#
    ));
    let (_, row) = f
        .split_once("accessible-role: list-item;")
        .expect("a row is a list item");
    for says in [
        r#"accessible-label: self.r.label != "" ? self.r.label : self.r.name;"#,
        "accessible-item-index: self.n;",
        "accessible-item-selected: self.picked;",
        "accessible-expandable: self.r.folder && self.r.live;",
        "accessible-expanded: self.r.open;",
        "accessible-action-default => { if (self.r.live) { root.row-clicked(self.n); } }",
    ] {
        assert!(row.contains(says), "a row lacks {says}");
    }
    assert!(f.contains(r#"accessible-role: text-input; accessible-label: "Find a file";"#));
    assert!(f.contains("accessible-role: button; accessible-label: root.words;"));
    assert!(
        squash(&ui("panel.slint")).contains(
            r#"accessible-role: button; accessible-label: "Back to the files"; accessible-action-default => { root.clicked(); }"#
        )
    );
}
