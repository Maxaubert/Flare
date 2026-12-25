//! A new worktree tab from its menu row to its tab: a repository on the disk, a git that answers from a table, and the
//! sheet driven through the window's own callbacks.

use std::sync::atomic::AtomicBool;

use slint::Model;

use super::*;
use crate::git_watch::RunOut;
use crate::menus_ui::{NEW_WORKTREE, worktree_of_row};
use crate::trees_work::TreesMsg;
use crate::trees_work::tests::{Lab, MAIN_REF, TREE_REF, Table, add_tree, text};
use crate::{SetOption, WorktreeLook};
use flare_settings::recent_roots::{remember_root, toggle_pin};
use flare_settings::sidebar::set_git_on;

/// The sidebar with a repository on the disk whose folder is on `feat/x`. A `worktree add` makes the worktree's files.
struct Wt {
    f: Fx,
    git: Arc<Table>,
    main: PathBuf,
    /// Git waits in `worktree add` until this is off.
    hold: Arc<AtomicBool>,
    dir: tempfile::TempDir,
}

fn wt() -> Wt {
    let f = fx_with_prefs(Opts::default(), |p| {
        set_tab_layout(p, TabLayout::Vertical);
        set_git_on(p, false);
    });
    let lab = Lab::new();
    lab.git.ok("symbolic-ref --quiet HEAD", TREE_REF);
    lab.git.ok("check-ref-format --branch work-1", "work-1\n");
    lab.git.ok("worktree add", "");
    let hold = Arc::new(AtomicBool::new(false));
    lab.git.act({
        let (main, hold) = (lab.main.clone(), hold.clone());
        move |args| {
            if args.starts_with(&["worktree".to_string(), "add".to_string()]) {
                let t = Instant::now();
                while hold.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(2)); // sync-ok: test code plays a slow git
                }
                add_tree(&main, "made", Path::new(&args[6]));
            }
        }
    });
    let Lab { dir, main, git, .. } = lab;
    let git = Arc::new(git);
    f.ctl.borrow_mut().set_trees_runner(git.clone());
    Wt {
        f,
        git,
        main,
        hold,
        dir,
    }
}

impl Wt {
    fn look(&self) -> WorktreeLook {
        self.f.h.comp.get_wtree_look()
    }

    fn up(&self) -> bool {
        self.f.h.comp.get_wtree_open()
    }

    fn bases(&self) -> Vec<SetOption> {
        self.look().bases.iter().collect()
    }

    /// Opens the sheet for the repository and waits until it is filled in.
    fn opened(&self) {
        let main = text(&self.main);
        self.f.ctl.borrow_mut().open_new_worktree(&main);
        self.ready();
    }

    fn ready(&self) {
        self.f
            .pump_until("the repository", |f| !f.h.comp.get_wtree_look().loading);
    }

    /// Beside the main checkout: this repository does not ignore `.claude/worktrees`.
    fn beside(&self, name: &str) -> String {
        text(&self.dir.path().join(format!("app-{name}")))
    }

    fn adds(&self) -> Vec<String> {
        let mut runs = self.git.runs();
        runs.retain(|r| r.starts_with("worktree add"));
        runs
    }

    fn git_fails(&self) {
        let said = "fatal: could not write the files";
        self.git.set("worktree add", RunOut::Failed(said.into()));
    }

    fn until_git_adds(&self) {
        self.f.pump_until("git", |_| !self.adds().is_empty());
    }

    fn until_the_tab(&self) {
        self.f.pump_until("the tab", |f| f.rows() == 1);
    }
}

/// The open menu's rows with what each opens.
fn menu(f: &Fx) -> Vec<(MenuRowData, String)> {
    f.ctl.borrow().menu.as_ref().expect("a menu").rows.clone()
}

fn labels(f: &Fx) -> Vec<String> {
    menu(f).into_iter().map(|(r, _)| r.label).collect()
}

/// The folders of the open menu's "New worktree tab" flyout.
fn offered(f: &Fx) -> Vec<String> {
    let rows = menu(f);
    let folders = rows.iter().filter_map(|(_, p)| worktree_of_row(p));
    folders.map(str::to_string).collect()
}

fn pick(f: &Fx, i: usize) {
    f.h.comp.invoke_menu_picked(i32::try_from(i).unwrap());
}

#[test]
fn a_local_tabs_menu_offers_a_worktree_and_a_remote_tab_and_settings_do_not() {
    let w = wt();
    let f = &w.f;
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    let offers = |id: &str| {
        f.ctl.borrow_mut().open_tab_menu(id, 10.0, 10.0);
        labels(f).iter().filter(|l| *l == NEW_WORKTREE).count()
    };
    assert_eq!(offers(&ids[0]), 1);
    f.ctl.borrow_mut().model.state.tabs[1].remote =
        Some(flare_tabs::tabs::MachineTag::of_id("mac"));
    assert_eq!(offers(&ids[1]), 0, "a remote tab");
    f.ctl.borrow_mut().toggle_settings();
    let settings = f.ctl.borrow().front_id().unwrap();
    assert_eq!(offers(&settings), 0, "Settings");
    // With Settings in front the folder menu offers the recents alone.
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    assert!(!offered(f).is_empty());
    f.ctl.borrow_mut().close_menu();
    f.pump();
    assert!(w.git.runs().is_empty(), "a menu reads nothing");
    assert!(!w.up());
}

#[test]
fn the_folder_menus_flyout_lists_the_front_folder_first_and_no_starter() {
    let w = wt();
    let f = &w.f;
    f.open_tabs(&["C:\\a", "C:\\b"]);
    remember_root(&f.prefs, "C:\\c");
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::StarterFolders(vec!["D:\\Desktop".into()]));
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    assert!(labels(f).contains(&"Desktop".to_string()));
    assert_eq!(offered(f), ["C:\\b", "C:\\c", "C:\\a"]);
    // A pin moved a row: the flyout is there once, under its own row.
    let c = menu(f).iter().position(|(_, p)| p == "C:\\a").unwrap();
    f.h.comp.invoke_menu_trailing(i32::try_from(c).unwrap());
    let rows = menu(f);
    let heads: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].0.flyout).collect();
    assert_eq!(heads.len(), 1);
    assert_eq!(offered(f), ["C:\\b", "C:\\a", "C:\\c"]);
    let under = |(r, _): &(MenuRowData, String)| r.parent == i32::try_from(heads[0]).unwrap();
    assert!(rows[heads[0] + 1..].iter().all(under));
    // A press on a pin that is not there changes nothing.
    f.h.comp.invoke_menu_trailing(0);
    assert_eq!(menu(f), rows);
    assert!(w.git.runs().is_empty());
}

#[test]
fn a_pick_opens_the_sheet_at_once_and_git_fills_it_in() {
    let w = wt();
    let f = &w.f;
    let main = text(&w.main);
    toggle_pin(&f.prefs, &main);
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    let rows = menu(f);
    let at = rows.iter().position(|(_, p)| worktree_of_row(p).is_some());
    pick(f, at.unwrap());
    assert!(!f.h.comp.get_menu_open());
    assert!(w.up());
    let look = w.look();
    assert!(look.loading && !look.can_go && !look.removing);
    assert_eq!(look.title, NEW_WORKTREE);
    assert_eq!(look.primary, "Create");
    w.ready();
    let look = w.look();
    assert!(look.can_go && !look.busy, "{look:?}");
    assert_eq!(look.branch, "work-1");
    assert_eq!(look.path.as_str(), w.beside("work-1"));
    assert_eq!(look.error, "");
    // The default branch first and chosen, then the one this folder is on.
    let bases: Vec<(String, String)> = w
        .bases()
        .into_iter()
        .map(|b| (b.id.to_string(), b.name.to_string()))
        .collect();
    assert_eq!(
        bases,
        [
            (MAIN_REF.to_string(), "main".to_string()),
            (TREE_REF.to_string(), "feat/x".to_string())
        ]
    );
    assert_eq!(look.base, MAIN_REF);
    assert_eq!(f.rows(), 0, "no tab yet");
    assert!(w.adds().is_empty());
}

#[test]
fn a_tabs_row_opens_the_sheet_for_that_tabs_folder() {
    let w = wt();
    let f = &w.f;
    let ids = f.open_tabs(&[&text(&w.main), "C:\\b"]);
    f.ctl.borrow_mut().open_tab_menu(&ids[0], 10.0, 10.0);
    let at = labels(f).iter().position(|l| l == NEW_WORKTREE);
    pick(f, at.unwrap());
    w.ready();
    assert_eq!(w.look().branch, "work-1");
    assert_eq!(f.rows(), 2);
}

#[test]
fn typing_moves_the_folder_and_a_name_that_cannot_be_turns_create_off() {
    let w = wt();
    w.opened();
    let type_in = |t: &str| {
        w.f.h.comp.invoke_wtree_branch(t.into());
        w.look()
    };
    let look = type_in("fix/Tabs");
    assert_eq!(look.branch, "fix/Tabs", "the field keeps what was typed");
    assert_eq!(look.path.as_str(), w.beside("fix-Tabs"));
    assert!(look.can_go);
    // A folder that is there gets the next number.
    assert_eq!(type_in("x").path.as_str(), w.beside("x-2"));
    let look = type_in("Main");
    assert!(!look.can_go);
    assert_eq!(look.error, "The branch main is in the way.");
    let look = type_in("main");
    assert_eq!(look.error, "A branch with this name exists already.");
    let look = type_in("  ");
    assert!(!look.can_go);
    assert_eq!((look.error.as_str(), look.branch.as_str()), ("", "  "));
    w.f.h.comp.invoke_wtree_go();
    assert!(!w.look().busy, "Create is off");
    assert!(type_in("work-1").can_go);
}

#[test]
fn create_makes_one_worktree_from_the_picked_base_and_opens_one_tab_there() {
    let w = wt();
    let f = &w.f;
    w.hold.store(true, Ordering::SeqCst);
    w.opened();
    f.h.comp.invoke_wtree_base("--force".into());
    assert_eq!(w.look().base, MAIN_REF, "only a base of the sheet");
    f.h.comp.invoke_wtree_base(TREE_REF.into());
    assert_eq!(w.look().base, TREE_REF);
    f.h.comp.invoke_wtree_go();
    let look = w.look();
    assert!(look.busy && !look.can_go);
    assert_eq!(look.primary, "Creating");
    // A second press, a letter or another base while git works do nothing.
    f.h.comp.invoke_wtree_go();
    f.h.comp.invoke_wtree_branch("other".into());
    f.h.comp.invoke_wtree_base(MAIN_REF.into());
    assert_eq!((w.look().branch, w.look().base), (look.branch, look.base));
    w.until_git_adds();
    assert_eq!(f.rows(), 0, "no tab before git is done");
    w.hold.store(false, Ordering::SeqCst);
    w.until_the_tab();
    assert!(!w.up());
    let made = w.beside("work-1");
    assert_eq!(f.cwds(), [made.as_str()]);
    assert_eq!(
        w.adds(),
        [format!(
            "worktree add --no-track -b work-1 -- {made} {TREE_REF}"
        )]
    );
    let c = f.ctl.borrow();
    let tab = c.model().active().unwrap();
    assert!(tab.remote.is_none() && tab.kind == TabKind::Shell);
    drop(c);
    f.wait_made(&made);
}

#[test]
fn a_failure_opens_no_tab_and_says_why_until_something_changes() {
    let w = wt();
    let f = &w.f;
    w.git_fails();
    w.opened();
    f.h.comp.invoke_wtree_go();
    f.pump_until("the failure", |f| !f.h.comp.get_wtree_look().busy);
    assert!(w.up());
    let look = w.look();
    assert!(look.error.starts_with("could not write the files."));
    assert_eq!(look.primary, "Create");
    assert_eq!(w.bases().len(), 2, "it can be tried again");
    assert_eq!(f.rows(), 0);
    f.h.comp.invoke_wtree_branch("other".into());
    assert_eq!(w.look().error, "");
}

#[test]
fn cancel_while_git_works_only_hides_the_sheet() {
    let w = wt();
    let f = &w.f;
    w.hold.store(true, Ordering::SeqCst);
    w.opened();
    f.h.comp.invoke_wtree_go();
    f.h.comp.invoke_wtree_cancel();
    assert!(!w.up());
    // Asked for again: the one that runs, not a second one.
    f.ctl.borrow_mut().open_new_worktree("C:\\elsewhere");
    assert!(w.up() && w.look().busy);
    assert_eq!(w.look().branch, "work-1");
    f.h.comp.invoke_wtree_cancel();
    w.hold.store(false, Ordering::SeqCst);
    w.until_the_tab();
    assert_eq!(f.cwds(), [w.beside("work-1")]);
    assert_eq!(w.adds().len(), 1);
    assert!(!w.up());
}

/// The sheet comes back only to say why: what is typed for the shell at that moment names no branch and creates nothing.
#[test]
fn a_failure_after_cancel_shows_the_sheet_again_with_only_cancel() {
    let w = wt();
    let f = &w.f;
    w.git_fails();
    w.hold.store(true, Ordering::SeqCst);
    w.opened();
    f.h.comp.invoke_wtree_go();
    f.h.comp.invoke_wtree_cancel();
    w.until_git_adds();
    // A question is up: it is answered first.
    f.h.comp.set_dialog_open(true);
    w.hold.store(false, Ordering::SeqCst);
    let failed = |f: &Fx| {
        let c = f.ctl.borrow();
        c.trees.failure().is_some()
    };
    f.pump_until("the failure", failed);
    assert!(!w.up(), "a question has the keys");
    f.h.comp.set_dialog_open(false);
    f.ctl.borrow_mut().focus_terminal();
    assert!(w.up());
    let look = w.look();
    assert!(look.error.starts_with("could not write the files."));
    assert!(!look.can_go && !look.busy && w.bases().is_empty());
    assert_eq!(look.path.as_str(), w.beside("work-1"));
    f.h.comp.invoke_wtree_branch("ls".into());
    f.h.comp.invoke_wtree_go();
    assert_eq!(w.look().branch, "work-1");
    f.h.comp.invoke_wtree_cancel();
    f.ctl.borrow_mut().focus_terminal();
    assert!(!w.up(), "said once");
    assert_eq!((w.adds().len(), f.rows()), (1, 0));
}

#[test]
fn a_folder_outside_git_says_so_with_create_off() {
    let w = wt();
    let plain = w.dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap(); // sync-ok: test code only
    w.f.ctl.borrow_mut().open_new_worktree(&text(&plain));
    w.ready();
    let look = w.look();
    assert_eq!(look.error, "This folder is not in a git repository.");
    assert!(!look.can_go && w.bases().is_empty());
    w.f.h.comp.invoke_wtree_go();
    assert!(!w.look().busy);
    assert!(w.git.runs().is_empty());
    w.f.h.comp.invoke_wtree_cancel();
    assert!(!w.up());
}

#[test]
fn an_answer_for_another_sheet_changes_nothing() {
    let w = wt();
    let f = &w.f;
    let old = |seq: u64| {
        UiMsg::Trees(TreesMsg::Facts {
            seq,
            facts: Err("old".into()),
        })
    };
    let main = text(&w.main);
    f.ctl.borrow_mut().open_new_worktree(&main);
    f.h.comp.invoke_wtree_cancel();
    f.ctl.borrow_mut().on_msg(old(1));
    assert!(!w.up(), "closed");
    f.ctl.borrow_mut().open_new_worktree(&main);
    f.ctl.borrow_mut().on_msg(old(1));
    assert!(w.look().loading, "it still waits for its own answer");
    w.ready();
    f.ctl.borrow_mut().on_msg(old(2));
    f.ctl.borrow_mut().on_msg(UiMsg::Trees(TreesMsg::Made {
        seq: 1,
        made: Err("old".into()),
    }));
    assert!(w.look().can_go && w.look().error.is_empty());
}

#[test]
fn the_tooltip_names_the_repository_of_a_worktree_from_the_path_alone() {
    let w = wt();
    let f = &w.f;
    f.open_tabs(&[
        "C:\\r\\app\\.claude\\worktrees\\x",
        "C:\\r\\app",
        "C:\\r\\web\\.claude\\worktrees\\y\\src",
    ]);
    let tip = |i: usize| {
        f.ctl.borrow_mut().refresh();
        f.row(i).tip.to_string()
    };
    assert!(tip(0).ends_with("\nWorktree of app"), "{}", tip(0));
    assert!(!tip(1).contains("Worktree"), "{}", tip(1));
    assert!(tip(2).ends_with("\nWorktree of web"), "{}", tip(2));
    assert!(f.ctl.borrow().git_asked().is_none(), "no git worker");
    assert!(w.git.runs().is_empty());
    // A remote tab's folder is on another machine.
    f.ctl.borrow_mut().model.state.tabs[0].remote =
        Some(flare_tabs::tabs::MachineTag::of_id("mac"));
    assert!(!tip(0).contains("Worktree"), "{}", tip(0));
}
