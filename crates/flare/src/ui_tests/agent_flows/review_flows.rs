//! The Changes panel's git sources through the real window controller: a git that answers from a table, a tab in a
//! folder that is a repo to `find_repo`, and what the window shows.
//!
//! Held here: a read runs off the UI thread, once when a git source begins to show in front, once when a turn ends there
//! and once when the source is pressed again; a closed panel and a tab behind read nothing; what is asked during a read
//! is one more read; an answer for a source since left never shows. And a diff's long lines: wrapped to the panel's
//! width by the one setting, made again once when a new width holds still, with the reader's line kept at the top. And
//! lines selected inside one part of the diff, the note field, and each tab's own notes. And all of it with the keys alone.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::ThreadId;

use flare_surfaces::PanelKind;
use slint::ModelRc;
use slint::platform::{Key, PointerEventButton};

use super::*;
use crate::git_watch::{BytesOut, RunOut, Runner};
use crate::{ConvoDiffRow, ConvoFileRow};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const SESSION_B: &str = "11111111-2222-4333-8444-555555555555";
const SESSION: i32 = 0;
const UNCOMMITTED: i32 = 1;
const BRANCH: i32 = 2;

/// What git says; a test changes it as a command or a person would.
#[derive(Default)]
struct FakeGit {
    files: Mutex<Vec<String>>,
    diff: Mutex<String>,
    /// While set, a list read waits.
    hold: AtomicBool,
    lists: AtomicUsize,
    diffs: AtomicUsize,
    threads: Mutex<Vec<ThreadId>>,
}

impl FakeGit {
    fn set_files(&self, names: &[&str]) {
        *self.files.lock().unwrap() = names.iter().map(|n| (*n).to_string()).collect();
    }

    fn set_diff(&self, lines: &str) {
        let count = lines.lines().count();
        *self.diff.lock().unwrap() = format!("diff --git a/x b/x\n@@ -0,0 +7,{count} @@\n{lines}");
    }

    fn lists(&self) -> usize {
        self.lists.load(Ordering::SeqCst)
    }

    fn diffs(&self) -> usize {
        self.diffs.load(Ordering::SeqCst)
    }

    fn hold(&self, on: bool) {
        self.hold.store(on, Ordering::SeqCst);
    }
}

impl Runner for FakeGit {
    fn run(&self, _: &str, _: &[String], _: Option<&Path>, _: Duration) -> RunOut {
        panic!("the review reads bytes");
    }

    fn run_bytes(
        &self,
        _: &str,
        args: &[String],
        _: Option<&Path>,
        _: Duration,
        _: usize,
    ) -> BytesOut {
        let has = |a: &str| args.iter().any(|x| x == a);
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        let files = self.files.lock().unwrap().clone();
        let text = if has("config") {
            return BytesOut::Failed(String::new());
        } else if has("status") {
            self.lists.fetch_add(1, Ordering::SeqCst);
            let end = Instant::now() + Duration::from_secs(5);
            while self.hold.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(2));
            }
            let mut s = format!("# branch.oid {OID}\0");
            for f in &files {
                s.push_str(&format!("1 .M N... 100644 100644 100644 {OID} {OID} {f}\0"));
            }
            s
        } else if has("for-each-ref") {
            format!("refs/heads/main\0{OID}\n")
        } else if has("merge-base") {
            format!("{OID}\n")
        } else if has("--raw") {
            let raw = files
                .iter()
                .map(|f| format!(":100644 100644 {OID} {OID} M\0{f}\0"));
            let counts = files.iter().map(|f| format!("12\t3\t{f}\0"));
            raw.chain(counts).collect()
        } else {
            self.diffs.fetch_add(1, Ordering::SeqCst);
            self.diff.lock().unwrap().clone()
        };
        BytesOut::Done {
            out: text.into_bytes(),
            cut: false,
        }
    }
}

/// A folder that is a repo to Flare, and its path as a tab has it.
fn repo() -> (tempfile::TempDir, String) {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join(".git")).unwrap();
    std::fs::write(t.path().join(".git/HEAD"), "ref: refs/heads/x\n").unwrap();
    let path = t.path().to_string_lossy().into_owned();
    (t, path)
}

/// The window with this git.
fn with_git(scale: f32) -> (Fx, Arc<FakeGit>) {
    let f = Fx::with(
        Opts {
            scale,
            ..Opts::default()
        },
        |_| {},
    );
    let git = Arc::new(FakeGit::default());
    git.set_files(&["src/a.rs"]);
    git.set_diff("+one\n");
    f.ctl.borrow_mut().set_review_runner(git.clone());
    (f, git)
}

fn open(f: &Fx, id: &str) {
    assert!(f.ctl.borrow_mut().open_convo_panel(id, PanelKind::Changes));
    f.pump();
}

fn source(f: &Fx, i: i32) {
    f.h.comp.invoke_panel_convo_source_picked(i);
    f.pump();
}

fn front(f: &Fx, id: &str) {
    {
        let mut c = f.ctl.borrow_mut();
        c.model_mut().pick(id);
        c.refresh();
    }
    f.pump();
}

fn files(f: &Fx) -> Vec<ConvoFileRow> {
    f.h.comp.get_panel_convo_files().iter().collect()
}

fn names(f: &Fx) -> Vec<String> {
    files(f).iter().map(|r| r.name.to_string()).collect()
}

fn lines(f: &Fx) -> Vec<String> {
    f.h.comp
        .get_panel_convo_rows()
        .iter()
        .map(|r| format!("{}:{}", r.new_no, r.text))
        .collect()
}

/// Time for a read that should not be there to come.
fn wait_a_while(f: &Fx) {
    for _ in 0..10 {
        f.step(100);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An agent's turn in the tab of `cwd`: it starts, and it ends.
fn turn(f: &Fx, cwd: &str, id: &str) {
    f.say(cwd, W);
    f.pump_until("the turn", |f| f.ctl.borrow().hub().working(id));
    f.say(cwd, D);
    f.pump_until("its end", |f| !f.ctl.borrow().hub().working(id));
    f.pump();
}

#[test]
fn picking_a_source_reads_it_once_off_the_ui_thread_and_a_press_reads_again() {
    for scale in [1.0f32, 2.25] {
        let (f, git) = with_git(scale);
        let (_t, dir) = repo();
        let id = f.tabs(&[&dir]).remove(0);
        open(&f, &id);
        assert!(f.h.comp.get_panel_convo_sources_visible(), "a local tab");
        assert_eq!(f.h.comp.get_panel_convo_source(), SESSION, "the first one");
        wait_a_while(&f);
        assert_eq!(git.lists(), 0, "the session reads no git");
        source(&f, UNCOMMITTED);
        f.pump_until("the list", |f| files(f).len() == 1);
        assert_eq!(f.h.comp.get_panel_convo_source(), UNCOMMITTED);
        let row = files(&f).remove(0);
        assert_eq!(row.path.as_str(), "src/a.rs");
        assert_eq!((row.name.as_str(), row.dir.as_str()), ("a.rs", "src"));
        assert_eq!((row.added.as_str(), row.removed.as_str()), ("+12", "-3"));
        assert_eq!(row.state.as_str(), "not staged");
        assert_eq!(f.h.comp.get_panel_sub().as_str(), "1 file");
        assert_eq!(f.h.comp.get_panel_note().as_str(), "");
        wait_a_while(&f);
        assert_eq!(git.lists(), 1, "one read, no timer");
        // A pick reads that file only, and shows it with the file's own line numbers.
        f.h.comp.invoke_panel_convo_select("src/a.rs".into());
        f.pump_until("the diff", |f| {
            lines(f).last().map(String::as_str) == Some("7:one")
        });
        assert_eq!((git.lists(), git.diffs()), (1, 1));
        assert_eq!(
            f.h.comp.get_panel_convo_selected_label().as_str(),
            "src/a.rs"
        );
        // The source on show, pressed again: the list and the picked file are read again.
        git.set_diff("+one\n+two\n");
        source(&f, UNCOMMITTED);
        f.pump_until("the new diff", |f| {
            lines(f).last().map(String::as_str) == Some("8:two")
        });
        assert_eq!((git.lists(), git.diffs()), (2, 2));
        // Back to the session: its own words, no rows of git's.
        source(&f, SESSION);
        assert!(files(&f).is_empty() && lines(&f).is_empty());
        assert_eq!(f.h.comp.get_panel_convo_selected().as_str(), "");
        let ui = std::thread::current().id();
        assert!(
            git.threads.lock().unwrap().iter().all(|t| *t != ui),
            "git ran on the UI thread"
        );
    }
}

#[test]
fn a_turn_that_ends_in_front_reads_again_and_a_file_that_is_gone_goes_back_to_the_list() {
    let (f, git) = with_git(1.0);
    git.set_files(&["a.rs", "b.rs"]);
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 2);
    f.h.comp.invoke_panel_convo_select("b.rs".into());
    f.pump_until("the diff", |f| !lines(f).is_empty());
    assert_eq!(git.lists(), 1);
    git.set_files(&["a.rs", "c.rs"]);
    turn(&f, &dir, &id);
    f.pump_until("the new list", |f| names(f) == ["a.rs", "c.rs"]);
    assert_eq!(git.lists(), 2, "one read for the turn");
    assert_eq!(f.h.comp.get_panel_convo_selected().as_str(), "");
    assert!(lines(&f).is_empty());
}

#[test]
fn a_closed_panel_and_a_tab_behind_read_nothing_until_they_show() {
    let (f, git) = with_git(1.0);
    let (_t, dir) = repo();
    let (_u, other) = repo();
    let ids = f.tabs(&[&other, &dir]);
    open(&f, &ids[1]);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 1);
    assert_eq!(git.lists(), 1);
    // Behind another tab: a turn ends there, and nothing is read until it comes to front.
    front(&f, &ids[0]);
    assert!(!f.h.comp.get_panel_convo_sources_visible());
    turn(&f, &dir, &ids[1]);
    wait_a_while(&f);
    assert_eq!(git.lists(), 1, "a tab behind");
    git.set_files(&["b.rs"]);
    front(&f, &ids[1]);
    f.pump_until("the new list", |f| names(f) == ["b.rs"]);
    assert_eq!(git.lists(), 2);
    // Closed: the rows go, a turn reads nothing, and the source is still there when it opens.
    f.h.comp.invoke_panel_close();
    f.pump();
    assert!(!f.ctl.borrow().convo().active(), "nothing is kept");
    assert!(files(&f).is_empty());
    turn(&f, &dir, &ids[1]);
    wait_a_while(&f);
    assert_eq!(git.lists(), 2, "a closed panel");
    assert!(f.ctl.borrow_mut().toggle_front_panel());
    f.pump_until("the list again", |f| names(f) == ["b.rs"]);
    assert_eq!(f.h.comp.get_panel_convo_source(), UNCOMMITTED);
    assert_eq!(git.lists(), 3);
}

#[test]
fn what_is_asked_during_a_read_is_one_more_read_and_a_source_since_left_never_shows() {
    let (f, git) = with_git(1.0);
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    git.hold(true);
    source(&f, UNCOMMITTED);
    f.pump_until("the first read", |_| git.lists() == 1);
    assert_eq!(
        f.h.comp.get_panel_note().as_str(),
        "Reading the changes\u{2026}"
    );
    for _ in 0..3 {
        source(&f, UNCOMMITTED);
    }
    source(&f, BRANCH);
    assert_eq!(git.lists(), 1, "one at a time");
    git.hold(false);
    // The first answer has "not staged"; a branch's plain change has no word.
    f.pump_until("the branch", |f| {
        assert!(
            files(f).iter().all(|r| r.state.is_empty()),
            "the old source"
        );
        files(f).len() == 1
    });
    wait_a_while(&f);
    assert_eq!(git.lists(), 2, "four asks were one read");
    assert_eq!(f.h.comp.get_panel_convo_source(), BRANCH);
}

#[test]
fn hidden_characters_are_marks_in_the_list_the_bar_and_the_lines() {
    let (f, git) = with_git(1.0);
    let path = "d/a\u{202E}b.rs";
    git.set_files(&[path]);
    git.set_diff("+x\u{200B}y\n");
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 1);
    assert_eq!(names(&f), ["a<U+202E>b.rs"]);
    f.h.comp.invoke_panel_convo_select(path.into());
    f.pump_until("the diff", |f| !lines(f).is_empty());
    assert_eq!(lines(&f)[1], "7:x<U+200B>y");
    assert_eq!(
        f.h.comp.get_panel_convo_selected_label().as_str(),
        "d/a<U+202E>b.rs"
    );
    assert_eq!(f.h.comp.get_panel_convo_selected().as_str(), path);
}

#[test]
fn the_path_of_a_git_diff_opens_the_repos_file_and_a_program_shows_nothing() {
    let (f, git) = with_git(1.0);
    git.set_files(&["sub/notes.txt", "sub/run.exe"]);
    let (t, _) = repo();
    let sub = t.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("notes.txt"), "kept").unwrap();
    std::fs::write(sub.join("run.exe"), "MZ").unwrap();
    // The tab is in a folder of the repo: git's paths are from the top.
    let id = f.tabs(&[&sub.to_string_lossy()]).remove(0);
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 2);
    f.h.comp.invoke_panel_convo_open("sub/run.exe".into());
    f.h.comp.invoke_panel_convo_open("sub/other.txt".into());
    wait_a_while(&f);
    assert_eq!(f.h.comp.get_panel_kind(), 4);
    f.h.comp.invoke_panel_convo_open("sub/notes.txt".into());
    f.pump_until("the file", |f| f.h.comp.get_panel_kind() == 2);
    assert_eq!(f.h.comp.get_panel_title().as_str(), "notes.txt");
}

#[test]
fn a_new_claude_session_does_not_change_the_source() {
    let (f, git) = with_git(1.0);
    let claude = tempfile::tempdir().unwrap();
    f.ctl
        .borrow_mut()
        .set_convo_claude_dir(Some(claude.path().to_path_buf()));
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    let hook = |s: &str| format!("\x1b]777;flare-agent;state=working;session={s}\x07");
    f.say(&dir, &hook(SESSION_A));
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub().claude_session(&id) == Some(SESSION_A)
    });
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 1);
    f.h.comp.invoke_panel_convo_select("src/a.rs".into());
    f.pump_until("the diff", |f| !lines(f).is_empty());
    f.say(&dir, &hook(SESSION_B));
    f.pump_until("the new session", |f| {
        f.ctl.borrow().convo().session_of(&id) == Some(SESSION_B)
    });
    wait_a_while(&f);
    assert_eq!(f.h.comp.get_panel_convo_source(), UNCOMMITTED);
    assert_eq!(f.h.comp.get_panel_convo_selected().as_str(), "src/a.rs");
    assert_eq!(git.lists(), 1, "a session is no turn that ended");
}

#[test]
fn a_remote_tab_has_no_source_switch_and_no_row_and_reads_nothing() {
    let (f, git) = with_git(1.0);
    let id = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, true);
    f.pump_until("the remote tab", |f| f.remote.made().len() == 1);
    assert!(f.ctl.borrow().convo_menu_rows(&id).is_empty());
    open(&f, &id);
    assert_eq!(f.h.comp.get_panel_kind(), 4);
    assert!(!f.h.comp.get_panel_convo_sources_visible());
    source(&f, UNCOMMITTED);
    wait_a_while(&f);
    assert_eq!(f.h.comp.get_panel_convo_source(), SESSION);
    assert_eq!(git.lists(), 0);
}

#[test]
fn what_is_missing_is_said_in_plain_words() {
    // No git was given, so the app's tests have none.
    let f = Fx::new();
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the reason", |f| {
        f.h.comp.get_panel_note().as_str() == "Git was not found on this computer."
    });
    // A git that answers now, and has nothing to say.
    let git = Arc::new(FakeGit::default());
    f.ctl.borrow_mut().set_review_runner(git.clone());
    source(&f, UNCOMMITTED);
    f.pump_until("the empty words", |f| {
        f.h.comp.get_panel_note().as_str() == "No changes."
    });
    assert_eq!(git.lists(), 1);
}

// ---- long lines ----

/// A window with the diff of one file on show: these lines, all added, the first one line 7.
fn in_diff(
    scale: f32,
    layout: TabLayout,
    added: &[String],
) -> (Fx, Arc<FakeGit>, tempfile::TempDir) {
    let (f, git) = with_git(scale);
    set_tab_layout(&f.prefs, layout);
    f.pump();
    git.set_diff(&added.iter().map(|l| format!("+{l}\n")).collect::<String>());
    let (t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    source(&f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 1);
    assert!(
        !f.h.comp.get_panel_wrap_button_visible(),
        "none in the list"
    );
    f.h.comp.invoke_panel_convo_select("src/a.rs".into());
    f.pump_until("the diff", |f| !lines(f).is_empty());
    assert!(f.h.comp.get_panel_shown());
    (f, git, t)
}

fn long(n: usize) -> String {
    format!("{n} {}", "word ".repeat(50).trim_end())
}

fn diff_model(f: &Fx) -> ModelRc<ConvoDiffRow> {
    f.h.comp.get_panel_convo_rows()
}

/// The line of the diff at the top of the view.
fn top(f: &Fx) -> i32 {
    let first = usize::try_from(f.h.comp.get_panel_convo_diff_first()).unwrap();
    diff_model(f).row_data(first).expect("a row").line
}

fn fits(f: &Fx) -> bool {
    f.h.comp.get_panel_convo_wrapped_cols() == f.h.comp.get_panel_convo_wrap_cols()
}

#[test]
fn a_long_line_of_a_diff_wraps_and_the_button_flips_the_one_setting() {
    for scale in [1.0f32, 2.25] {
        let line = long(1);
        let (f, git, _t) = in_diff(scale, TabLayout::Horizontal, &[line.clone(), "end".into()]);
        assert!(f.h.comp.get_panel_wrap_button_visible());
        assert!(f.h.comp.get_panel_wrap_on() && fits(&f));
        let rows: Vec<ConvoDiffRow> = diff_model(&f).iter().collect();
        assert!(rows.len() > 5, "scale {scale}: {} rows", rows.len());
        let numbers: Vec<&str> = rows
            .iter()
            .map(|r| r.new_no.as_str())
            .filter(|n| !n.is_empty())
            .collect();
        assert_eq!(numbers, ["7", "8"], "scale {scale}: one number a line");
        let joined: String = rows
            .iter()
            .filter(|r| r.line == 1)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(joined, line, "scale {scale}: nothing is lost");
        // Off: one row a line, as it was before diffs wrapped.
        f.h.comp.invoke_panel_wrap_toggled();
        f.pump();
        assert!(!flare_settings::term_prefs::wrap_previews(&f.prefs));
        assert_eq!(f.h.comp.get_panel_convo_wrapped_cols(), 0);
        let whole = format!("7:{line}");
        assert_eq!(lines(&f)[1..], [whole, "8:end".to_string()]);
        // The Settings page writes the same key.
        flare_settings::term_prefs::set_wrap_previews(&f.prefs, true);
        f.pump();
        f.ctl.borrow_mut().refresh();
        assert_eq!(diff_model(&f).row_count(), rows.len(), "scale {scale}");
        assert!(fits(&f));
        assert_eq!(git.diffs(), 1, "a wrap reads nothing");
    }
}

#[test]
fn a_splitter_drag_makes_the_rows_of_a_diff_again_once_after_the_release() {
    for scale in [1.0f32, 2.25] {
        let added: Vec<String> = (0..40).map(long).collect();
        let (f, _git, _t) = in_diff(scale, TabLayout::Horizontal, &added);
        let c = &f.h.comp;
        let (before, cols) = (diff_model(&f), c.get_panel_convo_wrap_cols());
        let x = c.get_panel_splitter_x() + c.get_panel_splitter_w() / 2.0;
        let y = c.get_grid_top() + 200.0;
        f.h.move_to(x, y);
        f.h.press(x, y, PointerEventButton::Left);
        assert!(c.get_panel_splitting(), "scale {scale}");
        for k in 1..=8 {
            f.h.move_to(x - 20.0 * k as f32, y);
            f.h.advance(0);
            f.pump();
            assert!(diff_model(&f) == before, "scale {scale}, step {k}");
        }
        assert!(c.get_panel_convo_wrap_cols() > cols, "scale {scale}: wider");
        f.step(500);
        assert!(diff_model(&f) == before, "scale {scale}: a rest while held");
        f.h.release(x - 160.0, y, PointerEventButton::Left);
        f.pump();
        assert!(!c.get_panel_splitting(), "scale {scale}");
        assert!(diff_model(&f) == before, "scale {scale}: not at once");
        f.step(200);
        let after = diff_model(&f);
        assert!(after != before, "scale {scale}: made for the new width");
        assert!(fits(&f), "scale {scale}");
        f.step(500);
        f.ctl.borrow_mut().refresh();
        f.step(500);
        assert!(diff_model(&f) == after, "scale {scale}: once");
    }
}

#[test]
fn a_window_edge_that_moves_makes_the_rows_of_a_diff_again_once_when_it_holds_still() {
    let added: Vec<String> = (0..40).map(long).collect();
    let (f, _git, _t) = in_diff(1.0, TabLayout::Horizontal, &added);
    let before = diff_model(&f);
    // Steps closer together than the wait: the width moves as under a window edge.
    for share in [0.44f32, 0.48, 0.52, 0.56] {
        f.h.comp.set_panel_share(share);
        f.h.advance(60);
        assert!(!fits(&f), "the width moved");
        assert!(diff_model(&f) == before, "still moving at {share}");
    }
    f.h.advance(200);
    assert!(diff_model(&f) != before && fits(&f));
}

#[test]
fn the_sidebars_slide_makes_the_rows_of_a_diff_again_once() {
    let added: Vec<String> = (0..40).map(long).collect();
    let (f, _git, _t) = in_diff(1.0, TabLayout::Vertical, &added);
    f.step(400);
    let mut seen = diff_model(&f);
    let cols = f.h.comp.get_panel_convo_wrap_cols();
    f.ctl.borrow_mut().toggle_sidebar();
    let mut made = 0;
    for _ in 0..80 {
        f.clock.set(f.clock.get() + 16);
        f.h.advance(16);
        f.pump();
        let now = diff_model(&f);
        if now != seen {
            made += 1;
            seen = now;
        }
    }
    assert_ne!(
        f.h.comp.get_panel_convo_wrap_cols(),
        cols,
        "the slide changed the width"
    );
    assert!(fits(&f));
    assert_eq!(made, 1, "made {made} times for one slide");
}

#[test]
fn a_new_wrap_keeps_the_readers_line_at_the_top() {
    for scale in [1.0f32, 2.25] {
        let added: Vec<String> = (0..200).map(long).collect();
        let (f, _git, _t) = in_diff(scale, TabLayout::Horizontal, &added);
        let at = diff_model(&f)
            .iter()
            .position(|r| r.line == 90)
            .expect("line 90");
        // Its second row is at the top: the line counts, not the row.
        f.h.comp
            .invoke_panel_convo_diff_scroll_to_row(at as i32 + 1);
        f.h.advance(0);
        assert_eq!(top(&f), 90, "scale {scale}");
        let rows = diff_model(&f).row_count();
        f.h.comp.invoke_panel_splitter_released(0.6);
        f.pump();
        f.step(200);
        assert!(diff_model(&f).row_count() < rows, "scale {scale}: wider");
        assert_eq!(top(&f), 90, "scale {scale}: another width");
        for what in ["off", "on"] {
            f.h.comp.invoke_panel_wrap_toggled();
            f.pump();
            assert_eq!(top(&f), 90, "scale {scale}: wrap {what}");
        }
    }
}

// ---- lines and notes ----

/// The middle of line `n` of the diff on show (`ConvoDiffRow.line`), whose rows are not wrapped.
fn line_at(f: &Fx, n: i32) -> (f32, f32) {
    let c = &f.h.comp;
    let bar = (30.0 * f.scale).round() / f.scale;
    let row = (n - c.get_panel_convo_diff_first()) as f32 + 0.5;
    (
        c.get_panel_body_x() + c.get_panel_body_w() / 2.0,
        c.get_panel_body_y() + bar + row * c.get_panel_convo_diff_row_h(),
    )
}

fn click_line(f: &Fx, n: i32) {
    let (x, y) = line_at(f, n);
    f.h.click(x, y);
    f.pump();
}

fn selected(f: &Fx) -> (i32, i32) {
    (
        f.h.comp.get_panel_convo_sel_a(),
        f.h.comp.get_panel_convo_sel_b(),
    )
}

fn label(f: &Fx) -> String {
    f.h.comp.get_panel_convo_note_label().to_string()
}

fn draft(f: &Fx) -> String {
    f.h.comp.get_panel_convo_note_draft().to_string()
}

/// The person clicks the note field and types.
fn type_note(f: &Fx, text: &str) {
    let c = &f.h.comp;
    assert!(c.get_panel_convo_note_shown(), "the field is there");
    f.h.click(
        c.get_panel_body_x() + 40.0,
        c.get_panel_convo_note_y() + 38.0,
    );
    f.h.advance(0);
    f.h.key_text(text);
    f.pump();
}

fn add_note(f: &Fx) {
    let c = &f.h.comp;
    f.h.click(
        c.get_panel_body_x() + c.get_panel_body_w() - 30.0,
        c.get_panel_convo_note_y() + 38.0,
    );
    f.pump();
}

fn notes(f: &Fx) -> Vec<String> {
    f.h.comp
        .get_panel_convo_notes()
        .iter()
        .map(|n| format!("{}, {}: {}", n.path, n.place, n.text))
        .collect()
}

/// The repo's diff on show in the tab `id`, in front.
fn show_diff(f: &Fx, id: &str) {
    open(f, id);
    source(f, UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 1);
    f.h.comp.invoke_panel_convo_select("src/a.rs".into());
    f.pump_until("the diff", |f| !lines(f).is_empty());
}

#[test]
fn a_click_a_drag_and_a_shift_click_select_lines_of_one_part() {
    for scale in [1.0f32, 2.25] {
        let (f, git, _t) = in_diff(scale, TabLayout::Horizontal, &["x".into()]);
        *git.diff.lock().unwrap() = "diff --git a/x b/x\n@@ -0,0 +7,3 @@\n+a\n+b\n+c\n\
                                     @@ -20,1 +30,2 @@\n-old\n+new\n+x\n"
            .into();
        source(&f, UNCOMMITTED);
        f.pump_until("both parts", |f| lines(f).len() == 8);
        click_line(&f, 2);
        assert_eq!(selected(&f), (2, 2), "scale {scale}");
        assert_eq!(label(&f), "Note on line 8");
        assert!(f.h.comp.get_panel_has_focus(), "scale {scale}: the keys");
        // Down, and past the next header: it stops there.
        f.h.drag(line_at(&f, 1), line_at(&f, 7), 6);
        assert_eq!(selected(&f), (1, 3), "scale {scale}: down");
        assert_eq!(label(&f), "Note on lines 7 to 9");
        f.h.drag(line_at(&f, 7), line_at(&f, 1), 6);
        assert_eq!(selected(&f), (5, 7), "scale {scale}: up");
        assert_eq!(label(&f), "Note on lines 30 to 31");
        click_line(&f, 5);
        assert_eq!(label(&f), "Note on removed line 20");
        // Shift goes on from the pressed line.
        let shift = |down: bool| {
            let text = String::from(char::from(slint::platform::Key::Shift)).into();
            f.h.comp.window().dispatch_event(if down {
                slint::platform::WindowEvent::KeyPressed { text }
            } else {
                slint::platform::WindowEvent::KeyReleased { text }
            });
        };
        click_line(&f, 6);
        shift(true);
        click_line(&f, 7);
        shift(false);
        assert_eq!(selected(&f), (6, 7), "scale {scale}: Shift");
        // A header is no line.
        click_line(&f, 4);
        assert_eq!(selected(&f), (-1, -1), "scale {scale}");
        assert!(!f.h.comp.get_panel_convo_note_shown());
    }
}

#[test]
fn a_note_is_typed_added_and_removed_and_the_shell_gets_nothing() {
    for scale in [1.0f32, 2.25] {
        let (f, _git, t) = in_diff(scale, TabLayout::Horizontal, &["one".into(), "two".into()]);
        let shell = f.shell(&t.path().to_string_lossy());
        let before = shell.written();
        click_line(&f, 1);
        type_note(&f, "why?");
        assert_eq!(draft(&f), "why?", "scale {scale}");
        assert_eq!(
            f.key(KeyEvent::new("w", "KeyW")),
            KeyOutcome::Slint,
            "scale {scale}: the field's, not the shell's"
        );
        add_note(&f);
        assert_eq!(notes(&f), ["src/a.rs, line 7: why?"], "scale {scale}");
        assert_eq!((selected(&f), draft(&f)), ((-1, -1), String::new()));
        assert!(!f.h.comp.get_panel_convo_note_shown());
        assert!(f.h.comp.get_panel_has_focus(), "scale {scale}: the keys");
        // Nothing written: it says so, and the lines stay selected.
        click_line(&f, 2);
        add_note(&f);
        assert_eq!(
            f.h.comp.get_ask_note().as_str(),
            crate::review_notes::NO_TEXT
        );
        assert_eq!(selected(&f), (2, 2), "scale {scale}");
        type_note(&f, "and this");
        add_note(&f);
        assert_eq!(notes(&f).len(), 2);
        // The remove button of the first.
        let c = &f.h.comp;
        f.h.click(
            c.get_panel_body_x() + c.get_panel_body_w() - 20.0,
            c.get_panel_convo_notes_y() + 18.0,
        );
        f.pump();
        assert_eq!(notes(&f), ["src/a.rs, line 8: and this"], "scale {scale}");
        // With no agent, "Send to agent" says why and keeps the note.
        f.h.click(
            c.get_panel_body_x() + c.get_panel_body_w() - 40.0,
            c.get_panel_convo_notes_y() + c.get_panel_convo_notes_h() - 18.0,
        );
        f.pump();
        assert_eq!(c.get_ask_note().as_str(), crate::ask_agent::NOTE_NO_AGENT);
        assert_eq!(notes(&f).len(), 1);
        assert_eq!(shell.written(), before, "scale {scale}: the shell");
    }
}

#[test]
fn each_tab_shows_its_own_lines_draft_and_notes() {
    let (f, _git) = with_git(1.0);
    let (_t, a) = repo();
    let (_u, b) = repo();
    let ids = f.tabs(&[&a, &b]);
    show_diff(&f, &ids[1]);
    click_line(&f, 1);
    type_note(&f, "of b");
    add_note(&f);
    click_line(&f, 1);
    type_note(&f, "more of b");
    // The field has the keys, and the other tab does not get them.
    front(&f, &ids[0]);
    assert!(!f.h.comp.get_find_input_focused());
    assert!(!f.h.comp.get_panel_has_focus());
    show_diff(&f, &ids[0]);
    assert_eq!((selected(&f), draft(&f)), ((-1, -1), String::new()));
    assert!(notes(&f).is_empty() && !f.h.comp.get_panel_convo_notes_shown());
    click_line(&f, 1);
    type_note(&f, "of a");
    front(&f, &ids[1]);
    assert_eq!((selected(&f), draft(&f)), ((1, 1), "more of b".into()));
    assert_eq!(notes(&f), ["src/a.rs, line 7: of b"]);
    front(&f, &ids[0]);
    assert_eq!((selected(&f), draft(&f)), ((1, 1), "of a".into()));
    // A closed panel holds none of it, and the tab still has it.
    front(&f, &ids[1]);
    f.h.comp.invoke_panel_close();
    f.pump();
    assert_eq!((selected(&f), draft(&f)), ((-1, -1), String::new()));
    assert!(notes(&f).is_empty());
    assert!(f.ctl.borrow_mut().toggle_front_panel());
    f.pump();
    assert_eq!(notes(&f), ["src/a.rs, line 7: of b"]);
    assert_eq!(draft(&f), "more of b");
}

#[test]
fn new_rows_keep_the_lines_that_are_the_same_and_always_the_draft() {
    let (f, git, _t) = in_diff(1.0, TabLayout::Horizontal, &["one".into()]);
    click_line(&f, 1);
    type_note(&f, "why?");
    let again = |what: &str, diff: &str, last: &str| {
        git.set_diff(diff);
        source(&f, UNCOMMITTED);
        f.pump_until(what, |f| lines(f).last().map(String::as_str) == Some(last));
    };
    again("more rows", "+one\n+two\n", "8:two");
    assert_eq!((selected(&f), draft(&f)), ((1, 1), "why?".into()));
    assert!(f.h.comp.get_find_input_focused(), "typing goes on");
    again("other rows", "+other\n", "7:other");
    assert_eq!((selected(&f), draft(&f)), ((-1, -1), "why?".into()));
    // The next line gets it.
    click_line(&f, 1);
    add_note(&f);
    assert_eq!(notes(&f), ["src/a.rs, line 7: why?"]);
}

// ---- the keys ----

/// Presses a key in the panel, with Shift or Ctrl (Cmd on a Mac) or neither.
fn press(f: &Fx, shift: bool, ctrl: bool, k: Key) {
    f.h.key_with(shift, ctrl, &String::from(char::from(k)));
    f.pump();
}

fn arrow(f: &Fx, k: Key) {
    press(f, false, false, k);
}

fn space(f: &Fx) {
    f.h.key_text(" ");
    f.pump();
}

fn focus(f: &Fx) {
    f.h.comp.invoke_focus_panel();
    f.pump();
    assert!(f.h.comp.get_panel_has_focus());
}

fn spoken(f: &Fx) -> String {
    f.h.comp.get_panel_convo_line_said().to_string()
}

#[test]
fn a_note_is_written_added_and_sent_with_the_keys_alone() {
    for scale in [1.0f32, 2.25] {
        let (f, git, t) = in_diff(scale, TabLayout::Horizontal, &["x".into()]);
        let shell = f.shell(&t.path().to_string_lossy());
        let before = shell.written();
        *git.diff.lock().unwrap() = "diff --git a/x b/x\n@@ -0,0 +7,3 @@\n+a\n+b\n+c\n\
                                     @@ -20,1 +30,2 @@\n-old\n+new\n+x\n"
            .into();
        source(&f, UNCOMMITTED);
        f.pump_until("both parts", |f| lines(f).len() == 8);
        focus(&f);
        // The header is no line, so the first one is the row under it.
        space(&f);
        assert_eq!(selected(&f), (1, 1), "scale {scale}");
        assert_eq!(spoken(&f), "line 7, added, a");
        for _ in 0..4 {
            press(&f, true, false, Key::DownArrow);
        }
        assert_eq!(selected(&f), (1, 3), "scale {scale}: Shift stays in it");
        assert_eq!(label(&f), "Note on lines 7 to 9");
        assert_eq!(spoken(&f), "lines 7 to 9 selected, line 9, added, c");
        arrow(&f, Key::DownArrow);
        assert_eq!(selected(&f), (5, 5), "scale {scale}: over the header");
        assert_eq!(spoken(&f), "line 20, removed, old");
        arrow(&f, Key::UpArrow);
        press(&f, true, false, Key::UpArrow);
        assert_eq!(selected(&f), (2, 3), "scale {scale}: up");
        // Written, and added.
        arrow(&f, Key::Return);
        assert!(f.h.comp.get_find_input_focused(), "scale {scale}: a field");
        f.h.key_text("why?");
        arrow(&f, Key::Return);
        assert_eq!(notes(&f), ["src/a.rs, lines 8 to 9: why?"], "scale {scale}");
        assert_eq!((selected(&f), spoken(&f)), ((-1, -1), String::new()));
        assert!(f.h.comp.get_panel_has_focus(), "scale {scale}: the keys");
        // Escape: from the field to the lines, then the lines go, then the panel gives the keys back.
        space(&f);
        arrow(&f, Key::Return);
        f.h.key_text("more");
        arrow(&f, Key::Escape);
        assert!(!f.h.comp.get_find_input_focused(), "scale {scale}");
        assert_eq!((selected(&f), draft(&f)), ((1, 1), "more".into()));
        arrow(&f, Key::Escape);
        assert_eq!(selected(&f), (-1, -1), "scale {scale}");
        assert!(f.h.comp.get_panel_has_focus(), "scale {scale}: still here");
        // Ctrl+Enter in the field takes the note in it along. No agent is here: it says so, and both stay.
        space(&f);
        arrow(&f, Key::Return);
        press(&f, false, true, Key::Return);
        assert_eq!(notes(&f).len(), 2, "scale {scale}");
        assert_eq!(
            f.h.comp.get_ask_note().as_str(),
            crate::ask_agent::NOTE_NO_AGENT
        );
        // And from the list.
        arrow(&f, Key::Backspace);
        assert!(lines(&f).is_empty(), "scale {scale}: back in the list");
        f.h.comp.set_ask_note("".into());
        press(&f, false, true, Key::Return);
        assert_eq!(
            f.h.comp.get_ask_note().as_str(),
            crate::ask_agent::NOTE_NO_AGENT
        );
        arrow(&f, Key::Escape);
        assert!(!f.h.comp.get_panel_has_focus(), "scale {scale}: out");
        assert_eq!(shell.written(), before, "scale {scale}: the shell");
    }
}

#[test]
fn the_line_the_keys_are_on_stays_in_view_with_all_its_rows() {
    for scale in [1.0f32, 2.25] {
        let added: Vec<String> = (0..120).map(long).collect();
        let (f, _git, _t) = in_diff(scale, TabLayout::Horizontal, &added);
        focus(&f);
        space(&f);
        let in_view = |what: &str| {
            let c = &f.h.comp;
            let line = c.get_panel_convo_sel_a();
            let rows: Vec<i32> = diff_model(&f)
                .iter()
                .enumerate()
                .filter(|(_, r)| r.line == line)
                .map(|(i, _)| i as i32)
                .collect();
            assert!(rows.len() > 1, "{what}: line {line} wraps");
            let first = c.get_panel_convo_diff_first();
            let bar = (30.0 * scale).round() / scale;
            let room = (c.get_panel_convo_note_y() - c.get_panel_body_y() - bar)
                / c.get_panel_convo_diff_row_h();
            // `first` can be part of a row.
            let foot = (rows[rows.len() - 1] + 1 - first) as f32;
            assert!(
                rows[0] >= first && foot < room + 1.0,
                "scale {scale}, {what}: rows {rows:?}, {room} from {first}"
            );
        };
        for n in 0..60 {
            arrow(&f, Key::DownArrow);
            in_view(&format!("{n} down"));
        }
        assert!(top(&f) > 20, "scale {scale}");
        for n in 0..60 {
            arrow(&f, Key::UpArrow);
            in_view(&format!("{n} up"));
        }
        assert_eq!(selected(&f), (1, 1), "scale {scale}");
        // A page away from it, the next step brings it back.
        arrow(&f, Key::PageDown);
        arrow(&f, Key::PageDown);
        arrow(&f, Key::DownArrow);
        in_view("after a page");
    }
}

#[test]
fn the_mark_stays_on_its_file_and_the_keys_pick_the_source() {
    let (f, git) = with_git(1.0);
    git.set_files(&["b.rs", "c.rs", "d.rs"]);
    let (_t, dir) = repo();
    let id = f.tabs(&[&dir]).remove(0);
    open(&f, &id);
    focus(&f);
    arrow(&f, Key::RightArrow);
    assert_eq!(f.h.comp.get_panel_convo_source(), UNCOMMITTED);
    f.pump_until("the list", |f| files(f).len() == 3);
    arrow(&f, Key::DownArrow);
    arrow(&f, Key::DownArrow);
    let mark = || f.h.comp.get_panel_convo_mark();
    assert_eq!(mark(), 1);
    // A file above it: the same file, a row lower.
    git.set_files(&["a.rs", "b.rs", "c.rs", "d.rs"]);
    source(&f, UNCOMMITTED);
    f.pump_until("one more", |f| files(f).len() == 4);
    assert_eq!(mark(), 2);
    // Enter opens it, and the way back is on it.
    arrow(&f, Key::Return);
    f.pump_until("its diff", |f| !lines(f).is_empty());
    assert_eq!(f.h.comp.get_panel_convo_selected().as_str(), "c.rs");
    arrow(&f, Key::Backspace);
    assert_eq!((mark(), lines(&f).len()), (2, 0));
    git.set_files(&["a.rs", "b.rs"]);
    source(&f, UNCOMMITTED);
    f.pump_until("two gone", |f| files(f).len() == 2);
    assert_eq!(mark(), -1, "its file is gone");
    arrow(&f, Key::DownArrow);
    assert_eq!(mark(), 0);
    arrow(&f, Key::RightArrow);
    assert_eq!(f.h.comp.get_panel_convo_source(), BRANCH);
    assert_eq!(mark(), -1, "another list");
}
