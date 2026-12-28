//! Session search through the real controller and window: made-up transcripts in the test's own folder, fake shells, and
//! the keys as winit reports them with a live shell in front that writes down what it was sent.

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

use flare_agent::resume::encode_cwd;
use flare_tabs::tabs::Os;
use serde_json::json;

use super::key_release_tests::{key_path, letter, named, tap, type_text};
use super::popup_keys_tests::typed;
use super::*;
use crate::accounts::{CLAUDE_VAR, FakeIo, account_dir};
use crate::claude_sessions::SEARCH;
use crate::past_sessions::Why;
use crate::remote_link::LinkError;
use crate::session_search::{SearchMsg, SearchMsgBox};
use crate::sessions_scene::Told;
use crate::window::KeyPath;

const FRONT: &str = "C:\\a";
pub(super) const WORK: &str = "C:\\work";
/// An account of the sample, and one that is not listed.
pub(super) const LISTED: &str = "3fa9c2d1";
pub(super) const REMOVED: &str = "ff3d02f9";

/// A shell in front that can resume Claude, `ids` the sessions the lookup says can be resumed.
pub(super) fn opts(ids: &[&str]) -> Opts {
    Opts {
        saved: vec![(FRONT, None)],
        lookup: lookup_of(&FixedSessions::new(ids)),
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    }
}

/// The search reads this folder, never the person's own.
pub(super) fn claude_dir(f: &Fx) -> PathBuf {
    f.dir.path().join("claude")
}

pub(super) fn started(opts: Opts) -> (Fx, KeyPath) {
    started_with(opts, |_| {})
}

fn started_with(opts: Opts, prep: impl FnOnce(&PrefStore)) -> (Fx, KeyPath) {
    let f = fx_with_prefs(opts, prep);
    f.ctl
        .borrow_mut()
        .set_convo_claude_dir(Some(claude_dir(&f)));
    f.start_restore_and_wait();
    f.wait_made(FRONT);
    f.h.activate();
    f.h.advance(0);
    let kp = key_path(&f, f.ctl.borrow().front_handle());
    (f, kp)
}

/// A session of `cwd` under `projects` in which the person said `text`, last written `age` seconds ago.
pub(super) fn said_in(projects: &Path, id: &str, cwd: &str, text: &str, age: u64) {
    let dir = projects.join(encode_cwd(cwd));
    std::fs::create_dir_all(&dir).unwrap();
    let line = json!({"type": "user", "entrypoint": "cli", "cwd": cwd,
        "message": {"role": "user", "content": text}});
    let path = dir.join(format!("{id}.jsonl"));
    std::fs::write(&path, format!("{line}\n")).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(age))
        .unwrap();
}

pub(super) fn said(f: &Fx, id: &str, cwd: &str, text: &str, age: u64) {
    said_in(&claude_dir(f).join("projects"), id, cwd, text, age);
}

fn open_sheet(f: &Fx) {
    f.ctl.borrow_mut().open_session_search();
    f.h.advance(0);
    assert!(f.h.comp.get_ssearch_open());
}

fn row(f: &Fx, i: usize) -> crate::SessionSearchRow {
    f.h.comp.get_ssearch_rows().row_data(i).expect("a row")
}

fn row_count(f: &Fx) -> usize {
    f.h.comp.get_ssearch_rows().row_count()
}

/// Waits until the search is over with `n` rows.
fn found(f: &Fx, n: usize) {
    f.pump_until("the sessions", |f| {
        f.ctl.borrow().past_settled() && row_count(f) == n
    });
    f.h.advance(0);
}

/// Opens the sheet, types "needle" and waits for `n` rows.
fn search(f: &Fx, kp: &KeyPath, n: usize) {
    open_sheet(f);
    // The newest sessions, which it lists first.
    f.pump_until("the newest", |f| f.ctl.borrow().past_settled());
    type_text(f, kp, "needle");
    found(f, n);
}

fn enter(f: &Fx, kp: &KeyPath) {
    tap(f, kp, named("Enter", true));
}

fn answers(f: &Fx, wanted: impl Fn(&SearchMsg) -> bool) -> bool {
    f.q.lock()
        .unwrap()
        .iter()
        .any(|m| matches!(m, UiMsg::SessionSearch(b) if wanted(&b.0)))
}

fn refused(f: &Fx, why: &Why) {
    f.pump_until("the reason", |f| row(f, 0).why == why.words().as_str());
    assert!(f.h.comp.get_ssearch_open(), "the sheet stays");
}

/// A lookup that holds its answer back until the test lets it go, so the test acts while the worker looks.
struct SlowLookup(Mutex<Receiver<()>>);

impl SessionLookup for SlowLookup {
    fn sessions(&self, _cwd: &str) -> Vec<String> {
        Vec::new()
    }

    fn used_in(&self, _cwd: &str, _id: &str, _account: Option<&str>) -> bool {
        self.0.lock().unwrap().recv().is_ok()
    }
}

fn slow_lookup() -> (Sender<()>, Option<Arc<dyn SessionLookup>>) {
    let (go, wait) = channel();
    (go, Some(Arc::new(SlowLookup(Mutex::new(wait)))))
}

/// The sample's accounts on the test's own profile, read at start through the window's queue.
pub(super) fn with_profile(f: &Fx, prep: impl FnOnce(&FakeIo)) -> (Arc<FakeIo>, PathBuf) {
    let profile = f.dir.path().join("profile");
    let io = Arc::new(FakeIo::sample(profile.clone()));
    prep(&io);
    let q = f.q.clone();
    let post: Post = Arc::new(move |m| q.lock().unwrap().push_back(m));
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the accounts", |_| {
        let h = hub.borrow();
        h.loaded() && h.signed_in("claude", LISTED)
    });
    (io, profile)
}

pub(super) fn relinks(io: &FakeIo) -> usize {
    let wanted = format!("relink claude {LISTED}");
    io.calls().iter().filter(|c| **c == wanted).count()
}

/// The sheet is up with the keys, takes a letter, and Escape closes it.
fn holds_a_letter_and_closes(f: &Fx, kp: &KeyPath) {
    assert!(f.h.comp.get_ssearch_open());
    assert!(f.h.comp.get_ssearch_field_focused());
    type_text(f, kp, "n");
    assert_eq!(f.h.comp.get_ssearch_query(), "n");
    tap(f, kp, named("Escape", true));
    assert!(!f.h.comp.get_ssearch_open());
    assert_eq!(typed(f, FRONT), "", "nothing was the shell's");
}

/// Rule 1721: the row in the Flare mark's menu shows the key and opens the sheet.
#[test]
fn the_marks_search_row_opens_the_sheet() {
    let (f, kp) = started(opts(&[]));
    f.ctl.borrow_mut().mark_clicked();
    f.h.advance(0);
    let rows = f.h.comp.get_menu_rows();
    let i = (0..rows.row_count())
        .find(|&i| rows.row_data(i).unwrap().label == SEARCH)
        .expect("the row");
    let key = f.ctl.borrow().key_label_of(ChordId::SearchSessions);
    assert_eq!(rows.row_data(i).unwrap().hint, key);
    f.h.comp.invoke_menu_picked(i32::try_from(i).unwrap());
    f.h.advance(0);
    assert!(!f.h.comp.get_menu_open());
    holds_a_letter_and_closes(&f, &kp);
}

#[test]
fn the_chord_opens_the_sheet_also_over_settings() {
    let (f, kp) = started(opts(&[]));
    let chord = shift_ctrl("H", "KeyH");
    tap(&f, &kp, chord.clone());
    holds_a_letter_and_closes(&f, &kp);
    // With the mark's menu up it takes the menu's place.
    f.ctl.borrow_mut().mark_clicked();
    tap(&f, &kp, chord.clone());
    assert!(!f.h.comp.get_menu_open());
    holds_a_letter_and_closes(&f, &kp);
    f.ctl.borrow_mut().toggle_settings();
    f.h.advance(0);
    let settings = f.ctl.borrow().front_id();
    tap(&f, &kp, chord);
    holds_a_letter_and_closes(&f, &kp);
    assert_eq!(f.ctl.borrow().front_id(), settings, "Settings stays");
}

/// The sheet would lie under these with the keys: what is typed for them, a password too, would go to its field.
#[test]
fn the_chord_does_nothing_under_a_question_or_the_folder_window() {
    let (f, kp) = started(opts(&[]));
    let chord = shift_ctrl("H", "KeyH");
    type Show = fn(&AppWindow, bool);
    let dialogs: [(&str, Show); 3] = [
        ("a question", |w, up| w.set_dialog_open(up)),
        ("a plugin's question", |w, up| w.set_pask_open(up)),
        ("the folder window", |w, up| w.set_rfolder_open(up)),
    ];
    for (name, show) in dialogs {
        show(&f.h.comp, true);
        f.h.advance(0);
        tap(&f, &kp, chord.clone());
        // The menu bar of a Mac.
        f.ctl.borrow_mut().open_session_search();
        f.h.advance(0);
        assert!(!f.h.comp.get_ssearch_open(), "{name}");
        assert!(!f.h.comp.get_ssearch_field_focused(), "{name}");
        show(&f.h.comp, false);
        f.h.advance(0);
    }
    tap(&f, &kp, chord);
    holds_a_letter_and_closes(&f, &kp);
}

/// The newest sessions stand there before anything is typed, with no last words (mockup S1); one letter keeps them.
#[test]
fn opening_lists_the_newest_sessions() {
    let (f, kp) = started(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    said(&f, SESSION_B, FRONT, "something else", 10);
    open_sheet(&f);
    found(&f, 2);
    assert_eq!(f.h.comp.get_ssearch_heading(), "Latest");
    let first = row(&f, 0);
    let place = super::session_rows::folder_name(FRONT, flare_tabs::sidebar_rows::PathRules::HERE);
    assert_eq!(
        (first.name.as_str(), first.place.as_str()),
        ("something else", place)
    );
    assert_eq!(first.line.row_count(), 0);
    assert_eq!(first.computer, "", "no computer is linked");
    type_text(&f, &kp, "n");
    assert_eq!(row_count(&f), 2);
    type_text(&f, &kp, "e");
    assert_eq!(row_count(&f), 0);
    assert_eq!(f.h.comp.get_ssearch_empty(), "", "it looks still");
    found(&f, 1);
    assert_eq!(f.h.comp.get_ssearch_heading(), "");
    assert!(row(&f, 0).line.row_count() > 0, "the words found");
    type_text(&f, &kp, "zz");
    found(&f, 0);
    assert_eq!(f.h.comp.get_ssearch_empty(), "No session has these words.");
}

#[test]
fn words_find_a_session_and_the_rows_arrive() {
    let (f, kp) = started(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    said(&f, SESSION_B, FRONT, "a new needle here", 300);
    search(&f, &kp, 2);
    let first = row(&f, 0);
    assert_eq!(first.name, "a new needle here");
    assert_eq!(first.when, "5 min ago");
    assert_eq!(first.agent, "Claude");
    assert_eq!(first.folder, FRONT);
    assert_eq!(first.why, "");
    assert!(!first.open);
    let marked: Vec<String> = first
        .line
        .iter()
        .filter(|p| p.hit)
        .map(|p| p.text.to_string())
        .collect();
    assert_eq!(marked, ["needle"]);
    assert_eq!(row(&f, 1).name, "the old needle", "newest first");
    assert_eq!(f.h.comp.get_ssearch_at(), 0);
    tap(&f, &kp, named("ArrowDown", true));
    assert_eq!(f.h.comp.get_ssearch_at(), 1);
    tap(&f, &kp, named("ArrowUp", true));
    assert_eq!(f.h.comp.get_ssearch_at(), 0);
}

#[test]
fn enter_on_an_open_session_goes_to_its_tab_and_starts_nothing() {
    let (f, kp) = started(Opts {
        saved: vec![(FRONT, None), (WORK, Some(AgentKind::Claude))],
        ..opts(&[SESSION_B])
    });
    f.wait_made(WORK);
    said(&f, SESSION_B, WORK, "a needle", 10);
    let tabs = f.ids();
    search(&f, &kp, 1);
    assert!(row(&f, 0).open);
    enter(&f, &kp);
    assert!(!f.h.comp.get_ssearch_open());
    assert_eq!(f.ctl.borrow().front_id(), Some(tabs[1].clone()));
    assert_eq!(f.ids(), tabs);
    assert_eq!(f.made_with(WORK).len(), 1, "no second Claude");
}

/// The id is in the shell's environment only, never in its command line (rule 164).
#[test]
fn enter_on_a_past_session_opens_a_tab_in_its_folder_that_resumes_it() {
    let (f, kp) = started(opts(&[SESSION_B]));
    said(&f, SESSION_B, WORK, "a needle", 10);
    search(&f, &kp, 1);
    enter(&f, &kp);
    f.pump_until("the new tab's shell", |f| !f.made_with(WORK).is_empty());
    assert!(!f.h.comp.get_ssearch_open());
    assert_eq!(f.cwds(), [FRONT, WORK], "at the end");
    let new = f.ids()[1].clone();
    assert_eq!(f.ctl.borrow().front_id(), Some(new.clone()));
    let made = &f.made_with(WORK)[0];
    assert_eq!(env_of(made, "FLARE_RESUME_ID").as_deref(), Some(SESSION_B));
    assert!(!made.spec().args.join(" ").contains(SESSION_B));
    let c = f.ctl.borrow();
    assert_eq!(c.model().agent_kind(&new), Some(AgentKind::Claude));
    assert_eq!(c.model().session(&new), Some(SESSION_B));
}

/// A click opens a row as Enter does.
#[test]
fn a_picked_row_opens_at_once() {
    let (f, kp) = started(opts(&[SESSION_A, SESSION_B]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    said(&f, SESSION_B, FRONT, "a new needle", 10);
    search(&f, &kp, 2);
    f.h.comp.invoke_ssearch_picked(1);
    f.pump_until("the new tab's shell", |f| !f.made_with(WORK).is_empty());
    assert_eq!(
        env_of(&f.made_with(WORK)[0], "FLARE_RESUME_ID").as_deref(),
        Some(SESSION_A)
    );
}

#[test]
fn a_session_taken_while_flare_looked_goes_to_that_tab() {
    let (go, lookup) = slow_lookup();
    let (f, kp) = started(Opts {
        saved: vec![(FRONT, None), ("C:\\b", None)],
        lookup,
        ..opts(&[])
    });
    said(&f, SESSION_B, WORK, "a needle", 10);
    let tabs = f.ids();
    search(&f, &kp, 1);
    enter(&f, &kp);
    // A second Enter starts no second look.
    enter(&f, &kp);
    f.ctl
        .borrow_mut()
        .hub
        .on_spawned(&tabs[1], "C:\\b", Some(SESSION_B));
    go.send(()).unwrap();
    f.pump_until("the sheet to close", |f| !f.h.comp.get_ssearch_open());
    assert_eq!(f.ctl.borrow().front_id(), Some(tabs[1].clone()));
    assert_eq!(f.ids(), tabs, "nothing opened");
    assert!(f.made_with(WORK).is_empty());
}

#[test]
fn a_session_open_for_another_computer_is_not_resumed_twice() {
    let (f, kp) = started(opts(&[SESSION_B]));
    said(&f, SESSION_B, WORK, "a needle", 10);
    let opened = f.ctl.borrow_mut().ctl_remote(CtlOp::RemoteOpen {
        folder: WORK.into(),
        resume: Some(SESSION_B.into()),
        open_id: None,
        opener: Some("Mac Mini".into()),
    });
    assert!(opened.is_ok());
    f.wait_made(WORK);
    search(&f, &kp, 1);
    assert_eq!(row(&f, 0).why, Why::HiddenHere.words().as_str());
    enter(&f, &kp);
    refused(&f, &Why::HiddenHere);
    assert_eq!(f.cwds(), [FRONT]);
    assert_eq!(f.made_with(WORK).len(), 1);
}

/// The folder was there when the session was found and is gone when it is opened.
#[test]
fn a_gone_folder_keeps_the_sheet_and_says_why() {
    let (f, kp) = started(opts(&[SESSION_B]));
    let there = Arc::new(AtomicBool::new(true));
    f.ctl.borrow_mut().deps.is_dir = {
        let there = there.clone();
        Arc::new(move |_: &str| there.load(Ordering::SeqCst))
    };
    said(&f, SESSION_B, WORK, "a needle", 10);
    search(&f, &kp, 1);
    assert_eq!(row(&f, 0).why, "");
    there.store(false, Ordering::SeqCst);
    enter(&f, &kp);
    refused(&f, &Why::FolderGone);
    assert_eq!(f.cwds(), [FRONT]);
    // Back again, it opens.
    there.store(true, Ordering::SeqCst);
    enter(&f, &kp);
    f.pump_until("the new tab", |f| f.cwds() == [FRONT, WORK]);
}

#[test]
fn a_removed_accounts_own_session_says_why() {
    let (f, kp) = started(opts(&[SESSION_B]));
    let (_, profile) = with_profile(&f, |_| {});
    let own = account_dir(&profile, "claude", REMOVED).unwrap();
    said_in(&own.join("projects"), SESSION_B, WORK, "a needle", 10);
    search(&f, &kp, 1);
    assert_eq!(row(&f, 0).why, Why::AccountRemoved.words().as_str());
    enter(&f, &kp);
    f.pump_until("the worker's answer", |f| {
        let c = f.ctl.borrow();
        c.search_opening() == Some(false)
    });
    refused(&f, &Why::AccountRemoved);
    assert_eq!(f.cwds(), [FRONT]);
}

/// Its folder is not linked again: that would set the session aside right before Claude looks for it (rule 1543).
#[test]
fn a_listed_accounts_own_session_opens_under_that_account() {
    let (f, kp) = started(opts(&[SESSION_B]));
    let (io, profile) = with_profile(&f, |_| {});
    let own = account_dir(&profile, "claude", LISTED).unwrap();
    said_in(&own.join("projects"), SESSION_B, WORK, "a needle", 10);
    let before = relinks(&io);
    search(&f, &kp, 1);
    assert_eq!(row(&f, 0).why, "");
    enter(&f, &kp);
    f.pump_until("the new tab's shell", |f| !f.made_with(WORK).is_empty());
    let made = &f.made_with(WORK)[0];
    assert_eq!(
        env_of(made, CLAUDE_VAR),
        Some(own.to_string_lossy().into_owned())
    );
    assert_eq!(env_of(made, "FLARE_RESUME_ID").as_deref(), Some(SESSION_B));
    assert_eq!(
        f.ctl.borrow().model().saved().tabs[1].accounts,
        [("claude".to_string(), LISTED.to_string())]
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(relinks(&io), before);
}

#[test]
fn nothing_opens_before_the_saved_tabs_are_back() {
    let f = fx_with(opts(&[SESSION_B]));
    f.ctl
        .borrow_mut()
        .set_convo_claude_dir(Some(claude_dir(&f)));
    said(&f, SESSION_B, WORK, "a needle", 10);
    open_sheet(&f);
    f.pump_until("the newest", |f| f.ctl.borrow().past_settled());
    f.h.comp.invoke_ssearch_edited("needle".into());
    found(&f, 1);
    f.h.comp.invoke_ssearch_accepted();
    assert_eq!(f.ctl.borrow().search_opening(), Some(false));
    assert!(f.h.comp.get_ssearch_open());
    f.start_restore_and_wait();
    f.h.comp.invoke_ssearch_accepted();
    f.pump_until("the new tab", |f| f.cwds() == [FRONT, WORK]);
}

#[test]
fn escape_closes_stops_the_search_and_gives_the_keys_back() {
    let (f, kp) = started(opts(&[SESSION_B]));
    said(&f, SESSION_B, WORK, "a needle", 10);
    search(&f, &kp, 1);
    // New words, which the session holds too: their search is still to come when the sheet closes.
    tap(&f, &kp, named("Backspace", true));
    assert!(!f.ctl.borrow().past_settled());
    let seq = f.ctl.borrow().search_seq().expect("the sheet is open");
    tap(&f, &kp, named("Escape", true));
    assert!(!f.h.comp.get_ssearch_open());
    assert_eq!(row_count(&f), 0, "nothing said stays on the window");
    assert_eq!(f.h.comp.get_ssearch_query(), "");
    assert_eq!(f.h.comp.get_ssearch_note(), "");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!answers(&f, |_| true), "a stopped search says nothing");
    let late = SearchMsg::Done {
        seq,
        cut: false,
        capped: false,
    };
    f.q.lock()
        .unwrap()
        .push_back(UiMsg::SessionSearch(SearchMsgBox(late)));
    f.pump();
    assert!(!f.h.comp.get_ssearch_open());
    assert_eq!(row_count(&f), 0);
    assert_eq!(f.h.comp.get_ssearch_note(), "", "no late answer is taken");
    assert_eq!(typed(&f, FRONT), "");
    tap(&f, &kp, letter("y", true, false, false));
    assert_eq!(typed(&f, FRONT), "y");
}

#[test]
fn keys_typed_in_the_sheet_never_reach_the_shell() {
    let (f, kp) = started(opts(&[]));
    said(&f, SESSION_B, WORK, "a needle", 10);
    open_sheet(&f);
    // The field has the keys at once, with nothing drawn yet.
    type_text(&f, &kp, "needle");
    assert_eq!(f.h.comp.get_ssearch_query(), "needle");
    for key in ["ArrowDown", "ArrowUp", "Tab", "Backspace"] {
        tap(&f, &kp, named(key, true));
        assert!(f.h.comp.get_ssearch_open(), "{key}");
    }
    assert_eq!(f.h.comp.get_ssearch_query(), "needl");
    assert_eq!(typed(&f, FRONT), "");
}

#[test]
fn app_keys_do_nothing_behind_the_sheet() {
    let (f, _kp) = started(opts(&[]));
    open_sheet(&f);
    assert_eq!(f.key(ctrl("t", "KeyT")), KeyOutcome::Consumed);
    assert_eq!(f.key(ctrl(",", "Comma")), KeyOutcome::Consumed);
    assert_eq!(f.cwds(), [FRONT], "no new tab and no Settings");
    assert!(f.h.comp.get_ssearch_open());
    f.h.comp.invoke_ssearch_close();
    assert_eq!(f.key(ctrl("t", "KeyT")), KeyOutcome::Consumed);
    assert_eq!(f.cwds().len(), 2);
}

#[test]
fn an_answer_after_the_sheet_closed_opens_nothing() {
    let (go, lookup) = slow_lookup();
    let (f, kp) = started(Opts {
        lookup,
        ..opts(&[])
    });
    said(&f, SESSION_B, WORK, "a needle", 10);
    search(&f, &kp, 1);
    enter(&f, &kp);
    assert_eq!(f.ctl.borrow().search_opening(), Some(true));
    tap(&f, &kp, named("Escape", true));
    // Another sheet takes no answer meant for the first.
    search(&f, &kp, 1);
    go.send(()).unwrap();
    let t = Instant::now();
    while !answers(&f, |m| matches!(m, SearchMsg::Checked { .. })) {
        assert!(t.elapsed() < Duration::from_secs(5), "no answer came");
        std::thread::sleep(Duration::from_millis(5));
    }
    f.pump();
    assert!(f.h.comp.get_ssearch_open());
    assert_eq!(f.cwds(), [FRONT]);
    assert!(f.made_with(WORK).is_empty());
}

/// Rule 1299: a new model would build every row again.
#[test]
fn the_rows_model_is_not_replaced_while_results_arrive() {
    let (f, kp) = started(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    said(&f, SESSION_B, FRONT, "a new needle", 10);
    open_sheet(&f);
    let model = f.h.comp.get_ssearch_rows();
    type_text(&f, &kp, "need");
    found(&f, 2);
    type_text(&f, &kp, "le");
    found(&f, 2);
    assert!(f.h.comp.get_ssearch_rows() == model);
}

/// Ctrl+Shift+T is as it was: under the account in use, whose folder is linked again (rules 1236 and 1539).
#[test]
fn a_reopened_tab_still_starts_as_before() {
    let (f, _kp) = started(Opts {
        saved: vec![(FRONT, None), (WORK, None)],
        ..opts(&[])
    });
    f.wait_made(WORK);
    let (io, profile) = with_profile(&f, |io| {
        io.store.lock().unwrap().set_active("claude", LISTED);
    });
    let id = f.ids()[1].clone();
    f.ctl.borrow_mut().close_now(&id);
    let before = relinks(&io);
    f.ctl.borrow_mut().reopen_closed_tab();
    f.pump_until("the reopened tab's shell", |f| f.made_with(WORK).len() == 2);
    assert_eq!(f.cwds(), [FRONT, WORK]);
    let own = account_dir(&profile, "claude", LISTED).unwrap();
    assert_eq!(
        env_of(&f.made_with(WORK)[1], CLAUDE_VAR),
        Some(own.to_string_lossy().into_owned())
    );
    f.pump_until("the links", |_| relinks(&io) > before);
}

// ---- linked computers ----

fn far_session(id: &str, title: &str, age: u64) -> serde_json::Value {
    json!({"id": id, "agent": "claude", "title": title, "line": format!("said about {title}"),
        "folder": "/Users/me/proj", "branch": "main", "age": age, "account": null, "why": null,
        "held": null, "working": false})
}

pub(super) fn sessions_answer(rows: Vec<serde_json::Value>) -> serde_json::Value {
    json!({"sessions": rows, "more": false, "cut": false, "late": false})
}

pub(super) fn linked(id: &str, name: &str) -> crate::machines::Machine {
    crate::machines::Machine {
        id: id.into(),
        name: name.into(),
        kind: Some(Os::Mac),
        ssh: id.into(),
        flare: "flare".into(),
        ..Default::default()
    }
}

/// Two linked computers: `mac` answers with one session of the asked words, `office` as `office` says.
fn link_two(
    f: &Fx,
    office: impl Fn() -> Result<serde_json::Value, LinkError> + Send + Sync + 'static,
) {
    let machines = vec![linked("mac", "Mac mini"), linked("office", "Office PC")];
    let mut c = f.ctl.borrow_mut();
    c.on_msg(UiMsg::Machines(machines));
    c.set_far_links(Arc::new(Told(Arc::new(move |machine, _, params| {
        if machine == "office" {
            return office();
        }
        let words = params["words"].as_str().unwrap_or("nothing yet");
        Ok(sessions_answer(vec![far_session(
            SESSION_A,
            &format!("there {words}"),
            60,
        )]))
    }))));
}

/// All computers are looked through together: this one's rows are there first, the linked ones join them by age, and each
/// row says its computer.
#[test]
fn the_sessions_of_linked_computers_join_with_their_label() {
    let (f, kp) = started(opts(&[]));
    said(&f, SESSION_B, WORK, "a needle here", 10);
    let (go, wait) = channel::<()>();
    let wait = Mutex::new(wait);
    link_two(&f, move || {
        let _ = wait.lock().unwrap().recv();
        Ok(sessions_answer(vec![far_session(
            SESSION_B,
            "a needle in the office",
            5,
        )]))
    });
    open_sheet(&f);
    f.pump_until("two computers", |f| row_count(f) == 2);
    assert_eq!(
        (row(&f, 0).computer.as_str(), row(&f, 1).computer.as_str()),
        (crate::appctl::session_rows::HERE.0, "Mac mini")
    );
    assert_eq!(
        f.h.comp.get_ssearch_note(),
        "Getting sessions from Office PC"
    );
    assert!(f.h.comp.get_ssearch_waiting() && !f.h.comp.get_ssearch_can_again());
    // The same id on another computer is another session.
    go.send(()).unwrap();
    f.pump_until("the last one", |f| row_count(f) == 3);
    assert_eq!(row(&f, 0).computer, "Office PC", "the newest first");
    assert_eq!(f.h.comp.get_ssearch_note(), "");
    go.send(()).unwrap();
    type_text(&f, &kp, "needle");
    f.pump_until("the words", |f| {
        f.ctl.borrow().past_settled() && row_count(f) == 3
    });
    assert_eq!(
        row(&f, 2).name,
        "there needle",
        "they were asked for the words"
    );
    // Enter opens it in a tab on its computer.
    f.h.comp.invoke_ssearch_picked(2);
    assert!(!f.h.comp.get_ssearch_open());
    let front = f.ctl.borrow().front_id().unwrap();
    let c = f.ctl.borrow();
    let tag = c.model().remote_of(&front).cloned().expect("a remote tab");
    assert_eq!(tag.id, "mac");
    assert_eq!(
        c.model().active().map(|t| t.cwd.clone()).as_deref(),
        Some("/Users/me/proj")
    );
}

#[test]
fn a_computer_that_does_not_answer_is_one_line_with_try_again() {
    let (f, _kp) = started(opts(&[]));
    said(&f, SESSION_B, WORK, "a needle here", 10);
    let up = Arc::new(AtomicBool::new(false));
    let is_up = up.clone();
    link_two(&f, move || {
        if is_up.load(Ordering::SeqCst) {
            Ok(sessions_answer(vec![far_session(
                SESSION_B,
                "from the office",
                5,
            )]))
        } else {
            Err(LinkError::Down("no route".into()))
        }
    });
    open_sheet(&f);
    found(&f, 2);
    assert_eq!(
        f.h.comp.get_ssearch_note(),
        "Office PC did not answer. Its sessions are not in this list."
    );
    assert!(f.h.comp.get_ssearch_can_again() && !f.h.comp.get_ssearch_waiting());
    up.store(true, Ordering::SeqCst);
    f.h.comp.invoke_ssearch_again();
    assert!(f.h.comp.get_ssearch_waiting());
    assert_eq!(row_count(&f), 2, "what is there stays");
    found(&f, 3);
    assert_eq!(f.h.comp.get_ssearch_note(), "");
    assert!(!f.h.comp.get_ssearch_can_again());
}

/// Closed and opened again: what the linked computers still say to the first sheet is not in the second.
#[test]
fn an_answer_for_a_closed_sheet_is_dropped() {
    let (f, kp) = started(opts(&[]));
    let (go, wait) = channel::<&'static str>();
    let wait = Mutex::new(wait);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    link_two(&f, move || {
        count.fetch_add(1, Ordering::SeqCst);
        let title = wait.lock().unwrap().recv().unwrap_or("none");
        Ok(sessions_answer(vec![far_session(SESSION_B, title, 5)]))
    });
    open_sheet(&f);
    f.pump_until("the first answer", |f| {
        row_count(f) == 1 && asked.load(Ordering::SeqCst) == 1
    });
    tap(&f, &kp, named("Escape", true));
    go.send("the first sheet's").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    f.pump();
    assert!(!f.h.comp.get_ssearch_open());
    open_sheet(&f);
    go.send("the second sheet's").unwrap();
    found(&f, 2);
    assert_eq!(row(&f, 0).name, "the second sheet's");
}

// ---- under Find a tab (issue #501) ----

/// As `started`, with the sidebar open: Slint takes the keys from a box that is not on the window.
fn beside(opts: Opts) -> (Fx, KeyPath) {
    started_with(opts, |p| {
        flare_settings::sidebar::set_sidebar_mode_stored(
            p,
            flare_settings::sidebar::SidebarMode::Open,
        );
    })
}

fn front_cwd(f: &Fx) -> String {
    let c = f.ctl.borrow();
    c.model().active().map(|t| t.cwd.clone()).unwrap()
}

/// Types `text` in Find a tab, opened with its key.
fn find_a_tab(f: &Fx, kp: &KeyPath, text: &str) {
    tap(f, kp, shift_ctrl("K", "KeyK"));
    assert!(f.h.comp.get_chrome_has_focus());
    type_text(f, kp, text);
    assert_eq!(f.h.comp.get_sidebar_find(), text);
}

/// The last row stands there with and without a tab that matches; typing alone looks for nothing.
#[test]
fn the_last_row_of_find_a_tab_offers_the_old_sessions_and_typing_starts_nothing() {
    let (f, kp) = beside(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    let c = &f.h.comp;
    find_a_tab(&f, &kp, "a");
    assert!(!c.get_side_old_offered(), "one letter is too little");
    tap(&f, &kp, named("Escape", true));
    find_a_tab(&f, &kp, "needle");
    assert!(c.get_side_old_none(), "no open tab has it");
    assert!(c.get_side_old_offered() && c.get_side_old_marked());
    assert!(f.ctl.borrow().search_seq().is_none(), "nothing was asked");
    tap(&f, &kp, named("Escape", true));
    assert!(!c.get_side_old_offered() && !c.get_side_old_none());
}

/// Enter on the row searches the same words in the sidebar, Enter again opens the session, and nothing of it is left.
#[test]
fn enter_searches_the_old_sessions_in_the_sidebar_and_enter_opens_one() {
    let (f, kp) = beside(opts(&[SESSION_A]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    let c = &f.h.comp;
    find_a_tab(&f, &kp, "needle");
    enter(&f, &kp);
    found(&f, 1);
    assert!(c.get_side_old_open() && !c.get_ssearch_open());
    assert!(!c.get_side_old_offered(), "the sessions stand in its place");
    assert_eq!(c.get_ssearch_at(), 0);
    let first = row(&f, 0);
    assert_eq!((first.name.as_str(), first.kind), ("the old needle", 1));
    enter(&f, &kp);
    f.wait_made(WORK);
    f.h.advance(0);
    assert_eq!(front_cwd(&f), WORK);
    assert!(!c.get_side_old_open());
    assert_eq!(row_count(&f), 0, "nothing said is left on the window");
    assert_eq!(c.get_sidebar_find(), "");
    assert_eq!(typed(&f, FRONT), "", "nothing was the shell's");
}

/// Up and Down go through the tabs and the old sessions in one circle; a pressed session opens.
#[test]
fn the_mark_goes_from_the_tabs_to_the_old_sessions_and_round() {
    let (f, kp) = beside(opts(&[SESSION_A, SESSION_B]));
    // The words are in the name of the open tab's folder too.
    let name =
        f.h.comp
            .get_tab_rows()
            .row_data(0)
            .unwrap()
            .label
            .to_string();
    let words = format!("{name}{name}");
    said(&f, SESSION_A, WORK, &format!("old {words}"), 7200);
    said(&f, SESSION_B, WORK, &format!("new {words}"), 10);
    let c = &f.h.comp;
    find_a_tab(&f, &kp, &words);
    f.h.click(100.0, c.get_side_old_offer_y() + 23.0);
    found(&f, 2);
    assert_eq!(c.get_ssearch_at(), 0);
    tap(&f, &kp, named("ArrowDown", true));
    assert_eq!(c.get_ssearch_at(), 1, "the box has the keys after a press");
    tap(&f, &kp, named("ArrowDown", true));
    assert_eq!(c.get_ssearch_at(), 0, "around the end");
    f.h.click(100.0, c.get_side_old_first_y() + 50.0 + 20.0);
    f.wait_made(WORK);
    assert_eq!(front_cwd(&f), WORK);
}

/// Another letter ends the search: the row is back, and no computer hears the new words.
#[test]
fn another_letter_ends_the_old_search_and_asks_no_computer() {
    let (f, kp) = beside(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needles", 7200);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    link_two(&f, move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(sessions_answer(vec![]))
    });
    let c = &f.h.comp;
    find_a_tab(&f, &kp, "needle");
    f.h.advance(300);
    f.pump();
    assert_eq!(asked.load(Ordering::SeqCst), 0, "typing sends nothing");
    enter(&f, &kp);
    f.pump_until("the answers", |f| f.ctl.borrow().past_settled());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    type_text(&f, &kp, "s");
    assert!(!c.get_side_old_open() && c.get_side_old_offered());
    assert_eq!(row_count(&f), 0);
    f.h.advance(300);
    f.pump();
    assert_eq!(asked.load(Ordering::SeqCst), 1, "not the new words");
}

/// The sheet takes the place of the sidebar's search, and is not blocked by it.
#[test]
fn the_sheet_takes_over_from_the_sidebars_search() {
    let (f, kp) = beside(opts(&[]));
    said(&f, SESSION_A, WORK, "the old needle", 7200);
    find_a_tab(&f, &kp, "needle");
    enter(&f, &kp);
    found(&f, 1);
    tap(&f, &kp, shift_ctrl("H", "KeyH"));
    assert!(f.h.comp.get_ssearch_open() && !f.h.comp.get_side_old_open());
    assert_eq!(f.h.comp.get_sidebar_find(), "");
}
