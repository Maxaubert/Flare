//! The two rows of a tab's menu that come from the git worker: "Open pull request #N" and "Branch name". What the
//! worker read is handed to the controller as its own message; nothing here pumps after that, so the real worker of the
//! fixture (which has no git) cannot take it away again.

use slint::Model;

use super::claude_sessions_tests::{SID, idle_claude};
use super::*;
use crate::claude_sessions::MANAGE;
use crate::git_marks::{LocalGit, PrInfo, PrLink, PrState};
use crate::git_watch::{FolderGit, Snapshot};
use flare_settings::sidebar::{set_git_on, set_git_tick};
use flare_settings::tab_line::{TabLine, set_tab_line};
use flare_win::openers::REVEAL_LABEL;

const COPY_BRANCH: &str = "Branch name";

/// The sidebar with Git info on.
fn sidebar() -> Fx {
    fx_with_prefs(Opts::default(), |p| set_git_on(p, true))
}

/// A folder on `branch` (none: a detached HEAD), with an open pull request of `o/r` when `pr` names one.
fn git(branch: Option<&str>, pr: Option<u32>) -> FolderGit {
    FolderGit {
        local: Some(LocalGit {
            branch: branch.map(str::to_string),
            ..LocalGit::default()
        }),
        pr: pr.map(|number| PrInfo {
            number,
            title: "Fix the sidebar".into(),
            state: PrState::Open,
            draft: false,
            ci_failed: false,
        }),
        link: pr.map(|number| PrLink {
            owner: "o".into(),
            repo: "r".into(),
            number,
        }),
        ..Default::default()
    }
}

/// The worker read these folders.
fn read(f: &Fx, folders: &[(&str, FolderGit)]) {
    let snap: Snapshot = folders
        .iter()
        .map(|(d, g)| ((*d).to_string(), g.clone()))
        .collect();
    f.ctl.borrow_mut().on_msg(UiMsg::Git(snap));
}

/// The open menu's rows.
fn labels(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_menu_rows();
    rows.iter().map(|r| r.label.to_string()).collect()
}

/// Opens `tab`'s menu and reads its rows.
fn menu(f: &Fx, tab: &str) -> Vec<String> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    labels(f)
}

/// Picks the row `label` of the open menu.
fn pick(f: &Fx, label: &str) {
    let rows = labels(f);
    let i = rows
        .iter()
        .position(|l| l == label)
        .unwrap_or_else(|| panic!("no row {label} in {rows:?}"));
    f.h.comp.invoke_menu_picked(i32::try_from(i).unwrap());
}

/// Whether `tab`'s menu has a pull request row, and a branch row.
fn git_rows(f: &Fx, tab: &str) -> (bool, bool) {
    let rows = menu(f, tab);
    (
        rows.iter().any(|l| l.starts_with("Open pull request")),
        rows.iter().any(|l| l == COPY_BRANCH),
    )
}

#[test]
fn the_menu_opens_the_tabs_pull_request_in_the_browser() {
    let f = sidebar();
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    read(
        &f,
        &[
            ("C:\\a", git(Some("feat/x"), Some(77))),
            ("C:\\b", git(Some("feat/y"), Some(78))),
        ],
    );
    menu(&f, &ids[0]);
    pick(&f, "Open pull request #77");
    assert_eq!(f.log.borrow().urls, ["https://github.com/o/r/pull/77"]);
    assert!(!f.h.comp.get_menu_open());
}

/// The pull request row goes with the choices that ask GitHub, also while the worker still runs for the branch line and
/// an older answer is at hand.
#[test]
fn the_pull_request_row_is_there_only_when_one_is_known() {
    let f = sidebar();
    set_tab_line(&f.prefs, TabLine::Branch);
    let ids = f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let (a, b, c) = (&ids[0], &ids[1], &ids[2]);
    assert_eq!(git_rows(&f, a), (false, false), "not read yet");
    read(
        &f,
        &[
            ("C:\\a", git(Some("feat/x"), Some(77))),
            ("C:\\b", git(Some("feat/y"), None)),
        ],
    );
    assert_eq!(git_rows(&f, a), (true, true));
    assert_eq!(git_rows(&f, b), (false, true), "no pull request");
    assert_eq!(git_rows(&f, c), (false, false), "outside git");
    // One pull request tick is enough to know it.
    for id in ["git-pr", "git-fail"] {
        set_git_tick(&f.prefs, id, false);
    }
    assert_eq!(git_rows(&f, a), (true, true));
    set_git_tick(&f.prefs, "git-merged", false);
    assert_eq!(git_rows(&f, a), (false, true), "no pull request tick");
    set_git_tick(&f.prefs, "git-pr", true);
    assert_eq!(git_rows(&f, a), (true, true));
    set_git_on(&f.prefs, false);
    assert_eq!(git_rows(&f, a), (false, true), "Git info off");
    // No branch line either: nothing is read.
    set_tab_line(&f.prefs, TabLine::Path);
    f.ctl.borrow_mut().refresh();
    assert_eq!(git_rows(&f, a), (false, false), "both off");
}

#[test]
fn copy_branch_name_copies_the_exact_name() {
    let f = sidebar();
    let ids = f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let folders = [
        ("C:\\a", git(Some("feat/x"), None)),
        ("C:\\b", git(None, None)),
        ("C:\\c", git(Some("feat/\u{202E}x"), None)),
    ];
    read(&f, &folders);
    menu(&f, &ids[0]);
    pick(&f, COPY_BRANCH);
    assert_eq!(f.log.borrow().clipboard, ["feat/x"]);
    assert!(!git_rows(&f, &ids[1]).1, "a detached HEAD");
    assert!(!git_rows(&f, &ids[2]).1, "a hidden character");
    // The branch line alone keeps the worker, and so the row.
    set_tab_line(&f.prefs, TabLine::Branch);
    set_git_on(&f.prefs, false);
    f.ctl.borrow_mut().refresh();
    menu(&f, &ids[0]);
    pick(&f, COPY_BRANCH);
    assert_eq!(f.log.borrow().clipboard, ["feat/x", "feat/x"]);
    // Neither: no worker, and what it read is gone.
    set_tab_line(&f.prefs, TabLine::Path);
    f.ctl.borrow_mut().refresh();
    assert!(!git_rows(&f, &ids[0]).1, "both off");
}

/// A pick opens and copies what the menu showed, also when the worker read something else while it was up.
#[test]
fn a_menu_acts_on_what_it_showed_when_it_opened() {
    let f = sidebar();
    let ids = f.open_tabs(&["C:\\a"]);
    let first = [("C:\\a", git(Some("feat/x"), Some(77)))];
    let second = [("C:\\a", git(Some("feat/y"), Some(78)))];
    read(&f, &first);
    menu(&f, &ids[0]);
    read(&f, &second);
    pick(&f, "Open pull request #77");
    assert_eq!(f.log.borrow().urls, ["https://github.com/o/r/pull/77"]);
    read(&f, &first);
    menu(&f, &ids[0]);
    read(&f, &second);
    pick(&f, COPY_BRANCH);
    assert_eq!(f.log.borrow().clipboard, ["feat/x"]);
}

/// Rule 1720: the tab's own rows come first, in this order, then Manage session.
#[test]
fn a_tabs_menu_with_everything_known_has_its_own_rows_first() {
    let f = sidebar();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    read(&f, &[("C:\\a", git(Some("feat/x"), Some(77)))]);
    let rows = menu(&f, &a);
    assert_eq!(
        rows[..11],
        [
            "New tab here",
            crate::menus_ui::NEW_WORKTREE,
            "Rename tab",
            "Copy",
            "Folder path",
            COPY_BRANCH,
            "Session ID",
            REVEAL_LABEL,
            "Unpin folder",
            "Open pull request #77",
            MANAGE,
        ]
    );
    assert_eq!(rows.last().map(String::as_str), Some("Close tab"));
    pick(&f, "Session ID");
    assert_eq!(f.log.borrow().clipboard, [SID]);
}
