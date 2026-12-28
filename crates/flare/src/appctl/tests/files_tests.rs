//! The Files view through the real controller and window: what it reads and when, a click on a row, the way back, the row
//! menu, and that nothing here ever starts a file. The real worker reads a real folder; git is a stand-in.

use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use flare_surfaces::PanelKind;
use flare_surfaces::files::{Found, Row};

use super::key_release_tests::{key_path, named, tap, winit_key};
use super::*;
use crate::files_ctl::{
    CANNOT_SHOW, FilesMsg, FilesMsgBox, KIND_FILES, Waits, clear_to_show, plain,
};
use crate::git_watch::{RunOut, Runner};
use crate::openers::OpenedRecord;

/// One run: the program, its arguments and the folder.
type GitCall = (String, Vec<String>, Option<PathBuf>);

/// Answers with a fixed list, or fails; keeps what it was asked and where.
#[derive(Default)]
struct FakeGit {
    out: Option<&'static str>,
    calls: Mutex<Vec<GitCall>>,
    /// A run does not end while this is set.
    held: AtomicBool,
    /// A run takes too long.
    slow: AtomicBool,
}

impl Runner for FakeGit {
    fn run(&self, prog: &str, args: &[String], cwd: Option<&Path>, _: Duration) -> RunOut {
        self.calls.lock().unwrap().push((
            prog.to_string(),
            args.to_vec(),
            cwd.map(Path::to_path_buf),
        ));
        while self.held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.slow.load(Ordering::SeqCst) {
            return RunOut::TimedOut;
        }
        match self.out {
            Some(o) => RunOut::Ok(o.to_string()),
            None => RunOut::Failed("no repository here".into()),
        }
    }
}

/// A live tab whose folder is a real one with `names` in it (a name with a slash makes its folder).
struct Case {
    f: Fx,
    term: Arc<TermHandle>,
    shell: Arc<flare_term::fake::FakeState>,
    id: String,
    dir: PathBuf,
}

fn case(names: &[&str]) -> Case {
    let (f, term, shell) = live(Opts::default());
    f.h.activate();
    let id = f.ctl.borrow().front_id().unwrap();
    let dir = folder(&f, "proj", names);
    f.ctl.borrow_mut().files.set_waits(Waits {
        look: Duration::from_millis(30),
        typed: Duration::from_millis(1),
        git: Duration::ZERO,
    });
    cd(&f, &id, &dir);
    Case {
        f,
        term,
        shell,
        id,
        dir,
    }
}

/// Makes a folder in the test's own and gives its real name, as a person writes it.
fn folder(f: &Fx, name: &str, names: &[&str]) -> PathBuf {
    let dir = f.dir.path().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for n in names {
        let at = dir.join(n);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, format!("text of {n}\n")).unwrap();
    }
    PathBuf::from(plain(&std::fs::canonicalize(&dir).unwrap()))
}

fn cd(f: &Fx, id: &str, dir: &Path) {
    let dir = dir.to_string_lossy().into_owned();
    f.ctl.borrow_mut().model_mut().set_cwd(id, &dir);
    f.ctl.borrow_mut().refresh();
}

fn names(f: &Fx) -> Vec<String> {
    let rows = f.h.comp.get_panel_files_rows();
    rows.iter().map(|r| r.name.to_string()).collect()
}

fn note(f: &Fx) -> String {
    f.h.comp.get_panel_note().to_string()
}

fn sub(f: &Fx) -> String {
    f.h.comp.get_panel_sub().to_string()
}

impl Case {
    fn open(&self) {
        self.f.ctl.borrow_mut().files_open(&self.id);
        self.f.h.advance(0);
    }

    fn open_on(&self, want: &[&str]) {
        self.open();
        self.wait_rows(want);
    }

    fn wait_rows(&self, want: &[&str]) {
        self.f
            .pump_until("the rows", |f| names(f).iter().eq(want.iter()));
    }

    fn row(&self, name: &str) -> i32 {
        let all = names(&self.f);
        let i = all.iter().position(|n| n == name);
        i.unwrap_or_else(|| panic!("no {name} in {all:?}")) as i32
    }

    fn click(&self, name: &str) {
        self.f.h.comp.invoke_panel_files_row_clicked(self.row(name));
        self.f.h.advance(0);
    }

    /// Clicks a file and waits until the panel shows it as text.
    fn click_through(&self, name: &str) {
        self.click(name);
        self.f.pump_until("the file", |f| {
            f.h.comp.get_panel_kind() == 2 && f.h.comp.get_panel_title().as_str() == name
        });
    }

    fn back(&self) {
        self.f.h.comp.invoke_panel_files_back_clicked();
        self.f.h.advance(0);
    }

    fn worker(&self) -> Option<Weak<AtomicU64>> {
        self.f.ctl.borrow().files.worker_mark()
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Opens the menu of a row and picks `label` in it.
    fn pick(&self, name: &str, label: &str) {
        let c = &self.f.h.comp;
        c.invoke_panel_files_row_menu(self.row(name), 700.0, 200.0);
        assert!(c.get_menu_open());
        let rows = c.get_menu_rows();
        let all: Vec<String> = rows.iter().map(|r| r.label.to_string()).collect();
        let i = all.iter().position(|l| l == label);
        c.invoke_menu_picked(i.unwrap_or_else(|| panic!("no {label} in {all:?}")) as i32);
        assert!(!c.get_menu_open());
    }
}

/// The thread of a worker is over: nothing holds its counter any more.
fn wait_ended(f: &Fx, mark: &Weak<AtomicU64>) {
    f.pump_until("the worker's end", |_| mark.upgrade().is_none());
}

#[test]
fn files_opens_from_the_launcher_menu_and_lists_the_tabs_folder() {
    let c = case(&["b.txt", "src/main.rs", "A.md"]);
    c.f.h.comp.invoke_launcher_clicked();
    let rows = c.f.h.comp.get_launcher_rows();
    let i = rows.iter().position(|r| r.label.as_str() == "Files");
    c.f.h.comp.invoke_launcher_picked(i.unwrap() as i32);
    c.wait_rows(&["src", "A.md", "b.txt"]);
    let w = &c.f.h.comp;
    assert_eq!(w.get_panel_kind(), KIND_FILES);
    assert_eq!(w.get_panel_title().as_str(), "Files");
    assert_eq!(w.get_panel_files_item_count(), 3);
    assert!(w.get_panel_has_focus(), "the list takes the keys");
    // A folder opens in place, and closes again.
    c.click("src");
    c.wait_rows(&["src", "main.rs", "A.md", "b.txt"]);
    c.click("src");
    c.wait_rows(&["src", "A.md", "b.txt"]);
    assert!(c.f.openers.records().is_empty());
}

#[test]
fn no_worker_runs_while_the_view_is_closed_behind_or_showing_a_file() {
    let c = case(&["a.txt"]);
    assert!(c.worker().is_none(), "nothing before the view opens");
    c.open_on(&["a.txt"]);
    let mark = c.worker().expect("a worker while it shows");
    // A refresh starts no second one.
    let runs = c.f.ctl.borrow().files.counts().0;
    c.f.ctl.borrow_mut().refresh();
    assert_eq!(c.f.ctl.borrow().files.counts().0, runs);
    // It shows a file.
    c.click_through("a.txt");
    assert!(c.worker().is_none());
    wait_ended(&c.f, &mark);
    // The tab goes behind.
    c.back();
    let mark = c.worker().expect("a worker again");
    c.f.ctl.borrow_mut().open_folder("C:\\b");
    c.f.pump();
    c.f.ctl.borrow_mut().refresh();
    assert!(c.worker().is_none());
    assert!(names(&c.f).is_empty(), "the window lets go of the rows");
    wait_ended(&c.f, &mark);
    // In front again, then the panel is closed.
    c.f.ctl.borrow_mut().model_mut().pick(&c.id);
    c.f.ctl.borrow_mut().refresh();
    let mark = c.worker().expect("a worker in front");
    c.f.h.comp.invoke_panel_close();
    c.f.h.advance(0);
    assert!(c.worker().is_none());
    wait_ended(&c.f, &mark);
}

#[test]
fn a_click_on_a_script_shows_its_text_and_opens_nothing_in_windows() {
    let scripts = ["a.js", "a.ps1", "a.py", "a.sh", "run.bat"];
    let c = case(&scripts);
    c.open_on(&scripts);
    for name in scripts {
        c.click_through(name);
        let lines = c.f.h.comp.get_panel_lines();
        assert_eq!(
            lines.row_data(0).unwrap().as_str(),
            format!("text of {name}"),
            "{name}"
        );
        assert!(c.f.h.comp.get_panel_files_back());
        c.back();
        c.wait_rows(&scripts);
    }
    assert!(c.f.openers.records().is_empty());
    assert!(c.shell.written().is_empty(), "the shell heard nothing");
}

#[test]
fn a_click_on_a_program_says_it_cannot_be_shown_and_opens_nothing() {
    let c = case(&["a.txt", "tool.exe", "x.zip"]);
    c.open_on(&["a.txt", "tool.exe", "x.zip"]);
    for name in ["tool.exe", "x.zip"] {
        c.click(name);
        c.f.pump_until("the words", |f| sub(f) == CANNOT_SHOW);
        assert_eq!(c.f.h.comp.get_panel_kind(), KIND_FILES);
        // The next click takes the words away.
        c.f.h.comp.invoke_panel_files_edited("".into());
        assert_eq!(sub(&c.f), "");
    }
    assert!(c.f.openers.records().is_empty());
}

#[test]
fn back_returns_to_the_same_folders_row_and_scroll() {
    let many: Vec<String> = (0..80).map(|n| format!("f{n:02}.txt")).collect();
    let mut all: Vec<&str> = many.iter().map(String::as_str).collect();
    all.push("src/in.txt");
    let c = case(&all);
    c.open();
    c.f.pump_until("the rows", |f| names(f).len() == 81);
    c.click("src");
    c.f.pump_until("the folder", |f| names(f).len() == 82);
    let w = &c.f.h.comp;
    let down = -10.0 * w.get_panel_files_row_h();
    w.invoke_panel_files_scroll_to(down);
    c.click_through("f12.txt");
    c.back();
    assert_eq!(w.get_panel_kind(), KIND_FILES);
    assert_eq!(names(&c.f).len(), 82, "the open folder is still open");
    assert_eq!(w.get_panel_files_selected(), c.row("f12.txt"));
    assert!((w.get_panel_files_scroll_y() - down).abs() < 0.5);
    assert!(!w.get_panel_files_back(), "the list itself has no way back");
}

#[test]
fn backspace_goes_back_to_the_tree() {
    let c = case(&["a.txt", "b.txt"]);
    let kp = key_path(&c.f, Some(c.term.clone()));
    c.open_on(&["a.txt", "b.txt"]);
    let w = &c.f.h.comp;
    // The keys walk the list and open the file; they stay in the panel all the way.
    tap(&c.f, &kp, named("ArrowDown", true));
    tap(&c.f, &kp, named("ArrowDown", true));
    assert_eq!(w.get_panel_files_selected(), 1);
    tap(&c.f, &kp, named("Enter", true));
    c.f.pump_until("the file", |f| {
        f.h.comp.get_panel_title().as_str() == "b.txt"
    });
    assert!(w.get_panel_has_focus());
    tap(&c.f, &kp, named("Backspace", true));
    assert_eq!(w.get_panel_kind(), KIND_FILES);
    assert_eq!(w.get_panel_files_selected(), 1);
    assert!(w.get_panel_has_focus());
    c.f.drain_writes();
    assert!(c.shell.written().is_empty(), "no key reached the shell");
}

#[test]
fn tab_goes_to_the_filter_and_shift_f10_opens_the_rows_menu() {
    let c = case(&["a.txt"]);
    let kp = key_path(&c.f, Some(c.term.clone()));
    c.open_on(&["a.txt"]);
    let w = &c.f.h.comp;
    tap(&c.f, &kp, named("ArrowDown", true));
    tap(&c.f, &kp, named("Tab", true));
    assert!(w.get_panel_files_filter_focused());
    tap(&c.f, &kp, named("ArrowDown", true));
    assert!(!w.get_panel_files_filter_focused());
    // The window lets Shift+F10 through to the list.
    let mut shift = KeyEvent::new("Shift", "ShiftLeft");
    shift.shift = true;
    winit_key(&c.f, &kp, &shift);
    let mut f10 = named("F10", true);
    f10.shift = true;
    assert!(matches!(
        winit_key(&c.f, &kp, &f10),
        slint::winit_030::EventResult::Propagate
    ));
    let text: SharedString = char::from(slint::platform::Key::F10).into();
    w.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed { text });
    shift.pressed = false;
    shift.shift = false;
    winit_key(&c.f, &kp, &shift);
    assert!(w.get_menu_open());
    // Escape closes it and the list has the keys again.
    tap(&c.f, &kp, named("Escape", true));
    assert!(!w.get_menu_open());
    assert!(w.get_panel_has_focus());
    c.f.drain_writes();
    assert!(c.shell.written().is_empty());
}

#[test]
fn a_file_shown_another_way_has_no_back_button() {
    let c = case(&["a.txt"]);
    show_text(&c.f, "other.txt", "x");
    c.f.pump_until("the text", |f| f.h.comp.get_panel_kind() == 2);
    assert!(!c.f.h.comp.get_panel_files_back());
    // Also when a file of the list was on show before it.
    c.open_on(&["a.txt"]);
    c.click_through("a.txt");
    assert!(c.f.h.comp.get_panel_files_back());
    show_text(&c.f, "other.txt", "x");
    c.f.pump_until("the text", |f| {
        f.h.comp.get_panel_title().as_str() == "other.txt"
    });
    assert!(!c.f.h.comp.get_panel_files_back());
}

#[test]
fn a_new_file_appears_while_the_view_is_open() {
    let c = case(&["b.txt"]);
    c.open_on(&["b.txt"]);
    // Past the clock step of a disk that keeps coarse times.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(c.dir.join("a.txt"), "x").unwrap();
    c.wait_rows(&["a.txt", "b.txt"]);
    std::fs::remove_file(c.dir.join("b.txt")).unwrap();
    c.wait_rows(&["a.txt"]);
}

#[test]
fn a_folder_change_of_the_tab_starts_a_new_tree() {
    let c = case(&["a.txt"]);
    c.open_on(&["a.txt"]);
    let mark = c.worker().unwrap();
    let next = folder(&c.f, "next", &["z.txt"]);
    cd(&c.f, &c.id, &next);
    c.wait_rows(&["z.txt"]);
    wait_ended(&c.f, &mark);
}

#[test]
fn a_network_folder_is_never_read() {
    let c = case(&["a.txt"]);
    let git = Arc::new(FakeGit::default());
    c.f.ctl.borrow_mut().files.set_runner(git.clone());
    cd(&c.f, &c.id, Path::new("//evil/share"));
    c.open();
    c.f.pump_until("the words", |f| {
        note(f) == "Flare does not read network folders here."
    });
    assert!(names(&c.f).is_empty());
    assert!(git.calls.lock().unwrap().is_empty(), "git is not run there");
}

#[test]
fn a_remote_tab_says_it_in_one_line_and_starts_no_worker() {
    let c = case(&[]);
    let mac = crate::machines::Machine {
        id: "mac".into(),
        name: "Mac Mini".into(),
        kind: Some(flare_tabs::tabs::Os::Mac),
        ssh: "mini".into(),
        user: None,
        flare: "flare".into(),
        host: None,
        port: None,
        key: None,
        known_hosts: None,
        host_key: None,
        hostname: None,
        own_name: None,
        icon: None,
    };
    c.f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac]));
    c.f.ctl
        .borrow_mut()
        .open_remote("mac", "/Users/me/proj", None, true);
    c.f.ctl.borrow_mut().refresh();
    let id = c.f.ctl.borrow().front_id().unwrap();
    assert_ne!(id, c.id);
    c.f.ctl.borrow_mut().files_open(&id);
    assert_eq!(c.f.h.comp.get_panel_kind(), KIND_FILES);
    assert_eq!(
        note(&c.f),
        "Files works only for a folder on this computer. This tab runs on Mac Mini."
    );
    assert_eq!(c.f.ctl.borrow().files.counts().0, 0, "no worker");
}

#[test]
fn ignored_files_are_dimmed_and_the_toggle_hides_them() {
    let c = case(&["a.log", "b.txt", "out/x.txt"]);
    let git = Arc::new(FakeGit {
        out: Some("a.log\0out/\0"),
        ..FakeGit::default()
    });
    c.f.ctl.borrow_mut().files.set_runner(git.clone());
    c.open_on(&["out", "a.log", "b.txt"]);
    let w = &c.f.h.comp;
    c.f.pump_until("git's answer", |f| f.h.comp.get_panel_files_can_hide());
    let dim: Vec<bool> = w.get_panel_files_rows().iter().map(|r| r.dim).collect();
    assert_eq!(dim, [true, true, false]);
    // One run for the opening: it lists, takes no lock, and runs in the folder.
    {
        let calls = git.calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "{calls:?}");
        let (prog, args, cwd) = &calls[0];
        assert_eq!(prog, "git");
        assert_eq!(args[0], "--no-optional-locks");
        assert!(args.iter().any(|a| a == "ls-files"));
        assert_eq!(cwd.as_deref(), Some(c.dir.as_path()));
    }
    w.invoke_panel_files_hide_toggled();
    assert!(w.get_panel_files_hide_on());
    assert_eq!(names(&c.f), ["b.txt"]);
    // A search leaves them out too, and finds them with the switch off.
    w.invoke_panel_files_edited("x".into());
    c.wait_rows(&["b.txt"]);
    w.invoke_panel_files_hide_toggled();
    c.f.pump_until("the ignored file", |f| {
        names(f).contains(&"x.txt".to_string())
    });
}

#[test]
fn without_git_nothing_is_dimmed_and_there_is_no_toggle() {
    let c = case(&["a.log"]);
    let git = Arc::new(FakeGit::default());
    c.f.ctl.borrow_mut().files.set_runner(git.clone());
    c.open_on(&["a.log"]);
    c.f.pump_until("git's answer", |f| f.ctl.borrow().files.git_answered(&c.id));
    assert!(!git.calls.lock().unwrap().is_empty());
    let w = &c.f.h.comp;
    assert!(!w.get_panel_files_can_hide());
    assert!(w.get_panel_files_rows().iter().all(|r| !r.dim));
}

#[test]
fn a_new_worker_starts_no_second_git_beside_the_first() {
    let c = case(&["a.log", "b.txt"]);
    let git = Arc::new(FakeGit {
        out: Some("a.log\0"),
        held: AtomicBool::new(true),
        ..FakeGit::default()
    });
    c.f.ctl.borrow_mut().files.set_runner(git.clone());
    c.open_on(&["a.log", "b.txt"]);
    let runs = || git.calls.lock().unwrap().len();
    c.f.pump_until("git's run", |_| runs() == 1);
    // A file and back, before git has answered: another worker, with some looks behind it.
    c.click_through("b.txt");
    c.back();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(runs(), 1);
    git.held.store(false, Ordering::SeqCst);
    c.f.pump_until("git's answer", |f| f.h.comp.get_panel_files_can_hide());
}

#[test]
fn a_git_run_that_takes_too_long_keeps_the_list_there_was() {
    let c = case(&["a.log"]);
    let git = Arc::new(FakeGit {
        out: Some("a.log\0"),
        ..FakeGit::default()
    });
    c.f.ctl.borrow_mut().files.set_runner(git.clone());
    c.open_on(&["a.log"]);
    c.f.pump_until("git's answer", |f| f.h.comp.get_panel_files_can_hide());
    git.slow.store(true, Ordering::SeqCst);
    // Past the clock step of a disk that keeps coarse times.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(c.dir.join("b.txt"), "x").unwrap();
    c.wait_rows(&["a.log", "b.txt"]);
    c.f.pump_until("the next run", |_| git.calls.lock().unwrap().len() > 1);
    std::thread::sleep(Duration::from_millis(30));
    c.f.pump();
    let w = &c.f.h.comp;
    assert!(w.get_panel_files_can_hide());
    let dim: Vec<bool> = w.get_panel_files_rows().iter().map(|r| r.dim).collect();
    assert_eq!(dim, [true, false]);
}

#[test]
fn a_folder_that_comes_back_is_read_without_a_click() {
    let c = case(&[]);
    let later = c.f.dir.path().join("later");
    cd(&c.f, &c.id, &later);
    c.open();
    c.f.pump_until("the words", |f| note(f) == "The folder is gone.");
    let made = folder(&c.f, "made", &["a.txt"]);
    std::fs::rename(made, &later).unwrap();
    c.wait_rows(&["a.txt"]);
    assert_eq!(note(&c.f), "");
}

#[test]
fn a_newer_filter_drops_the_older_answer() {
    let c = case(&["src/apple.txt", "src/berry.txt"]);
    c.open_on(&["src"]);
    let w = &c.f.h.comp;
    w.invoke_panel_files_edited("apple".into());
    let (run, old) = c.f.ctl.borrow().files.counts();
    w.invoke_panel_files_edited("berry".into());
    // The older search answers late.
    let late = Found {
        rows: vec![Row {
            rel: "src/apple.txt".into(),
            name: "apple.txt".into(),
            ..Row::default()
        }],
        more: None,
    };
    c.f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Files(FilesMsgBox(FilesMsg::Found {
            run,
            ask: old,
            found: late,
        })));
    assert!(!names(&c.f).contains(&"apple.txt".to_string()));
    c.wait_rows(&["berry.txt"]);
    let row = w.get_panel_files_rows().row_data(0).unwrap();
    assert_eq!(row.dir.as_str(), "src");
    // An empty filter brings the tree back.
    w.invoke_panel_files_edited("".into());
    c.wait_rows(&["src"]);
}

#[test]
fn put_path_in_the_prompt_quotes_and_sends_no_enter() {
    let c = case(&["my notes.txt"]);
    c.open_on(&["my notes.txt"]);
    c.pick("my notes.txt", "Put path in the prompt");
    let want = format!("'{}'", c.path("my notes.txt"));
    c.f.pump_until("the path", |_| {
        String::from_utf8_lossy(&c.shell.written()).contains(&want)
    });
    c.f.drain_writes();
    assert!(!c.shell.written().contains(&b'\r'), "no Enter");
    assert!(
        !c.f.h.comp.get_panel_has_focus(),
        "the person goes on in the terminal"
    );
}

#[test]
fn put_path_is_held_while_a_question_is_up() {
    let c = case(&["a.txt"]);
    c.f.made_with("C:\\a")[0].feed(TITLE_IDLE.as_bytes());
    c.f.pump_until("the agent", |f| f.agent_here(&c.id));
    c.open_on(&["a.txt"]);
    let before = c.shell.written();
    feed(
        &c.term,
        "\x1b[2J\x1b[H Do you want to proceed?\r\n \u{276f} 1. Yes\r\n   2. No",
    );
    c.pick("a.txt", "Put path in the prompt");
    assert_eq!(
        c.f.h.comp.get_ask_note().as_str(),
        crate::ask_agent::NOTE_QUESTION_UP
    );
    std::thread::sleep(Duration::from_millis(60));
    c.f.pump();
    assert_eq!(c.shell.written(), before, "nothing reached the question");
}

#[test]
fn copy_path_copies_the_real_path() {
    let c = case(&["src/a.txt"]);
    c.open_on(&["src"]);
    c.click("src");
    c.wait_rows(&["src", "a.txt"]);
    c.pick("a.txt", "Copy path");
    let want = c.dir.join("src").join("a.txt");
    c.f.pump_until("the copy", |f| {
        f.clip_text().as_deref() == Some(&*want.to_string_lossy())
    });
    assert!(
        c.f.h.comp.get_panel_has_focus(),
        "the list has the keys again"
    );
    assert!(c.shell.written().is_empty());
}

#[test]
fn show_in_explorer_reveals_and_never_opens() {
    let c = case(&["a.txt", "run.bat"]);
    c.open_on(&["a.txt", "run.bat"]);
    for name in ["a.txt", "run.bat"] {
        c.pick(name, flare_win::openers::REVEAL_LABEL);
    }
    c.f.pump_until("both", |f| f.openers.records().len() == 2);
    let mut seen: Vec<String> = Vec::new();
    for r in c.f.openers.records() {
        match r {
            OpenedRecord::Reveal(p) => seen.push(p),
            OpenedRecord::Open(_) | OpenedRecord::Folder(_) => panic!("only pointed at"),
        }
    }
    seen.sort();
    assert_eq!(seen, [c.path("a.txt"), c.path("run.bat")]);
}

#[test]
fn a_row_menu_of_a_tab_that_went_behind_does_nothing() {
    let c = case(&["a.txt"]);
    c.open_on(&["a.txt"]);
    let root = std::fs::canonicalize(&c.dir).unwrap();
    c.f.ctl.borrow_mut().open_folder("C:\\b");
    c.f.pump();
    for action in [
        crate::menus_ui::FILES_COPY,
        crate::menus_ui::FILES_REVEAL,
        crate::menus_ui::FILES_PROMPT,
    ] {
        c.f.ctl
            .borrow_mut()
            .files_menu_picked(&c.id, "a.txt", &root, action);
    }
    std::thread::sleep(Duration::from_millis(50));
    c.f.pump();
    assert!(c.f.clip_text().is_none());
    assert!(c.f.openers.records().is_empty());
    assert!(c.shell.written().is_empty());
}

#[test]
fn a_link_out_of_the_folder_is_not_opened() {
    let c = case(&["a.txt"]);
    folder(&c.f, "outside", &["b.txt"]);
    let words = "This link leads out of the folder.";
    let root = std::fs::canonicalize(&c.dir).unwrap();
    assert_eq!(clear_to_show(&root, "a.txt", ""), Ok(c.path("a.txt")));
    // A place outside the folder is refused, however it is reached (Windows makes a file link only for an
    // administrator, so there the check is asked with the outer place itself).
    assert_eq!(clear_to_show(&root, "../outside/b.txt", ""), Err(words));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../outside/b.txt", c.dir.join("link.txt")).unwrap();
        assert_eq!(clear_to_show(&root, "link.txt", ""), Err(words));
        c.open_on(&["a.txt", "link.txt"]);
        c.click("link.txt");
        c.f.pump_until("the words", |f| sub(f) == words);
        assert_eq!(c.f.h.comp.get_panel_kind(), KIND_FILES);
    }
}

#[test]
fn open_a_file_shows_a_picked_script_as_text() {
    let c = case(&["run.bat"]);
    let script = c.dir.join("run.bat");
    c.f.ctl
        .borrow_mut()
        .set_pick_file(Rc::new(move |_, done| done(Some(script.clone()))));
    c.f.ctl.borrow_mut().refresh();
    c.f.h.comp.invoke_launcher_clicked();
    let rows = c.f.h.comp.get_launcher_rows();
    let i = rows
        .iter()
        .position(|r| r.label.as_str() == "Open a file\u{2026}");
    c.f.h.comp.invoke_launcher_picked(i.unwrap() as i32);
    c.f.pump_until("the script", |f| {
        f.h.comp.get_panel_kind() == 2 && f.h.comp.get_panel_title().as_str() == "run.bat"
    });
    assert!(!c.f.h.comp.get_panel_files_back(), "not opened from Files");
    assert!(c.f.openers.records().is_empty());
    assert!(c.shell.written().is_empty());
}

#[test]
fn a_picked_script_on_a_network_drive_is_refused_in_words() {
    let c = case(&[]);
    // The real name of a file on a mapped drive.
    c.f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Files(FilesMsgBox(FilesMsg::OpenSource {
            tab: c.id.clone(),
            abs: r"\\server\share\a.py".into(),
        })));
    c.f.pump_until("the words", |f| {
        f.h.comp.get_panel_open() && f.h.comp.get_panel_title().as_str() == "Cannot show this file"
    });
    assert!(c.f.openers.records().is_empty());
}

#[test]
fn the_files_panel_comes_back_after_a_restart() {
    let store = |f: &Fx| {
        let s = Arc::new(flare_surfaces::store::PanelStore::new(
            f.dir.path().join("panels.json"),
            Duration::from_millis(30),
        ));
        f.ctl.borrow_mut().set_panel_store(s.clone());
        s
    };
    let (f, _h, _) = live(Opts::default());
    let kept = store(&f);
    let id = f.ctl.borrow().front_id().unwrap();
    f.ctl.borrow_mut().files_open(&id);
    kept.flush();
    let raw = std::fs::read_to_string(f.dir.path().join("panels.json")).unwrap();
    let g = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        ..Opts::default()
    });
    std::fs::write(g.dir.path().join("panels.json"), raw).unwrap();
    store(&g);
    g.start_restore_and_wait();
    g.pump_until("the panel", |f| f.h.comp.get_panel_kind() == KIND_FILES);
    assert_eq!(g.h.comp.get_panel_title().as_str(), "Files");
    let front = g.ctl.borrow().front_id().unwrap();
    let c = g.ctl.borrow();
    assert!(matches!(
        c.panels.open_panel(&front),
        Some((PanelKind::Files, "files"))
    ));
}
