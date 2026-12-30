use super::*;
use std::sync::Mutex;

use crate::git_watch::ProcRunner;

const ID: &str = "9711d5d7f10006fbb9c2c01dccb5f21eceb12628";
pub(crate) const MAIN_REF: &str = "refs/heads/main";
pub(crate) const TREE_REF: &str = "refs/heads/feat/x";
const CLEAN: &str = "# branch.oid 9711d5d7\0# branch.head feat/x\0";

type Act = Box<dyn Fn(&[String]) + Send + Sync>;

/// Answers git from a table and keeps every run. The answer set last wins; a run with no answer fails without a word,
/// which is what git's quiet questions do for "no".
#[derive(Default)]
pub(crate) struct Table {
    answers: Arc<Mutex<Vec<(String, RunOut)>>>,
    runs: Mutex<Vec<String>>,
    /// The folders the runs were in, one for each run.
    places: Mutex<Vec<PathBuf>>,
    /// What a run does to the disk.
    act: Mutex<Option<Act>>,
}

impl Runner for Table {
    fn run(&self, prog: &str, args: &[String], cwd: Option<&Path>, _: Duration) -> RunOut {
        assert_eq!(prog, "git");
        // The fixed start of every run.
        let n = 5 + 2 * HOOK_EVENTS.len();
        assert_eq!(args[..3], ["-c", "core.fsmonitor=false", "-c"]);
        assert!(args[3].starts_with("core.hooksPath="), "{args:?}");
        let no_hooks = Path::new(&args[3]["core.hooksPath=".len()..]);
        assert!(no_hooks.is_file(), "{no_hooks:?}");
        for (i, event) in HOOK_EVENTS.iter().enumerate() {
            assert_eq!(args[4 + 2 * i], "-c");
            assert_eq!(args[5 + 2 * i], format!("hook.{event}.enabled=false"));
        }
        assert_eq!(args[n - 1], "--no-optional-locks");
        let rest = &args[n..];
        for never in [
            "--force", "-f", "fetch", "prune", "branch", "-D", "-B", "unlock",
        ] {
            assert!(!rest.iter().any(|a| a == never), "{rest:?}");
        }
        let run = rest.join(" ");
        self.runs.lock().unwrap().push(run.clone());
        self.places.lock().unwrap().push(cwd.unwrap().to_path_buf());
        if let Some(act) = self.act.lock().unwrap().as_ref() {
            act(rest);
        }
        let answers = self.answers.lock().unwrap();
        let found = answers.iter().rev().find(|(k, _)| run.starts_with(k));
        found.map_or(RunOut::Failed(String::new()), |(_, a)| a.clone())
    }
}

impl Table {
    pub(crate) fn set(&self, run: &str, out: RunOut) {
        self.answers.lock().unwrap().push((run.into(), out));
    }

    pub(crate) fn ok(&self, run: &str, out: &str) {
        self.set(run, RunOut::Ok(out.into()));
    }

    pub(crate) fn act(&self, act: impl Fn(&[String]) + Send + Sync + 'static) {
        *self.act.lock().unwrap() = Some(Box::new(act));
    }

    pub(crate) fn runs(&self) -> Vec<String> {
        self.runs.lock().unwrap().clone()
    }

    fn ran(&self, start: &str) -> bool {
        self.runs().iter().any(|r| r.starts_with(start))
    }
}

pub(crate) fn text(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}

/// A path as git writes it.
pub(crate) fn git_text(p: &Path) -> String {
    text(p).replace('\\', "/")
}

/// A repository on the disk with one linked worktree beside it, and a git that knows both.
pub(crate) struct Lab {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) main: PathBuf,
    pub(crate) tree: PathBuf,
    pub(crate) git: Table,
}

impl Lab {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("app");
        std::fs::create_dir_all(main.join(".git")).unwrap();
        std::fs::write(main.join(".git/HEAD"), format!("ref: {MAIN_REF}\n")).unwrap();
        let tree = dir.path().join("app-x");
        add_tree(&main, "app-x", &tree);
        let lab = Lab {
            main,
            tree,
            dir,
            git: Table::default(),
        };
        lab.git.ok("worktree list", &lab.listing(""));
        lab.git
            .ok("for-each-ref", &format!("{MAIN_REF}\n{TREE_REF}\n"));
        lab.git.ok("symbolic-ref --quiet HEAD", MAIN_REF);
        for rev in ["HEAD", MAIN_REF, TREE_REF] {
            lab.has_commit(rev);
        }
        lab.git.ok("check-ref-format --branch new", "new\n");
        lab.git.ok("status", CLEAN);
        lab.git.ok("rev-list", "0\n");
        lab.git.ok("ls-files", "");
        lab
    }

    fn has_commit(&self, rev: &str) {
        let run = format!("rev-parse --verify --quiet --end-of-options {rev}^{{commit}}");
        self.git.ok(&run, &format!("{ID}\n"));
    }

    /// The list, with `more` in the worktree's record.
    pub(crate) fn listing(&self, more: &str) -> String {
        format!(
            "worktree {}\0HEAD {ID}\0branch {MAIN_REF}\0\0worktree {}\0HEAD {ID}\0branch {TREE_REF}\0{more}\0",
            git_text(&self.main),
            git_text(&self.tree)
        )
    }

    fn facts(&self) -> Facts {
        facts(&self.git, &text(&self.main)).unwrap()
    }

    fn check_with(&self, open: &[String]) -> Checked {
        check(&self.git, &self.main, &git_text(&self.tree), open).unwrap()
    }

    fn why(&self) -> Option<Refusal> {
        refusal(&self.check_with(&[]))
    }

    fn revs(&self) -> Vec<String> {
        self.facts().bases.into_iter().map(|b| b.rev).collect()
    }
}

/// The files git makes for a linked worktree.
pub(crate) fn add_tree(main: &Path, name: &str, tree: &Path) {
    let own = main.join(".git/worktrees").join(name);
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(tree).unwrap();
    std::fs::write(own.join("HEAD"), format!("ref: {TREE_REF}\n")).unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    let dot = tree.join(".git");
    std::fs::write(own.join("gitdir"), format!("{}\n", git_text(&dot))).unwrap();
    std::fs::write(dot, format!("gitdir: {}\n", git_text(&own))).unwrap();
}

// ---- what git said ----

#[test]
fn gits_own_error_is_one_plain_sentence() {
    assert_eq!(
        said("Preparing worktree\nfatal: 'x' is locked;\nuse 'remove -f -f' to override"),
        "'x' is locked."
    );
    assert_eq!(said("one\n\n two \n"), "two.");
    assert_eq!(said(" \n"), "Git failed and did not say why.");
    assert_eq!(answer(RunOut::Missing), Err(NO_GIT.into()));
    assert_eq!(answer(RunOut::TimedOut), Err(TOO_LONG.into()));
}

#[test]
fn a_quiet_no_is_told_from_an_error() {
    assert_eq!(maybe(RunOut::Failed(String::new())), Ok(None));
    assert_eq!(maybe(RunOut::Failed("warning: odd".into())), Ok(None));
    assert_eq!(
        maybe(RunOut::Failed("fatal: bad".into())),
        Err("bad.".into())
    );
    assert_eq!(maybe(RunOut::TimedOut), Err(TOO_LONG.into()));
    assert_eq!(maybe(RunOut::Ok("a".into())), Ok(Some("a".into())));
}

// ---- the sheet's facts ----

#[test]
fn the_default_base_is_origins_then_main_then_master_then_only_the_current_branch() {
    let lab = Lab::new();
    lab.git.ok("symbolic-ref --quiet HEAD", TREE_REF);
    assert_eq!(lab.revs(), [MAIN_REF, TREE_REF]);
    // Origin's default branch comes first, but only while it has a commit here.
    let origin = "refs/remotes/origin/dev";
    let head = "symbolic-ref --quiet refs/remotes/origin/HEAD";
    lab.git.ok(head, &format!("{origin}\n"));
    assert_eq!(lab.revs(), [MAIN_REF, TREE_REF]);
    lab.has_commit(origin);
    let bases = lab.facts().bases;
    assert_eq!(bases[0].rev, origin);
    assert_eq!(bases[0].label, "origin/dev");

    let lab = Lab::new();
    lab.git.ok("symbolic-ref --quiet HEAD", TREE_REF);
    let main = format!("rev-parse --verify --quiet --end-of-options {MAIN_REF}");
    lab.git.set(&main, RunOut::Failed(String::new()));
    lab.has_commit("refs/heads/master");
    assert_eq!(lab.revs(), ["refs/heads/master", TREE_REF]);
    let master = "rev-parse --verify --quiet --end-of-options refs/heads/master";
    lab.git.set(master, RunOut::Failed(String::new()));
    assert_eq!(lab.revs(), [TREE_REF]);
}

#[test]
fn one_branch_is_one_base_and_a_detached_head_is_a_commit() {
    let lab = Lab::new();
    assert_eq!(lab.revs(), [MAIN_REF]);
    lab.git
        .set("symbolic-ref --quiet HEAD", RunOut::Failed(String::new()));
    let bases = lab.facts().bases;
    assert_eq!(bases[1].rev, ID);
    assert_eq!(bases[1].label, "9711d5d");
}

#[test]
fn the_current_branch_is_that_of_the_folder_and_not_of_the_main_checkout() {
    let lab = Lab::new();
    let inside = lab.tree.join("src");
    std::fs::create_dir_all(&inside).unwrap();
    let f = facts(&lab.git, &text(&inside)).unwrap();
    assert_eq!((f.main, f.repo.as_str()), (lab.main.clone(), "app"));
    let at = lab
        .git
        .runs()
        .iter()
        .position(|r| r == "symbolic-ref --quiet HEAD")
        .unwrap();
    assert_eq!(lab.git.places.lock().unwrap()[at], lab.tree);
}

#[test]
fn the_facts_name_the_branches_without_their_refs() {
    let lab = Lab::new();
    lab.git.ok(
        "for-each-ref",
        "refs/heads/main\nrefs/remotes/origin/HEAD\nrefs/remotes/origin/a\n",
    );
    let f = lab.facts();
    assert_eq!(f.branches, ["main"]);
    assert_eq!(f.remotes, ["origin/a"]);
}

#[test]
fn a_repository_that_cannot_have_a_worktree_tab_says_why() {
    let why = |lab: &Lab| facts(&lab.git, &text(&lab.main)).unwrap_err();
    let lab = Lab::new();
    let none = RunOut::Failed(String::new());
    lab.git.set("rev-parse", none);
    assert_eq!(why(&lab), NO_COMMITS);

    let lab = Lab::new();
    lab.git.ok(
        "worktree list",
        &format!("worktree {}\0bare\0\0", git_text(&lab.main)),
    );
    assert_eq!(why(&lab), NOT_ORDINARY);
    // A submodule: git names its git folder as the main checkout.
    let inner = git_text(&lab.main.join(".git"));
    lab.git.ok(
        "worktree list",
        &format!("worktree {inner}\0HEAD {ID}\0detached\0\0"),
    );
    assert_eq!(why(&lab), NOT_ORDINARY);

    let old = "error: unknown switch `z'\nusage: git worktree list [-v | --porcelain]";
    lab.git.set("worktree list", RunOut::Failed(old.into()));
    assert_eq!(why(&lab), OLD_GIT);
    lab.git.ok("worktree list", "junk");
    assert_eq!(why(&lab), BAD_LIST);
    lab.git.set("worktree list", RunOut::Missing);
    assert_eq!(why(&lab), NO_GIT);
}

#[test]
fn a_folder_on_the_network_or_in_no_repository_runs_no_git() {
    let git = Table::default();
    for folder in ["//pc/share/app", r"\\pc\share\app", "", "app"] {
        assert_eq!(facts(&git, folder).unwrap_err(), NOT_LOCAL, "{folder}");
        let cancel = Cancel::never();
        list(&git, &[folder.to_string()], &cancel, &|_| {});
        assert!(check(&git, Path::new(folder), "x", &[]).is_err());
    }
    let t = tempfile::tempdir().unwrap();
    // The temp folder may itself sit in a repository on some machines.
    if find_repo(t.path(), ON_LOCAL_VOLUME).is_none() {
        assert_eq!(facts(&git, &text(t.path())).unwrap_err(), NO_REPO);
    }
    assert!(git.runs().is_empty());
}

/// Not held by a test: a real mapped drive.
#[cfg(windows)]
#[test]
fn a_disk_of_this_computer_is_no_network_drive() {
    let t = tempfile::tempdir().unwrap();
    assert!(!on_network_drive(t.path()));
    assert!(is_local(t.path()));
    assert!(on_network_drive(Path::new(r"\\pc\share\app")));
    assert!(on_network_drive(Path::new(r"\app")));
}

// ---- the place ----

#[test]
fn the_place_is_the_claude_folder_when_it_is_there_or_ignored_else_beside() {
    let lab = Lab::new();
    let ours = lab.main.join(".claude").join("worktrees");
    let place = lab.facts().place;
    assert_eq!(
        (place.dir.as_path(), place.prefix.as_str()),
        (lab.dir.path(), "app-")
    );
    assert_eq!(place.taken, ["app", "app-x"]);
    // Not there, but git ignores it.
    lab.git.ok("check-ignore", "");
    assert_eq!(lab.facts().place.dir, ours);
    // There: nothing is asked.
    lab.git.set("check-ignore", RunOut::TimedOut);
    assert!(facts(&lab.git, &text(&lab.main)).is_err());
    std::fs::create_dir_all(ours.join("old")).unwrap();
    let place = lab.facts().place;
    assert_eq!((place.dir, place.prefix), (ours.clone(), String::new()));
    assert_eq!(place.taken, ["old"]);
    // A file by that name.
    std::fs::remove_dir_all(&ours).unwrap();
    std::fs::write(&ours, "").unwrap();
    assert_eq!(lab.facts().place.dir, lab.dir.path());
}

#[test]
fn a_linked_claude_folder_is_not_used() {
    let lab = Lab::new();
    lab.git.ok("check-ignore", "");
    let far = lab.dir.path().join("far");
    std::fs::create_dir_all(far.join("worktrees")).unwrap();
    crate::accounts::dir_link(&far, &lab.main.join(".claude")).unwrap();
    assert_eq!(lab.facts().place.dir, lab.dir.path());
}

#[test]
fn a_worktree_whose_folder_is_gone_keeps_its_name_taken() {
    let lab = Lab::new();
    std::fs::remove_dir_all(&lab.tree).unwrap();
    assert_eq!(lab.facts().place.taken, ["app", "app-x"]);
}

// ---- create ----

const ADD: &str = "worktree add";

/// Lets the table's git make the worktree for `worktree add`.
fn makes_trees(lab: &Lab) {
    let main = lab.main.clone();
    lab.git.ok(ADD, "");
    lab.git.act(move |run| {
        if run[..2] == ["worktree", "add"] {
            add_tree(&main, "new", Path::new(&run[6]));
        }
    });
}

#[test]
fn create_adds_one_worktree_from_the_base_on_a_new_branch() {
    let lab = Lab::new();
    makes_trees(&lab);
    let f = lab.facts();
    let path = create(&lab.git, &f, "new", MAIN_REF).unwrap();
    assert_eq!(path, lab.dir.path().join("app-new"));
    let runs = lab.git.runs();
    let adds: Vec<&String> = runs.iter().filter(|r| r.starts_with(ADD)).collect();
    let want = format!(
        "worktree add --no-track -b new -- {} {MAIN_REF}",
        text(&path)
    );
    assert_eq!(adds, [&want]);
    // Git's own rules for a name come before everything else that is run.
    let after = &runs[runs
        .iter()
        .position(|r| r.starts_with("check-ref"))
        .unwrap()..];
    assert_eq!(
        after
            .iter()
            .filter(|r| r.starts_with("for-each-ref"))
            .count(),
        1
    );
    assert!(after.last().unwrap().starts_with(ADD));
}

#[test]
fn a_name_git_does_not_take_as_it_is_makes_nothing() {
    let lab = Lab::new();
    makes_trees(&lab);
    let f = lab.facts();
    // Git reads `@{-1}` as the branch before this one and answers with that name.
    lab.git.ok("check-ref-format --branch @{-1}", "main\n");
    for name in ["-x", "--force-with", "", "a..b", "@{-1}", "a b"] {
        let why = create(&lab.git, &f, name, MAIN_REF).unwrap_err();
        assert_eq!(why, "Git does not allow this branch name.", "{name}");
    }
    lab.git.set("check-ref-format", RunOut::TimedOut);
    assert_eq!(create(&lab.git, &f, "new", MAIN_REF).unwrap_err(), TOO_LONG);
    assert!(!lab.git.ran(ADD));
}

#[test]
fn an_existing_target_is_refused_with_no_git_run() {
    let lab = Lab::new();
    makes_trees(&lab);
    let f = lab.facts();
    let before = lab.git.runs().len();
    std::fs::write(lab.dir.path().join("app-new"), "").unwrap();
    let why = create(&lab.git, &f, "new", MAIN_REF).unwrap_err();
    assert!(why.starts_with("There is something at "), "{why}");
    assert!(create(&lab.git, &f, "other", "main").is_err());
    assert_eq!(lab.git.runs().len(), before);
}

#[test]
fn what_changed_since_the_sheet_opened_makes_nothing() {
    type Change = fn(&Lab);
    let changes: [(Change, &str); 4] = [
        (
            |l| l.git.ok("for-each-ref", "refs/heads/new\n"),
            "A branch with this name exists already.",
        ),
        (
            |l| l.git.ok("for-each-ref", "refs/heads/new/a\n"),
            "The branch new/a is in the way.",
        ),
        (
            |l| {
                let gone = git_text(&l.dir.path().join("app-new"));
                let more = format!("\0worktree {gone}\0HEAD {ID}\0detached\0prunable gone\0");
                l.git.ok("worktree list", &l.listing(&more));
            },
            "Git still has a worktree at ",
        ),
        (
            |l| l.git.ok("check-ignore", ""),
            "The place for new worktrees has changed.",
        ),
    ];
    for (change, want) in changes {
        let lab = Lab::new();
        makes_trees(&lab);
        let f = lab.facts();
        change(&lab);
        let why = create(&lab.git, &f, "new", MAIN_REF).unwrap_err();
        assert!(why.starts_with(want), "{why}");
        assert!(!lab.git.ran(ADD));
    }
}

#[test]
fn a_failed_create_names_what_is_left_and_cleans_up_nothing() {
    let lab = Lab::new();
    let f = lab.facts();
    lab.git
        .set(ADD, RunOut::Failed("fatal: disk full\n".into()));
    let why = create(&lab.git, &f, "new", MAIN_REF).unwrap_err();
    assert_eq!(why, "disk full.");
    // Stopped halfway, with the branch and some files there.
    let lab = Lab::new();
    let f = lab.facts();
    lab.git.set(ADD, RunOut::TimedOut);
    let path = lab.dir.path().join("app-new");
    let (half, answers) = (path.clone(), Arc::clone(&lab.git.answers));
    lab.git.act(move |run| {
        if run[..2] == ["worktree", "add"] {
            std::fs::create_dir(&half).unwrap();
            let refs = RunOut::Ok("refs/heads/main\nrefs/heads/new\n".into());
            answers.lock().unwrap().push(("for-each-ref".into(), refs));
        }
    });
    let why = create(&lab.git, &f, "new", MAIN_REF).unwrap_err();
    assert!(why.starts_with(TOO_LONG), "{why}");
    assert!(why.contains("The new branch was made"), "{why}");
    assert!(why.contains(&text(&path)), "{why}");
    assert!(path.is_dir());
}

#[test]
fn a_git_that_says_yes_and_makes_nothing_opens_no_tab() {
    let lab = Lab::new();
    lab.git.ok(ADD, "");
    let why = create(&lab.git, &lab.facts(), "new", MAIN_REF).unwrap_err();
    assert!(why.starts_with("Git made no worktree in "), "{why}");
}

// ---- check ----

#[test]
fn a_clean_worktree_is_cleared_and_every_answer_is_there() {
    let lab = Lab::new();
    let c = lab.check_with(&[text(&lab.main), text(&lab.dir.path().join("app-x2"))]);
    assert_eq!(refusal(&c), None, "{c:?}");
    // The branch by its short name: with `refs/heads/` git would not leave it out, and its own commits would count as
    // kept elsewhere.
    let want = "rev-list --count HEAD --not --exclude=feat/x --branches --remotes";
    assert!(lab.git.ran(want), "{:?}", lab.git.runs());
    let status = "status --porcelain=v2 -z --branch --untracked-files=all --ignored=matching --ignore-submodules=none";
    let at = lab.git.runs().iter().position(|r| r == status).unwrap();
    assert_eq!(lab.git.places.lock().unwrap()[at], lab.tree);
}

#[test]
fn a_detached_worktree_leaves_no_branch_out() {
    let lab = Lab::new();
    let list = lab
        .listing("")
        .replace(&format!("branch {TREE_REF}"), "detached");
    lab.git.ok("worktree list", &list);
    lab.git
        .ok("status", "# branch.oid 97\0# branch.head (detached)\0");
    assert_eq!(lab.why(), None);
    assert!(
        lab.git
            .ran("rev-list --count HEAD --not --branches --remotes")
    );
}

#[test]
fn a_read_that_fails_is_never_a_clean_worktree() {
    for bad in [
        RunOut::Failed(String::new()),
        RunOut::Failed("fatal: x".into()),
        RunOut::TimedOut,
        RunOut::Missing,
        RunOut::Ok(String::new()),
        RunOut::Ok("junk".into()),
    ] {
        for run in ["status", "rev-list"] {
            let lab = Lab::new();
            lab.git.set(run, bad.clone());
            assert_eq!(lab.why(), Some(Refusal::NotRead), "{run} {bad:?}");
        }
        let lab = Lab::new();
        lab.git.set("worktree list", bad.clone());
        let c = check(&lab.git, &lab.main, &git_text(&lab.tree), &[]);
        assert!(c.is_err(), "{bad:?}");
    }
}

#[test]
fn work_that_is_not_saved_refuses() {
    let lab = Lab::new();
    lab.git.ok("status", &format!("{CLEAN}? new\0"));
    assert_eq!(lab.why(), Some(Refusal::Unsaved(1)));
    let lab = Lab::new();
    lab.git.ok("rev-list", "2\n");
    assert_eq!(lab.why(), Some(Refusal::OnlyHere(2)));
    for f in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
    ] {
        let lab = Lab::new();
        std::fs::write(lab.main.join(".git/worktrees/app-x").join(f), "").unwrap();
        assert_eq!(lab.why(), Some(Refusal::UnderWay), "{f}");
    }
    let lab = Lab::new();
    std::fs::create_dir(lab.main.join(".git/worktrees/app-x/rebase-merge")).unwrap();
    assert_eq!(lab.why(), Some(Refusal::UnderWay));
}

/// The status is silent about a file that is marked so, whatever is in it.
#[test]
fn files_git_was_told_not_to_look_at_refuse() {
    let lab = Lab::new();
    lab.git.ok("ls-files", "H a\0h b c\0");
    assert_eq!(lab.why(), Some(Refusal::Hidden(1)));
    // A sparse checkout marks what is not on the disk: nothing is lost there.
    lab.git.ok("ls-files", "H b\0S a\0");
    assert_eq!(lab.why(), None);
    std::fs::write(lab.tree.join("a"), "").unwrap();
    assert_eq!(lab.why(), Some(Refusal::Hidden(1)));
    for bad in [
        RunOut::Failed("fatal: x".into()),
        RunOut::TimedOut,
        RunOut::Ok("H a".into()),
        RunOut::Ok("junk\0".into()),
        RunOut::Ok("x a\0".into()),
        RunOut::Ok("S a\u{FFFD}\0".into()),
    ] {
        lab.git.set("ls-files", bad.clone());
        assert_eq!(lab.why(), Some(Refusal::NotRead), "{bad:?}");
    }
}

#[test]
fn a_locked_worktree_and_the_main_checkout_run_no_slow_read() {
    let lab = Lab::new();
    lab.git.ok("worktree list", &lab.listing("locked usb\0"));
    assert_eq!(lab.why(), Some(Refusal::Locked("usb".into())));
    let c = check(&lab.git, &lab.main, &git_text(&lab.main), &[]).unwrap();
    assert_eq!(refusal(&c), Some(Refusal::Main));
    let made_up = text(&lab.dir.path().join("nope"));
    let c = check(&lab.git, &lab.main, &made_up, &[]).unwrap();
    assert_eq!(refusal(&c), Some(Refusal::NotListed));
    assert!(!lab.git.ran("status"));
}

#[test]
fn a_folder_that_is_not_the_worktree_git_means_refuses() {
    // Gone.
    let lab = Lab::new();
    std::fs::remove_dir_all(&lab.tree).unwrap();
    lab.git.ok("worktree list", &lab.listing("prunable gone\0"));
    assert_eq!(lab.why(), Some(Refusal::Gone));
    // Another repository is there now.
    let lab = Lab::new();
    std::fs::remove_file(lab.tree.join(".git")).unwrap();
    std::fs::create_dir(lab.tree.join(".git")).unwrap();
    std::fs::write(lab.tree.join(".git/HEAD"), "").unwrap();
    assert_eq!(lab.why(), Some(Refusal::OtherRepo));
    // No repository at all.
    let lab = Lab::new();
    std::fs::remove_file(lab.tree.join(".git")).unwrap();
    assert_eq!(lab.why(), Some(Refusal::OtherRepo));
    // The `.git` file of another worktree of the same repository.
    let lab = Lab::new();
    add_tree(&lab.main, "other", &lab.dir.path().join("other"));
    std::fs::copy(lab.dir.path().join("other/.git"), lab.tree.join(".git")).unwrap();
    assert_eq!(lab.why(), Some(Refusal::OtherRepo));
    // The folder was moved, and a link stands in its place.
    let lab = Lab::new();
    let moved = lab.dir.path().join("moved");
    std::fs::rename(&lab.tree, &moved).unwrap();
    crate::accounts::dir_link(&moved, &lab.tree).unwrap();
    assert_eq!(lab.why(), Some(Refusal::Link));
}

#[test]
fn a_tab_in_the_worktree_below_it_or_through_a_link_refuses() {
    let lab = Lab::new();
    let sub = lab.tree.join("src");
    std::fs::create_dir(&sub).unwrap();
    let link = lab.dir.path().join("short");
    crate::accounts::dir_link(&lab.tree, &link).unwrap();
    for open in [&lab.tree, &sub, &link, &link.join("src")] {
        let c = lab.check_with(&[text(&lab.main), text(open)]);
        assert_eq!(refusal(&c), Some(Refusal::Open), "{open:?}");
    }
    // A folder that is gone and one on the network are no reason.
    let gone = text(&lab.dir.path().join("gone"));
    let c = lab.check_with(&[gone, "//pc/share".into()]);
    assert_eq!(refusal(&c), None);
}

// ---- the walk ----

fn walked(root: &Path) -> Walk {
    walk(root, Duration::MAX, &Cancel::never())
}

#[test]
fn a_walk_counts_the_files_and_finds_a_repository_inside() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("w");
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    std::fs::write(root.join(".git"), "12345").unwrap();
    std::fs::write(root.join("a/b/c"), "123").unwrap();
    let want = Walk {
        bytes: 8,
        ..Walk::default()
    };
    assert_eq!(walked(&root), want);
    // A submodule or another worktree has a file, a clone has a folder.
    std::fs::write(root.join("a/.git"), "").unwrap();
    assert!(walked(&root).repo_inside);
    std::fs::remove_file(root.join("a/.git")).unwrap();
    std::fs::create_dir(root.join("a/b/.git")).unwrap();
    assert!(walked(&root).repo_inside);
}

#[test]
fn a_walk_that_does_not_end_or_cannot_read_says_so() {
    let t = tempfile::tempdir().unwrap();
    assert!(walk(t.path(), Duration::ZERO, &Cancel::never()).unreadable);
    assert!(walked(&t.path().join("gone")).unreadable);
    let old = Cancel {
        live: Arc::new(AtomicU64::new(2)),
        run: 1,
    };
    assert!(walk(t.path(), Duration::MAX, &old).unreadable);
}

#[test]
fn a_walk_enters_no_link() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("w");
    let out = t.path().join("w-out");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::create_dir_all(out.join(".git")).unwrap();
    std::fs::write(out.join("big"), "1234567890").unwrap();
    // A link that stays inside.
    crate::accounts::dir_link(&root.join("lib"), &root.join("in")).unwrap();
    assert_eq!(walked(&root), Walk::default());
    // One that leads out: only on Windows could git's delete go through it.
    crate::accounts::dir_link(&out, &root.join("lib/out")).unwrap();
    let want = Walk {
        links_out: cfg!(windows),
        ..Walk::default()
    };
    assert_eq!(walked(&root), want);
}

// ---- the list ----

fn listed(lab: &Lab, folders: &[String], cancel: &Cancel) -> Vec<TreesMsg> {
    let got = Mutex::new(Vec::new());
    list(&lab.git, folders, cancel, &|m| got.lock().unwrap().push(m));
    got.into_inner().unwrap()
}

#[test]
fn the_list_gives_the_rows_then_the_states_then_the_sizes() {
    let lab = Lab::new();
    // Two folders of one repository are one entry.
    let folders = [text(&lab.main), text(&lab.tree)];
    let got = listed(&lab, &folders, &Cancel::never());
    assert_eq!(got.len(), 3, "{got:?}");
    let TreesMsg::Listed { repos, trouble, .. } = &got[0] else {
        panic!("{got:?}");
    };
    assert_eq!(*trouble, None);
    assert_eq!(repos.len(), 1);
    assert_eq!((repos[0].repo.as_str(), &repos[0].main), ("app", &lab.main));
    // The main checkout is not in it.
    assert_eq!(repos[0].trees.len(), 1);
    let name = git_text(&lab.tree);
    assert_eq!(repos[0].trees[0].path, name);
    let TreesMsg::Row {
        path,
        news: RowNews::State { checked, used },
        ..
    } = &got[1]
    else {
        panic!("{got:?}");
    };
    assert_eq!(*path, name);
    assert!(used.is_some() && checked.state.is_some());
    assert_eq!((checked.open_here, checked.walk), (None, None));
    let TreesMsg::Row {
        news: RowNews::Walked(w),
        ..
    } = &got[2]
    else {
        panic!("{got:?}");
    };
    assert!(w.bytes > 0 && !w.unreadable);
}

#[test]
fn a_repository_with_no_extra_worktree_is_not_listed_and_trouble_is_said() {
    let lab = Lab::new();
    let one = format!(
        "worktree {}\0HEAD {ID}\0branch {MAIN_REF}\0\0",
        git_text(&lab.main)
    );
    lab.git.ok("worktree list", &one);
    let folders = [text(&lab.main)];
    let empty = |got: &[TreesMsg], why: Option<&str>| {
        assert!(
            matches!(got, [TreesMsg::Listed { repos, trouble, .. }]
                if repos.is_empty() && trouble.as_deref() == why),
            "{got:?}"
        );
    };
    empty(&listed(&lab, &folders, &Cancel::never()), None);
    lab.git.set("worktree list", RunOut::Missing);
    empty(&listed(&lab, &folders, &Cancel::never()), Some(NO_GIT));
}

#[test]
fn a_list_that_was_left_stops() {
    let lab = Lab::new();
    let live = Arc::new(AtomicU64::new(7));
    let cancel = Cancel {
        live: Arc::clone(&live),
        run: 7,
    };
    // The page is left while the first run goes.
    lab.git.act(move |_| live.store(8, Ordering::SeqCst));
    let got = listed(&lab, &[text(&lab.main)], &cancel);
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(lab.git.runs().len(), 1);
}

// ---- remove ----

const REMOVE: &str = "worktree remove";

#[test]
fn remove_releases_the_folder_and_then_runs_git_once_without_force() {
    let lab = Lab::new();
    let c = lab.check_with(&[]);
    lab.git.ok(REMOVE, "");
    let tree = lab.tree.clone();
    lab.git.act(move |run| {
        if run[..2] == ["worktree", "remove"] {
            std::fs::remove_dir_all(&tree).unwrap();
        }
    });
    let before = lab.git.runs().len();
    let release = |p: &str| lab.git.runs.lock().unwrap().push(format!("release {p}"));
    let got = remove(&lab.git, &lab.main, &c, &release);
    assert_eq!(got, Ok(Removed { left: false }));
    let name = git_text(&lab.tree);
    assert_eq!(
        lab.git.runs()[before..],
        [format!("release {name}"), format!("{REMOVE} -- {name}")]
    );
    assert_eq!(*lab.git.places.lock().unwrap().last().unwrap(), lab.main);
}

#[test]
fn nothing_is_removed_without_a_clean_check() {
    let lab = Lab::new();
    let mut c = lab.check_with(&[]);
    c.walk = None;
    let open = lab.check_with(&[text(&lab.tree)]);
    let before = lab.git.runs().len();
    for (c, why) in [
        (Checked::default(), Refusal::NotListed),
        (c, Refusal::NotRead),
        (open, Refusal::Open),
    ] {
        let got = remove(&lab.git, &lab.main, &c, &|_| panic!("released"));
        assert_eq!(got, Err(why.words()));
    }
    assert_eq!(lab.git.runs().len(), before);
}

#[test]
fn a_folder_git_leaves_behind_is_told_and_kept() {
    let lab = Lab::new();
    let c = lab.check_with(&[]);
    let run = || remove(&lab.git, &lab.main, &c, &|_| {});
    // Git says all went well.
    lab.git.ok(REMOVE, "");
    assert_eq!(run(), Ok(Removed { left: true }));
    // Git could not delete it all, and still lists the worktree.
    let busy = "error: failed to delete 'x': Permission denied";
    lab.git.set(REMOVE, RunOut::Failed(busy.into()));
    assert_eq!(
        run(),
        Err("failed to delete 'x': Permission denied.".into())
    );
    // Or it forgot the worktree all the same.
    let one = format!(
        "worktree {}\0HEAD {ID}\0branch {MAIN_REF}\0\0",
        git_text(&lab.main)
    );
    lab.git.ok("worktree list", &one);
    assert_eq!(run(), Ok(Removed { left: true }));
    lab.git.set(REMOVE, RunOut::TimedOut);
    let why = run().unwrap_err();
    assert!(
        why.starts_with(TOO_LONG) && why.contains(&text(&lab.tree)),
        "{why}"
    );
    assert!(lab.tree.is_dir());
}

// ---- real git, by hand ----

/// Runs the installed git as it is, with nothing of [`git`]'s own.
fn plain(at: &Path, args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
    match ProcRunner.run("git", &args, Some(at), READ_TIMEOUT) {
        RunOut::Ok(text) => text,
        out => panic!("{args:?}: {out:?}"),
    }
}

/// A real repository with one commit in a temp folder.
fn real_repo(dir: &Path) -> PathBuf {
    let main = dir.join("app");
    std::fs::create_dir(&main).unwrap();
    plain(&main, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        plain(&main, &["config", key, value]);
    }
    std::fs::write(main.join("a"), "a").unwrap();
    plain(&main, &["add", "a"]);
    plain(&main, &["commit", "-q", "-m", "one"]);
    main
}

/// Run by hand: `cargo nextest run -p flare --run-ignored only -E 'test(trees_work)'`. No hook runs for a new
/// worktree, a check or a removal: not one in the hooks folder and not one set in git's config.
#[test]
#[ignore]
fn a_real_worktree_is_made_and_removed_and_no_hook_runs() {
    let t = tempfile::tempdir().unwrap();
    let main = real_repo(t.path());
    let ran = t.path().join("ran");
    let script = format!("echo ran >> '{}'", git_text(&ran));
    let hook = main.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let hooks = git_text(&main.join(".git/hooks"));
    plain(&main, &["config", "core.hooksPath", &hooks]);
    // The names are not the events, so this shows that the events themselves are off.
    for event in HOOK_EVENTS {
        plain(&main, &["config", &format!("hook.t-{event}.event"), event]);
        plain(
            &main,
            &["config", &format!("hook.t-{event}.command"), &script],
        );
    }
    // They do run for a git that is not Flare's.
    plain(
        &main,
        &["worktree", "add", "-q", "-b", "control", "../control"],
    );
    assert!(ran.is_file());
    std::fs::remove_file(&ran).unwrap();

    let git = ProcRunner;
    let f = facts(&git, &text(&main)).unwrap();
    let path = create(&git, &f, "feat/new", MAIN_REF).unwrap();
    assert!(path.join("a").is_file());
    std::fs::create_dir(path.join("target")).unwrap();
    std::fs::write(path.join("target/x"), "x").unwrap();
    std::fs::write(main.join(".git/info/exclude"), "target/\n").unwrap();
    let c = check(&git, &main, &git_text(&path), &[]).unwrap();
    assert_eq!(refusal(&c), None, "{c:?}");
    assert_eq!(c.state.as_ref().unwrap().ignored, ["target/"]);
    assert_eq!(
        remove(&git, &main, &c, &|_| {}),
        Ok(Removed { left: false })
    );
    assert!(!path.exists());
    // The branch stays.
    assert!(plain(&main, &["branch", "--list", "feat/new"]).contains("feat/new"));
    assert!(!ran.exists(), "{:?}", std::fs::read_to_string(&ran));
}

/// Run by hand, like the test above.
#[test]
#[ignore]
fn a_real_worktree_with_work_in_it_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let main = real_repo(t.path());
    let git = ProcRunner;
    let f = facts(&git, &text(&main)).unwrap();
    let path = create(&git, &f, "new", MAIN_REF).unwrap();
    let why = || refusal(&check(&git, &main, &git_text(&path), &[]).unwrap());
    assert_eq!(why(), None);
    for (on, off) in [
        ("--assume-unchanged", "--no-assume-unchanged"),
        ("--skip-worktree", "--no-skip-worktree"),
    ] {
        plain(&path, &["update-index", on, "a"]);
        assert_eq!(why(), Some(Refusal::Hidden(1)), "{on}");
        plain(&path, &["update-index", off, "a"]);
        assert_eq!(why(), None, "{off}");
    }
    std::fs::write(path.join("a"), "changed").unwrap();
    assert_eq!(why(), Some(Refusal::Unsaved(1)));
    plain(&path, &["checkout", "-q", "--", "a"]);
    std::fs::write(path.join("b"), "new").unwrap();
    assert_eq!(why(), Some(Refusal::Unsaved(1)));
    plain(&path, &["add", "b"]);
    plain(&path, &["commit", "-q", "-m", "two"]);
    assert_eq!(why(), Some(Refusal::OnlyHere(1)));
    // Another branch has the commit too.
    plain(&main, &["branch", "copy", "new"]);
    assert_eq!(why(), None);
    plain(
        &main,
        &["worktree", "lock", "--reason", "usb", &text(&path)],
    );
    assert_eq!(why(), Some(Refusal::Locked("usb".into())));
    assert!(path.is_dir());
}
