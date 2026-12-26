//! The git worktrees at the end of the Tabs page: one fixed row that says what the list is (and that Find a setting
//! leads to), then one card per repository that has extra worktrees, one row each with a Remove button. The rows are
//! not in the closed row tables, like a plugin's card: a row's id is made from the worktree's path. The app fills in
//! what is known, in words; nothing is read here.

use super::mods::intern;
use super::{BlockModel, Button, Control, RowModel, SectionModel, plain_row, section};
use crate::rows::row;

/// The fixed row over the list.
pub const LIST_ROW: &str = "worktrees-list";
/// The prefix of a worktree's row (then its path, as git writes it).
pub const ROW_PREFIX: &str = "wtree:";
/// The id of a row's Remove button.
pub const REMOVE_BUTTON: &str = "remove";
/// The fixed row's words before the first answer, and when there is nothing to list.
pub const LOOKING: &str = "Looking for worktrees\u{2026}";
pub const NONE_FOUND: &str = "No worktrees found.";

/// What the page shows. The app fills it while the page is in front.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreesInfo {
    /// The first answer is not in yet.
    pub looking: bool,
    pub repos: Vec<RepoTrees>,
    /// Why a repository could not be read, as a sentence.
    pub trouble: Option<String>,
}

/// One repository's extra worktrees. The main checkout is not among them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoTrees {
    /// What tells it apart: its main checkout's path.
    pub key: String,
    pub name: String,
    pub rows: Vec<TreeRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeRow {
    /// Its folder, as the app names it when Remove is pressed.
    pub path: String,
    pub name: String,
    pub sub: String,
    /// Remove can be pressed: no reason against it is known.
    pub removable: bool,
}

/// The sections at the end of the Tabs page.
pub fn sections(info: Option<&WorktreesInfo>) -> Vec<SectionModel> {
    let def = row(LIST_ROW).expect("the worktree row is in the tables");
    let mut head = plain_row(def, Control::None);
    if let Some(i) = info {
        if let Some(why) = &i.trouble {
            head.sub = why.clone();
            head.warn = true;
        } else if i.repos.is_empty() {
            head.sub = if i.looking { LOOKING } else { NONE_FOUND }.to_string();
        }
    }
    let mut out = vec![section("worktrees", vec![BlockModel::Row(head)])];
    out.extend(info.iter().flat_map(|i| &i.repos).map(|repo| SectionModel {
        id: intern(format!("wtrees:{}", repo.key)),
        title: format!("Worktrees of {}", repo.name),
        tag: None,
        action: None,
        blocks: repo.rows.iter().map(tree_row).collect(),
    }));
    out
}

fn tree_row(t: &TreeRow) -> BlockModel {
    BlockModel::Row(RowModel {
        id: intern(format!("{ROW_PREFIX}{}", t.path)),
        icon: "folder",
        label: t.name.clone(),
        sub: t.sub.clone(),
        warn: false,
        off: false,
        tap: false,
        row_tip: String::new(),
        control: Control::None,
        reset: false,
        buttons: vec![Button {
            id: REMOVE_BUTTON,
            label: "Remove".to_string(),
            off: !t.removable,
            ..Button::default()
        }],
        logo: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(path: &str, removable: bool) -> TreeRow {
        TreeRow {
            path: path.into(),
            name: "x".into(),
            sub: "feat/x \u{b7} 340 MB".into(),
            removable,
        }
    }

    fn repo(key: &str, rows: Vec<TreeRow>) -> RepoTrees {
        RepoTrees {
            key: key.into(),
            name: "app".into(),
            rows,
        }
    }

    fn rows(s: &SectionModel) -> Vec<&RowModel> {
        s.blocks
            .iter()
            .map(|b| match b {
                BlockModel::Row(r) => r,
                other => panic!("only rows, not {other:?}"),
            })
            .collect()
    }

    /// The fixed row is drawn whatever is known, so Find a setting always has a row to lead to.
    #[test]
    fn the_first_row_is_always_there_and_says_how_far_the_list_is() {
        let said = |info: Option<WorktreesInfo>| {
            let s = sections(info.as_ref());
            assert_eq!(
                (s.len(), s[0].id, s[0].title.as_str()),
                (1, "worktrees", "Worktrees")
            );
            let r = rows(&s[0])[0].clone();
            assert_eq!((r.id, r.buttons.len()), (LIST_ROW, 0));
            (r.sub, r.warn)
        };
        let table = row(LIST_ROW).unwrap().sub.to_string();
        assert_eq!(said(None), (table.clone(), false));
        let looking = WorktreesInfo {
            looking: true,
            ..WorktreesInfo::default()
        };
        assert_eq!(said(Some(looking)), (LOOKING.into(), false));
        assert_eq!(
            said(Some(WorktreesInfo::default())),
            (NONE_FOUND.into(), false)
        );
        let trouble = WorktreesInfo {
            trouble: Some("Git is not installed.".into()),
            ..WorktreesInfo::default()
        };
        assert_eq!(said(Some(trouble)), ("Git is not installed.".into(), true));
        // With rows under it, it says what they are.
        let full = WorktreesInfo {
            repos: vec![repo("a", vec![tree("a/x", true)])],
            ..WorktreesInfo::default()
        };
        assert_eq!(rows(&sections(Some(&full))[0])[0].sub, table);
    }

    #[test]
    fn each_repository_is_a_card_with_a_remove_button_on_every_row() {
        let info = WorktreesInfo {
            repos: vec![
                repo("a", vec![tree("a/x", true), tree("a/y", false)]),
                // Another repository with the same name is a card of its own.
                repo("b", vec![tree("b/x", true)]),
            ],
            ..WorktreesInfo::default()
        };
        let s = sections(Some(&info));
        let ids: Vec<&str> = s.iter().map(|s| s.id).collect();
        assert_eq!(ids, ["worktrees", "wtrees:a", "wtrees:b"]);
        assert_eq!(s[1].title, "Worktrees of app");
        let got: Vec<(&str, &str, bool)> = s[1..]
            .iter()
            .flat_map(rows)
            .map(|r| {
                assert_eq!(r.buttons.len(), 1);
                assert_eq!(
                    (r.buttons[0].id, r.buttons[0].label.as_str()),
                    (REMOVE_BUTTON, "Remove")
                );
                assert!(
                    r.buttons[0].tip.is_empty(),
                    "a labelled button has no tooltip"
                );
                (r.id, r.sub.as_str(), r.buttons[0].off)
            })
            .collect();
        let sub = "feat/x \u{b7} 340 MB";
        assert_eq!(
            got,
            [
                ("wtree:a/x", sub, false),
                ("wtree:a/y", sub, true),
                ("wtree:b/x", sub, false)
            ]
        );
    }
}
