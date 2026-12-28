//! A new worktree tab from its menu row to its tab, and the list in Settings with its Remove: a repository on the disk,
//! a git that answers from a table, and the sheet driven through the window's own callbacks.

use std::sync::atomic::AtomicBool;

use slint::Model;

use super::*;
use crate::git_watch::RunOut;
use crate::menus_ui::{NEW_WORKTREE, worktree_of_row};
use crate::trees_work::TreesMsg;
use crate::trees_work::tests::{Lab, MAIN_REF, TREE_REF, Table, add_tree, git_text, text};
use crate::{SetOption, SetRow, SettingsBridge, WorktreeLook};
use flare_settings::recent_roots::{pinned_roots, recent_roots, remember_root, toggle_pin};
use flare_settings::sidebar::set_git_on;

/// The sidebar with a repository on the disk whose folder is on `feat/x`. A `worktree add` makes the worktree's files.
struct Wt {
    f: Fx,
    git: Arc<Table>,
    main: PathBuf,
    /// The linked worktree that is there from the start, `app-x` on `feat/x`.
    tree: PathBuf,
    /// The list of worktrees once that one is gone.
    listing_without: String,
    /// Git waits in `worktree add` until this is off.
    hold: Arc<AtomicBool>,
    dir: tempfile::TempDir,
}

fn wt() -> Wt {
    let f = fx_with_prefs(Opts::default(), |p| {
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
    let listing = lab.listing("");
    let first = listing.split("\0\0").next().unwrap();
    let listing_without = format!("{first}\0\0");
    let Lab {
        dir,
        main,
        tree,
        git,
    } = lab;
    let git = Arc::new(git);
    f.ctl.borrow_mut().set_trees_runner(git.clone());
    Wt {
        f,
        git,
        main,
        tree,
        listing_without,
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

/// A plugin's question for a secret, over everything and with the keys in its field. Gives what is sent from there.
fn ask_secret(f: &Fx) -> Rc<RefCell<Vec<String>>> {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let s = Rc::clone(&sent);
    f.h.comp
        // untimed: a test counter
        .on_pask_secret(move |_, t| s.borrow_mut().push(t.to_string()));
    f.h.activate();
    f.h.comp.set_pask_kind(1);
    f.h.comp.set_pask_open(true);
    f.h.advance(0);
    sent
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
    let trees = |i: &usize| rows[*i].0.flyout && rows[*i].0.label == NEW_WORKTREE;
    let heads: Vec<usize> = (0..rows.len()).filter(trees).collect();
    assert_eq!(heads.len(), 1);
    assert_eq!(offered(f), ["C:\\b", "C:\\a", "C:\\c"]);
    let under = |(r, _): &(MenuRowData, String)| r.parent == i32::try_from(heads[0]).unwrap();
    assert!(rows[heads[0] + 1].0.parent >= 0);
    let mut children = rows[heads[0] + 1..].iter().filter(|(r, _)| r.parent >= 0);
    assert!(children.all(under));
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

/// Git's answer fills the sheet in under a plugin's question: the rest of the secret and its Enter are the question's.
#[test]
fn an_answer_under_a_question_leaves_the_keys_with_the_question() {
    let w = wt();
    let f = &w.f;
    w.hold.store(true, Ordering::SeqCst);
    w.on_run("worktree list", || {});
    let main = text(&w.main);
    f.ctl.borrow_mut().open_new_worktree(&main);
    f.h.advance(0);
    let sent = ask_secret(f);
    w.hold.store(false, Ordering::SeqCst);
    w.ready();
    f.h.advance(0);
    f.h.key_text("zz\n");
    assert_eq!(*sent.borrow(), ["zz"]);
    let look = w.look();
    assert!(look.can_go && !look.busy, "{look:?}");
    assert_eq!(look.branch, "work-1");
    // Answered: the sheet has the keys, with its name selected.
    f.h.comp.set_pask_open(false);
    f.ctl.borrow_mut().focus_terminal();
    f.h.advance(0);
    f.h.key_text("fix");
    assert_eq!(w.look().branch, "fix");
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

// ---- the list in Settings and the removal ----

const CLEAN: &str = "# branch.oid 9711d5d7\0# branch.head feat/x\0";
const REMOVE: &str = "worktree remove";

impl Wt {
    /// The Settings tab in front, on its first page. The repository is a recent folder.
    fn settings(&self) {
        let f = &self.f;
        remember_root(&f.prefs, &text(&self.main));
        let post: Post = {
            let q = f.q.clone();
            Arc::new(move |m| q.lock().unwrap().push_back(m))
        };
        let clock = f.clock.clone();
        let settings = crate::settings_ctl::SettingsCtl::new(
            &f.h.comp,
            crate::settings_scene::deps(&f.prefs, post, Rc::new(move || clock.get())),
        );
        let mut c = f.ctl.borrow_mut();
        c.set_settings(settings);
        c.model_mut().open_settings();
        c.refresh();
    }

    fn page(&self, id: &str) {
        let b = self.f.h.comp.global::<SettingsBridge>();
        b.invoke_page_chosen(id.into());
    }

    /// Settings > Tabs in front, with everything about the worktree read.
    fn listed(&self) {
        self.settings();
        self.page("tabs");
        self.f.pump_until("the size", |_| {
            self.row().is_some_and(|r| r.sub.contains("MB"))
        });
    }

    fn drawn(&self, id: &str) -> Option<SetRow> {
        let b = self.f.h.comp.global::<SettingsBridge>();
        let sections: Vec<_> = b.get_sections().iter().collect();
        sections
            .iter()
            .flat_map(|s| s.rows.iter())
            .find(|r| r.id == id)
    }

    /// The linked worktree's row.
    fn row(&self) -> Option<SetRow> {
        self.drawn(&format!("wtree:{}", git_text(&self.tree)))
    }

    fn removable(&self) -> bool {
        let row = self.row().expect("the row");
        !row.buttons.row_data(0).expect("Remove").off
    }

    /// Remove was pressed on the worktree's row, whatever its button looks like.
    fn press(&self) {
        let path = git_text(&self.tree);
        let press = UiMsg::Trees(TreesMsg::Press(path));
        self.f.ctl.borrow_mut().on_msg(press);
    }

    /// Waits for a check, and gives what the sheet then says.
    fn checked(&self) -> WorktreeLook {
        self.f
            .pump_until("the check", |f| !f.h.comp.get_wtree_look().loading);
        self.look()
    }

    /// The question is up.
    fn asked(&self) {
        self.press();
        let look = self.checked();
        assert!(look.can_go, "{look:?}");
    }

    /// What git does to the disk in a run that starts so, once `hold` is off.
    fn on_run(&self, start: &'static str, act: impl Fn() + Send + Sync + 'static) {
        let hold = self.hold.clone();
        self.git.act(move |args| {
            if args.join(" ").starts_with(start) {
                let t = Instant::now();
                while hold.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(2)); // sync-ok: test code plays a slow git
                }
                act();
            }
        });
    }

    /// Git removes the worktree when it is told to.
    fn git_removes(&self) {
        let (tree, git) = (self.tree.clone(), Arc::downgrade(&self.git));
        let without = self.listing_without.clone();
        self.git.ok(REMOVE, "");
        self.on_run(REMOVE, move || {
            std::fs::remove_dir_all(&tree).unwrap(); // sync-ok: test code plays git
            git.upgrade().unwrap().ok("worktree list", &without);
        });
    }

    fn count(&self, start: &str) -> usize {
        let runs = self.git.runs();
        runs.iter().filter(|r| r.starts_with(start)).count()
    }

    fn removes(&self) -> usize {
        self.count(REMOVE)
    }
}

#[test]
fn the_worktrees_are_read_only_while_their_page_shows() {
    let w = wt();
    w.settings();
    w.f.pump();
    assert!(w.git.runs().is_empty(), "another page");
    // Left while git still reads the list: that worker stops there.
    w.hold.store(true, Ordering::SeqCst);
    w.on_run("worktree list", || {});
    w.page("tabs");
    w.f.pump_until("git", |_| w.count("worktree list") == 1);
    let head = w.drawn("worktrees-list").expect("the first row");
    assert_eq!(head.sub, "Looking for worktrees\u{2026}");
    w.page("agents");
    w.f.pump();
    w.hold.store(false, Ordering::SeqCst);
    w.page("tabs");
    w.f.pump_until("the size", |_| {
        w.row().is_some_and(|r| r.sub.contains("MB"))
    });
    assert_eq!(w.count("status"), 1, "the second worker's alone");
    let row = w.row().unwrap();
    assert_eq!(row.label, "app-x");
    assert_eq!(row.sub, "feat/x \u{b7} under 1 MB \u{b7} used just now");
    assert!(w.removable());
    let b = w.f.h.comp.global::<SettingsBridge>();
    let mut cards: Vec<_> = b.get_sections().iter().collect();
    let last = cards.pop().unwrap();
    assert_eq!(
        (last.title.as_str(), last.rows.row_count()),
        ("Worktrees of app", 1)
    );
    // A worker of before says nothing any more.
    let old = TreesMsg::Listed {
        run: 1,
        repos: Vec::new(),
        trouble: Some("old".into()),
    };
    w.f.ctl.borrow_mut().on_msg(UiMsg::Trees(old));
    assert!(w.row().is_some());
}

#[test]
fn a_row_says_why_its_worktree_stays() {
    let w = wt();
    w.git.ok("status", &format!("{CLEAN}? new\0? two\0"));
    w.listed();
    let sub = w.row().unwrap().sub;
    assert!(sub.ends_with("\u{b7} 2 unsaved files"), "{sub}");
    assert!(!w.removable());
    // A tab that opens there while the page shows counts at once.
    let w = wt();
    w.listed();
    assert!(w.removable());
    let tree = text(&w.tree);
    let mut c = w.f.ctl.borrow_mut();
    c.model_mut().open_hidden(&tree, "Mac", None, None, 0);
    c.refresh();
    drop(c);
    let sub = w.row().unwrap().sub;
    assert!(sub.ends_with("\u{b7} open in a tab"), "{sub}");
    assert!(!w.removable());
    // Open there does not hide that there is work in it.
    let w = wt();
    w.git.ok("status", &format!("{CLEAN}? new\0? two\0"));
    w.git.ok("rev-list", "3\n");
    w.listed();
    let mut c = w.f.ctl.borrow_mut();
    c.model_mut()
        .open_hidden(&text(&w.tree), "Mac", None, None, 0);
    c.refresh();
    drop(c);
    let sub = w.row().unwrap().sub;
    let want = "\u{b7} open in a tab \u{b7} 2 unsaved files \u{b7} 3 commits only here";
    assert!(sub.ends_with(want), "{sub}");
    assert!(!w.removable());
}

#[test]
fn remove_checks_and_asks_and_cancel_removes_nothing() {
    let w = wt();
    w.git.ok("status", &format!("{CLEAN}! target/\0"));
    w.listed();
    let row = w.row().unwrap();
    let b = w.f.h.comp.global::<SettingsBridge>();
    b.invoke_row_button(row.id, "remove".into());
    w.f.pump_until("the sheet", |_| w.up());
    let look = w.look();
    assert!(look.removing && !look.busy);
    assert_eq!(look.path.as_str(), text(&w.tree));
    let look = w.checked();
    assert!(look.can_go, "{look:?}");
    assert_eq!(
        (look.title.as_str(), look.primary.as_str()),
        ("Remove this worktree?", "Remove")
    );
    assert_eq!(
        look.body,
        "The folder is deleted from disk. The branch feat/x stays.\nIgnored files go too: target"
    );
    w.f.h.comp.invoke_wtree_cancel();
    assert!(!w.up());
    // The button is no way round the question.
    w.f.h.comp.invoke_wtree_go();
    w.f.pump();
    assert_eq!(w.removes(), 0);
    assert!(w.tree.is_dir());
}

#[test]
fn yes_checks_again_and_git_removes_the_worktree_once() {
    let w = wt();
    let tree = text(&w.tree);
    let inside = text(&w.tree.join("src"));
    toggle_pin(&w.f.prefs, &tree);
    w.listed();
    for p in [&tree, &inside] {
        remember_root(&w.f.prefs, p);
    }
    w.git_removes();
    w.asked();
    let before = w.git.runs().len();
    w.f.h.comp.invoke_wtree_go();
    w.f.pump_until("the end", |_| !w.up());
    let name = git_text(&w.tree);
    let runs = w.git.runs()[before..].to_vec();
    let at = |start: &str| runs.iter().position(|r| r.starts_with(start));
    let removed = at(REMOVE).expect("git was told");
    assert_eq!(runs[removed], format!("{REMOVE} -- {name}"));
    assert!(at("status").expect("a second check") < removed, "{runs:?}");
    assert_eq!(w.removes(), 1);
    // The recent folders lose it, and the pins are the person's.
    assert_eq!(recent_roots(&w.f.prefs), [text(&w.main)]);
    assert_eq!(pinned_roots(&w.f.prefs), [tree]);
    w.f.pump_until("the new list", |_| w.row().is_none());
}

/// Something of Flare is in the worktree: its shell, its agent or a session another machine opened.
#[test]
fn an_open_tab_an_agent_or_a_hidden_session_keeps_the_worktree() {
    type Open = fn(&Wt, &str);
    let opens: [(&str, Open); 3] = [
        ("a tab", |w, at| {
            w.f.ctl.borrow_mut().open_folder(at);
        }),
        ("an agent", |w, at| {
            let mut c = w.f.ctl.borrow_mut();
            let id = c.open_folder("C:\\elsewhere");
            c.hub_mut().set_agent_folder(&id, at);
        }),
        ("a hidden session", |w, at| {
            let mut c = w.f.ctl.borrow_mut();
            c.model_mut().open_hidden(at, "Mac", None, None, 0);
        }),
    ];
    let open = "A tab or an agent is open there. Close it first.";
    for (what, open_at) in opens {
        for below in ["", "src"] {
            // Before the question.
            let w = wt();
            let at = text(&w.tree.join(below));
            w.listed();
            open_at(&w, &at);
            w.press();
            let look = w.checked();
            assert_eq!((look.error.as_str(), look.can_go), (open, false), "{what}");
            // Between the question and the yes.
            let w = wt();
            let at = text(&w.tree.join(below));
            w.listed();
            w.asked();
            open_at(&w, &at);
            w.f.h.comp.invoke_wtree_go();
            let look = w.checked();
            assert_eq!((look.error.as_str(), look.can_go), (open, false), "{what}");
            assert_eq!(w.removes(), 0, "{what}");
        }
    }
    // While the second check runs: its answer is too old then.
    let w = wt();
    w.listed();
    w.asked();
    w.hold.store(true, Ordering::SeqCst);
    w.on_run("status", || {});
    let before = w.count("status");
    w.f.h.comp.invoke_wtree_go();
    w.f.pump_until("git", |_| w.count("status") > before);
    let tree = text(&w.tree);
    w.f.ctl
        .borrow_mut()
        .model_mut()
        .open_hidden(&tree, "Mac", None, None, 0);
    w.hold.store(false, Ordering::SeqCst);
    assert_eq!(w.checked().error, open);
    assert_eq!(w.removes(), 0);
}

/// A tab's second shell counts by the folder it is in now, shown or hidden, wherever the tab itself is.
#[test]
fn a_second_shell_keeps_the_worktree_it_is_in() {
    let open = "A tab or an agent is open there. Close it first.";
    let away = "C:\\elsewhere";
    for below in [None, Some("src")] {
        let w = wt();
        let at = text(&below.map_or(w.tree.clone(), |b| w.tree.join(b)));
        let id = w.f.ctl.borrow_mut().open_folder(away);
        let (sp, view) = super::drawer_tests::give_drawer(&w.f, vec![resume_pwsh()]);
        w.f.pump_until("the tab's shell", |f| {
            let h = f.ctl.borrow().front_handle();
            h.is_some_and(|h| h.shell_id().is_some())
        });
        // The second shell starts in the worktree; then the tab is somewhere else.
        w.f.ctl.borrow_mut().model_mut().set_cwd(&id, &at);
        w.f.ctl.borrow_mut().toggle_drawer();
        let second = view.front.borrow().clone().expect("the drawer opened");
        w.f.pump_until("the second shell", |_| second.shell_id().is_some());
        w.f.ctl.borrow_mut().model_mut().set_cwd(&id, away);
        // Remove is pressed in Settings, with the tab behind it.
        let refused = |when: &str| {
            w.listed();
            w.press();
            let look = w.checked();
            let got = (look.error.as_str(), look.can_go);
            assert_eq!(got, (open, false), "{when}, below {below:?}");
            w.f.h.comp.invoke_wtree_cancel();
        };
        let goes_to = |folder: &str| {
            // A Mac's shell reports as a link.
            let said = match folder.strip_prefix('/') {
                Some(rest) => format!("\x1b]7;file:///{rest}\x07"),
                None => format!("\x1b]9;9;{folder}\x07"),
            };
            sp.made()[0].feed(said.as_bytes());
            w.f.pump_until("its folder", |f| {
                let c = f.ctl.borrow();
                c.drawer.read(&id, |d| d.cwd == folder) == Some(true)
            });
        };
        refused("where it started");
        {
            let mut c = w.f.ctl.borrow_mut();
            c.model_mut().pick(&id);
            c.refresh();
            assert!(c.drawer_open_for_front());
            c.drawer_hide();
        }
        assert!(view.front.borrow().is_none());
        refused("hidden");
        // It leaves: the question comes. It is back before the yes: nothing is removed.
        goes_to(away);
        w.asked();
        goes_to(&at);
        w.f.h.comp.invoke_wtree_go();
        let look = w.checked();
        assert_eq!((look.error.as_str(), look.can_go), (open, false));
        assert_eq!(w.removes(), 0);
    }
}

#[test]
fn what_changed_after_the_question_is_seen() {
    let w = wt();
    w.listed();
    w.git_removes();
    w.asked();
    w.git.ok("status", &format!("{CLEAN}? new\0"));
    w.f.h.comp.invoke_wtree_go();
    let look = w.checked();
    assert_eq!(look.error, "1 file is changed or new and not committed.");
    assert!(!look.can_go && look.body.is_empty());
    w.f.h.comp.invoke_wtree_cancel();
    // More would go than was asked about: it asks again, and the second yes is the one that counts.
    w.git.ok("status", CLEAN);
    w.asked();
    w.git.ok("status", &format!("{CLEAN}! .env\0"));
    w.f.h.comp.invoke_wtree_go();
    let look = w.checked();
    assert!(
        look.can_go && look.body.contains("Ignored files go too: .env"),
        "{look:?}"
    );
    assert_eq!(w.removes(), 0);
    w.f.h.comp.invoke_wtree_go();
    w.f.pump_until("the end", |_| !w.up());
    assert_eq!(w.removes(), 1);
}

#[test]
fn a_path_that_is_not_in_the_list_opens_nothing() {
    let w = wt();
    w.listed();
    for path in [git_text(&w.main), text(w.dir.path()), "--force".into()] {
        let press = UiMsg::Trees(TreesMsg::Press(path));
        w.f.ctl.borrow_mut().on_msg(press);
        assert!(!w.up());
    }
    // A row that git no longer lists: the check says so.
    w.git.ok("worktree list", &w.listing_without);
    w.press();
    let look = w.checked();
    assert_eq!(look.error, "Git does not list this folder as a worktree.");
    assert!(!look.can_go);
}

#[test]
fn a_folder_git_leaves_behind_is_told_and_not_deleted() {
    let w = wt();
    w.listed();
    // Git says that all went well.
    w.git.ok(REMOVE, "");
    w.asked();
    w.f.h.comp.invoke_wtree_go();
    w.f.pump_until("the end", |_| !w.look().error.is_empty());
    let look = w.look();
    assert!(w.up() && !look.can_go && !look.busy);
    assert_eq!(look.title, "Worktree removed");
    assert_eq!(
        look.error,
        "Git removed the worktree but left some files in this folder."
    );
    assert_eq!(look.path.as_str(), text(&w.tree));
    assert!(w.tree.is_dir());
    assert_eq!(w.removes(), 1);
}

/// While git removes, Cancel only hides the sheet; before that it ends the removal.
#[test]
fn cancel_hides_a_removal_that_runs_and_its_failure_comes_back() {
    let w = wt();
    w.listed();
    let said = "error: failed to delete 'x': Permission denied";
    w.git.set(REMOVE, RunOut::Failed(said.into()));
    // During the second check: git is never told.
    w.asked();
    w.f.h.comp.invoke_wtree_go();
    assert!(w.look().loading);
    w.f.h.comp.invoke_wtree_cancel();
    assert!(!w.up());
    w.asked();
    assert_eq!(w.removes(), 0);
    w.hold.store(true, Ordering::SeqCst);
    w.on_run(REMOVE, || {});
    w.f.h.comp.invoke_wtree_go();
    w.f.pump_until("git", |_| w.removes() == 1);
    let look = w.look();
    assert!(look.busy && !look.can_go);
    assert_eq!(look.primary, "Removing");
    w.f.h.comp.invoke_wtree_cancel();
    assert!(!w.up());
    w.hold.store(false, Ordering::SeqCst);
    w.f.pump_until("the failure", |_| w.up());
    let look = w.look();
    assert_eq!(look.error, "failed to delete 'x': Permission denied.");
    assert!(!look.can_go && !look.busy && look.removing);
    w.f.h.comp.invoke_wtree_cancel();
    w.f.ctl.borrow_mut().focus_terminal();
    assert!(!w.up(), "said once");
    assert_eq!(w.removes(), 1);
}

/// Git ends under a plugin's question: the sheet goes, and what is typed is still the question's.
#[test]
fn a_removal_that_ends_under_a_question_leaves_it_the_keys() {
    let w = wt();
    let f = &w.f;
    w.listed();
    w.git_removes();
    w.asked();
    w.hold.store(true, Ordering::SeqCst);
    f.h.comp.invoke_wtree_go();
    f.pump_until("git", |_| w.removes() == 1);
    let sent = ask_secret(f);
    w.hold.store(false, Ordering::SeqCst);
    f.pump_until("the end", |_| !w.up());
    f.h.advance(0);
    f.h.key_text("zz\n");
    assert_eq!(*sent.borrow(), ["zz"]);
}

/// One sheet at a time: a new worktree that is made meanwhile opens its tab and leaves the question up, and one that
/// failed says so when the question is answered.
#[test]
fn a_new_worktree_that_ends_meanwhile_leaves_the_question_up() {
    for fails in [false, true] {
        let w = wt();
        w.listed();
        if fails {
            w.git_fails();
        }
        w.opened();
        w.hold.store(true, Ordering::SeqCst);
        w.f.h.comp.invoke_wtree_go();
        w.f.h.comp.invoke_wtree_cancel();
        w.until_git_adds();
        w.hold.store(false, Ordering::SeqCst);
        w.press();
        assert!(w.look().removing);
        if fails {
            w.f.pump_until("the failure", |f| f.ctl.borrow().trees.failure().is_some());
        } else {
            let made = w.beside("work-1");
            w.f.pump_until("the tab", |f| f.cwds().contains(&made));
        }
        let look = w.checked();
        assert!(w.up() && look.removing && look.can_go, "{look:?}");
        w.f.h.comp.invoke_wtree_cancel();
        assert_eq!(w.up(), fails);
        if fails {
            assert!(!w.look().removing);
            assert!(w.look().error.starts_with("could not write the files."));
        }
        assert_eq!(w.removes(), 0);
    }
}
