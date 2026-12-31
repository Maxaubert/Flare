//! A removed account's tabs (rules 1602, 1608 and 1609) in the real window controller: fake shells, fixture folders, and
//! the saved files of the real case of 2026-12-14. No real program, login or home is touched.

use std::path::PathBuf;

use super::claude_sessions_tests::*;
use super::*;
use crate::accounts::{AccountRead, Accounts, AccountsIo, DEFAULT_ID, RealIo, Status};
use crate::accounts_page::{AccountsHub, Hub};
use crate::sessions::ClaudeSessionLookup;

/// The removed account of the real case.
const GHOST: &str = "ff3d02f9";
const WORK: &str = "3fa9c2d1";
const VAR: &str = "CLAUDE_CONFIG_DIR";

/// The real file work on fixture folders; the default account's reads, checks and sign-out never leave the test.
struct FixtureIo(RealIo);

impl AccountsIo for FixtureIo {
    fn profile(&self) -> PathBuf {
        self.0.profile()
    }
    fn load(&self) -> Accounts {
        self.0.load()
    }
    fn save(&self, a: &Accounts) -> std::io::Result<()> {
        self.0.save(a)
    }
    fn read(&self, _ai: &str, _id: &str) -> AccountRead {
        AccountRead::default()
    }
    fn check(&self, _ai: &str, _id: &str) -> Status {
        Status::Unknown
    }
    fn make(&self, ai: &str, id: &str) -> std::io::Result<()> {
        self.0.make(ai, id)
    }
    fn relink(&self, ai: &str, id: &str) -> bool {
        self.0.relink(ai, id)
    }
    fn share_settings(&self) {
        self.0.share_settings();
    }
    fn sign_out_default(&self, _ai: &str) -> Result<(), String> {
        Err("never in a test".into())
    }
    fn remove(&self, ai: &str, id: &str) -> std::io::Result<()> {
        self.0.remove(ai, id)
    }
    fn import_avatar(&self, _: &str, _: &str, _: &std::path::Path) -> Result<(), String> {
        Err("never in a test".into())
    }
    fn list_reads(&self, ai: &str) -> bool {
        self.0.list_reads(ai)
    }
    fn folders(&self, ai: &str) -> Vec<String> {
        self.0.folders(ai)
    }
    fn remove_ghost(&self, ai: &str, id: &str) -> std::io::Result<bool> {
        assert_eq!(ai, "claude", "Codex would be asked");
        self.0.remove_ghost(ai, id)
    }
    fn login_there(&self, ai: &str, id: &str) -> crate::accounts::Login {
        self.0.login_with(ai, id, &|| Some(false))
    }
    fn discard(&self, ai: &str, id: &str) -> std::io::Result<crate::accounts::Login> {
        self.0.discard_with(ai, id, &|| Some(false))
    }
    fn drop_avatar(&self, _ai: &str, _id: &str) {}
    fn folder(&self, _ai: &str, _id: &str) -> Option<PathBuf> {
        None
    }
    fn agy_here(&self) -> bool {
        false
    }
}

fn hub_of(f: &Fx, io: Arc<dyn AccountsIo>) -> Hub {
    let q = f.q.clone();
    let post: Post = Arc::new(move |m| q.lock().unwrap().push_back(m));
    let hub = Rc::new(RefCell::new(AccountsHub::new(io, post)));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub
}

fn pwsh_fx() -> Fx {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f
}

/// What `tabs.json` on disk says of the tab in place `i`.
fn on_disk(f: &Fx, i: usize) -> Option<SavedTab> {
    let raw = std::fs::read_to_string(f.dir.path().join("tabs.json")).ok()?; // sync-ok: test code only
    flare_tabs::restore::parse_tabs(&raw).tabs.get(i).cloned()
}

fn removed(io: &crate::accounts::FakeIo) -> bool {
    io.calls().contains(&format!("remove claude {WORK}"))
}

/// A tab in `C:\a` under the extra account, with the default one in use again.
fn tab_under_work(f: &Fx) -> String {
    f.ctl.borrow_mut().quick_account_picked(WORK);
    f.open_tabs(&["C:\\a"]);
    f.ctl.borrow_mut().quick_account_picked(DEFAULT_ID);
    crate::accounts::set_active_dir("claude", None);
    id_of(f, "C:\\a")
}

/// Rules 1608 and 1609, the real case of 2026-12-14 from its saved files: `accounts.json` lists only the default
/// account, `tabs.json` still names `ff3d02f9`, whose folder Claude made again, signed out and empty. The restore
/// answers before anything else read the store. One tab saved its session, the other (as in the real file) `new`.
#[test]
fn the_real_case_comes_back_on_the_account_in_use() {
    real_case(false);
}

/// Rules 1602 and 1609, the same case in the order the app has: the list is read long before the restore answers, so
/// what the saved tabs prove still reaches the resume (`--allow-account-switch`).
#[test]
fn the_real_case_comes_back_also_when_the_list_was_read_first() {
    real_case(true);
}

fn real_case(list_first: bool) {
    let t = tempfile::tempdir().unwrap();
    let (home, profile) = (t.path().join("home"), t.path().join("profile"));
    let chats = home.join(".claude").join("projects").join("C--w");
    std::fs::create_dir_all(&chats).unwrap();
    let chat = chats.join(format!("{SID}.jsonl"));
    let line = "{\"type\":\"user\",\"entrypoint\":\"cli\",\"message\":\"hi\"}\n";
    std::fs::write(&chat, line).unwrap(); // sync-ok: test fixture
    let ghost = profile.join("accounts").join("claude").join(GHOST);
    std::fs::create_dir_all(ghost.join("backups")).unwrap(); // sync-ok: test fixture
    let made_again = r#"{"numStartups":2,"theme":"dark"}"#;
    std::fs::write(ghost.join(".claude.json"), made_again).unwrap(); // sync-ok: test fixture
    let list = r#"{"claude":{"active":"default","list":[{"id":"default","email":null,"plan":null,"avatar":null,"dir":null}]}}"#;
    std::fs::write(profile.join("accounts.json"), list).unwrap(); // sync-ok: test fixture
    // The entry `tabs.json` kept that day, as the app reads it.
    let raw = r#"{"tabs":[{"cwd":"C:\\x","agent":"claude","session":"new","accounts":{"claude":"ff3d02f9"}}],"active":0}"#;
    let kept = flare_tabs::restore::parse_tabs(raw).tabs.remove(0);
    assert_eq!(kept.session.as_deref(), Some("new"));
    assert_eq!(kept.accounts, [("claude".to_string(), GHOST.to_string())]);
    let f = fx_with(Opts {
        saved: vec![
            ("C:\\w", Some(AgentKind::Claude)),
            ("C:\\x", Some(AgentKind::Claude)),
        ],
        saved_sessions: vec![Some(SID), Some("new")],
        saved_accounts: vec![vec![("claude", GHOST)], vec![("claude", GHOST)]],
        lookup: Some(Arc::new(
            ClaudeSessionLookup::new(Some(home.clone())).with_profile(Some(profile.clone())),
        )),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    let hub = hub_of(
        &f,
        Arc::new(FixtureIo(RealIo {
            profile: profile.clone(),
            home: Some(home),
        })),
    );
    if list_first {
        hub.borrow().start();
        f.pump_until("the list", |_| hub.borrow().loaded());
    }
    f.start_restore_and_wait();
    f.wait_made("C:\\w");
    f.wait_made("C:\\x");
    let own = &f.made_with("C:\\w")[0];
    assert_eq!(env_var(own, VAR), None, "never the deleted folder");
    assert_eq!(env_var(own, "FLARE_RESUME_ID").as_deref(), Some(SID));
    assert!(own.spec().args.join(" ").contains("--allow-account-switch"));
    assert_eq!(env_var(&f.made_with("C:\\x")[0], VAR), None);
    f.ctl.borrow_mut().refresh();
    f.pump_until("tabs.json", |f| {
        on_disk(f, 0).is_some_and(|t| t.accounts.is_empty() && t.session.as_deref() == Some(SID))
            && on_disk(f, 1).is_some_and(|t| t.accounts.is_empty())
    });
    if !list_first {
        hub.borrow().start();
    }
    f.tick_until("the folder made again to go", |_| !ghost.exists());
    assert_eq!(std::fs::read_to_string(&chat).unwrap(), line); // sync-ok: test fixture
}

/// A profile with one added account that never signed in (its list says so as `entry` does) and its folder, and a Flare
/// that starts on it with the saved tabs `saved`, each in that account's folder.
fn left_over(list: &str, saved: Vec<(&'static str, Option<AgentKind>)>) -> LeftOver {
    let t = tempfile::tempdir().unwrap();
    let (home, profile) = (t.path().join("home"), t.path().join("profile"));
    let chats = home.join(".claude").join("projects").join("C--w");
    std::fs::create_dir_all(&chats).unwrap(); // sync-ok: test fixture
    std::fs::write(chats.join("s.jsonl"), "keep").unwrap(); // sync-ok: test fixture
    let io = RealIo {
        profile: profile.clone(),
        home: Some(home),
    };
    io.make("claude", GHOST).unwrap();
    std::fs::write(profile.join("accounts.json"), list).unwrap(); // sync-ok: test fixture
    let f = fx_with(Opts {
        saved_accounts: saved.iter().map(|_| vec![("claude", GHOST)]).collect(),
        saved,
        ..Opts::default()
    });
    let hub = hub_of(&f, Arc::new(FixtureIo(io)));
    LeftOver {
        folder: profile.join("accounts").join("claude").join(GHOST),
        chat: chats.join("s.jsonl"),
        f,
        hub,
        _dir: t,
    }
}

struct LeftOver {
    f: Fx,
    hub: Hub,
    folder: PathBuf,
    chat: PathBuf,
    _dir: tempfile::TempDir,
}

/// What an older Flare wrote, and what this one does.
const OLD_LIST: &str = r#"{"claude":{"active":"default","list":[{"id":"default","email":null,"plan":null,"avatar":null,"dir":null},{"id":"ff3d02f9","email":null,"plan":null,"avatar":null,"dir":"accounts/claude/ff3d02f9"}]}}"#;
const NEW_LIST: &str = r#"{"claude":{"active":"default","adding":["ff3d02f9"],"list":[{"id":"default","email":null,"plan":null,"avatar":null,"dir":null}]}}"#;

/// Rule 1617: after a restart the account whose sign-in never finished goes with its folder, from an older Flare's list
/// and from this one's, and the shared conversations stay.
#[test]
fn a_left_over_new_account_goes_after_a_restart() {
    for list in [OLD_LIST, NEW_LIST] {
        let l = left_over(list, Vec::new());
        l.hub.borrow().start();
        l.f.pump_until("the list", |_| l.hub.borrow().loaded());
        later(&l.f, 1000);
        assert!(l.folder.is_dir(), "the saved tabs are not back yet");
        l.f.start_restore_and_wait();
        l.f.tick_until("its folder to go", |_| !l.folder.exists());
        l.f.tick_until("its entry to go", |_| {
            !l.hub.borrow().store().claude.knows(GHOST)
        });
        assert_eq!(
            l.hub
                .borrow()
                .info()
                .rows
                .iter()
                .filter(|r| r.ai == "claude")
                .count(),
            1
        );
        assert!(
            !l.f.ctl.borrow().deps.host.account_switch(),
            "no resume changes"
        );
        assert_eq!(std::fs::read_to_string(&l.chat).unwrap(), "keep"); // sync-ok: test fixture
    }
}

/// Rule 1617: its sign-in tab comes back under it: the folder stays while the tab is open, the list stays clean, the same
/// account is used by "Add account", and it goes once the tab closes.
#[test]
fn a_restored_sign_in_tab_keeps_its_account_until_it_closes() {
    for (list, list_first) in [
        (OLD_LIST, false),
        (NEW_LIST, false),
        (OLD_LIST, true),
        (NEW_LIST, true),
    ] {
        let l = left_over(list, vec![("C:\\h", None), ("C:\\i", None)]);
        if list_first {
            l.hub.borrow().start();
            l.f.pump_until("the list", |_| l.hub.borrow().loaded());
        }
        l.f.start_restore_and_wait();
        if !list_first {
            l.hub.borrow().start();
        }
        l.f.wait_made("C:\\h");
        let var = env_var(&l.f.made_with("C:\\h")[0], VAR);
        assert!(var.is_some_and(|v| v.ends_with(GHOST)), "its own folder");
        l.f.tick_until("it to leave the list", |_| {
            l.hub.borrow().store().claude.find(GHOST).is_none()
        });
        l.f.tick_until("the tabs to be watched", |_| l.hub.borrow().signing_in());
        later(&l.f, 120_000);
        assert!(l.folder.is_dir());
        assert_eq!(l.f.made_with("C:\\h").len(), 1, "its shell is left alone");
        // Back at their prompts, as a restored shell is: "Add account" starts the sign-in again in a tab of its own.
        l.f.wait_made("C:\\i");
        prompt(&l.f, "C:\\h");
        prompt(&l.f, "C:\\i");
        let tabs = l.f.ids();
        l.f.ctl.borrow_mut().quick_account_add();
        l.f.pump_until("the sign-in tab", |f| f.ids().len() == tabs.len() + 1);
        assert_eq!(l.hub.borrow().store().claude.adding, [GHOST]);
        let all = l.f.ids();
        for (i, t) in all.iter().enumerate() {
            assert!(l.folder.is_dir(), "{i} of {} closed", all.len());
            l.f.ctl.borrow_mut().close_now(t);
            if i + 1 < all.len() {
                later(&l.f, 120_000);
            }
        }
        l.f.tick_until("its folder to go", |_| !l.folder.exists());
    }
}

/// Rule 1617: a hidden session in the folder keeps it, and is not read as a sign-in tab that closed over and over.
#[test]
fn a_hidden_session_keeps_an_unfinished_accounts_folder() {
    let l = left_over(NEW_LIST, Vec::new());
    let id =
        l.f.ctl
            .borrow_mut()
            .model
            .open_hidden("C:\\hid", "Mac Mini", None, None, 0);
    let env = vec![(VAR.to_string(), l.folder.to_string_lossy().into_owned())];
    l.f.ctl
        .borrow_mut()
        .deps
        .host
        .spawn_with(&id, "C:\\hid", None, env);
    l.f.start_restore_and_wait();
    l.hub.borrow().start();
    l.f.pump_until("the list", |_| l.hub.borrow().loaded());
    for _ in 0..5 {
        later(&l.f, 60_000);
        assert!(!l.hub.borrow().signing_in());
    }
    assert!(l.folder.is_dir());
    l.f.ctl.borrow_mut().model.close_hidden(&id);
    l.f.tick_until("its folder to go", |_| !l.folder.exists());
}

/// Rule 1609: a saved account that is gone gives way to the account in use, an extra one too, and the saved pick
/// follows.
#[test]
fn a_gone_account_gives_way_to_the_one_in_use() {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        saved_accounts: vec![vec![("claude", GHOST)]],
        ..Opts::default()
    });
    let io = Arc::new(crate::accounts::FakeIo::sample(PathBuf::from("prof")));
    io.store.lock().unwrap().set_active("claude", WORK);
    hub_of(&f, io);
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    assert!(env_var(&f.made_with("C:\\a")[0], VAR).is_some_and(|v| v.ends_with(WORK)));
    f.ctl.borrow_mut().refresh();
    f.pump_until("tabs.json", |f| {
        on_disk(f, 0).is_some_and(|t| t.accounts == [("claude".to_string(), WORK.to_string())])
    });
    crate::accounts::set_active_dir("claude", None);
}

/// Rule 1602: the real case's two states keep the folder: a Claude whose prompt box is not on the screen
/// (`box-not-read`), and one that has named no session (`no-session`). The first moves once its box is back.
#[test]
fn a_claude_that_cannot_move_keeps_its_folder() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    let a = tab_under_work(&f);
    idle_claude(&f, "C:\\a");
    let picker: String = (1..=20).map(|i| format!("\r\n  {i}. a model")).collect();
    f.say("C:\\a", &format!("\r\n  Select model{picker}"));
    f.pump_until("the box gone", |f| {
        f.ctl.borrow().claude_facts(&a).prompt_box.is_none()
    });
    remove_account(&f, WORK);
    later(&f, 120_000);
    assert!(!removed(&io), "box-not-read: its Claude still runs");
    assert_eq!(written(&f, "C:\\a"), "");
    boxed(&f, "C:\\a", "");
    leaves(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    assert_eq!(env_var(&f.made_with("C:\\a")[1], VAR), None);

    let f = pwsh_fx();
    let io = with_accounts(&f);
    tab_under_work(&f);
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "half a thought");
    remove_account(&f, WORK);
    later(&f, 120_000);
    assert!(!removed(&io), "no-session: its Claude still runs");
    assert_eq!(written(&f, "C:\\a"), "", "nor is its text lost");
}

/// Rule 1608: a Claude on a removed account in which nothing was sent starts again, new, on the account in use.
#[test]
fn a_claude_with_nothing_sent_starts_again_on_the_account_in_use() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    tab_under_work(&f);
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    remove_account(&f, WORK);
    leaves(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, VAR), None);
    assert!(new.spec().args.join(" ").ends_with("; claude"));
    f.pump_until("the folder", |f| {
        f.ctl.borrow_mut().host_wake();
        removed(&io)
    });
}

/// Rule 1608: a conversation the person resumed by hand names no session before its next message, so it looks like a
/// Claude with nothing in it. It is never ended for a blank one: the folder waits, and the shell starts again once the
/// person ended that Claude.
#[test]
fn a_conversation_resumed_by_hand_is_never_replaced() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    let a = tab_under_work(&f);
    plain_shell(&f, "C:\\a");
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    h.send_text("claude -c\r");
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    let typed = written(&f, "C:\\a");
    remove_account(&f, WORK);
    later(&f, 60_000);
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), typed, "no exit");
    assert_eq!(f.made_with("C:\\a").len(), 1);
    assert!(!removed(&io));
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.agent_exits(&a);
    f.pump_until("a's new shell", |f| {
        f.ctl.borrow_mut().host_wake();
        f.made_with("C:\\a").len() == 2
    });
    assert_eq!(env_var(&f.made_with("C:\\a")[1], VAR), None);
}

/// Rule 1608: a WSL shell is left as it is, also when it reports its prompt: what runs inside it cannot be seen.
#[test]
fn a_wsl_shell_is_left_alone() {
    let mut wsl = resume_pwsh();
    wsl.id = "wsl-Ubuntu".into();
    let f = fx_with(Opts {
        shells: Some(vec![wsl]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    let a = tab_under_work(&f);
    plain_shell(&f, "C:\\a");
    assert!(f.ctl.borrow().claude_facts(&a).at_prompt);
    remove_account(&f, WORK);
    later(&f, 60_000);
    later(&f, 60_000);
    assert_eq!(f.made_with("C:\\a").len(), 1);
    assert!(!removed(&io), "its folder stays until the tab closes");
}

/// Rule 1609: a list that cannot be read proves no removal: the restore does not write over it.
#[test]
fn a_broken_list_is_not_written_over_by_the_restore() {
    let t = tempfile::tempdir().unwrap();
    let list = t.path().join("accounts.json");
    std::fs::write(&list, "{ half").unwrap(); // sync-ok: test fixture
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        saved_accounts: vec![vec![("claude", GHOST)]],
        ..Opts::default()
    });
    let io = RealIo {
        profile: t.path().to_path_buf(),
        home: Some(t.path().join("home")),
    };
    let hub = hub_of(&f, Arc::new(FixtureIo(io)));
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    assert!(!hub.borrow().store().claude.crossed);
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "{ half"); // sync-ok: test fixture
}

/// Rule 1608: a shell at its prompt under a removed account starts again on the account in use, and only then the
/// folder goes. A half-typed line holds it back.
#[test]
fn a_shell_at_its_prompt_leaves_the_removed_account() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    let a = tab_under_work(&f);
    plain_shell(&f, "C:\\a");
    f.ctl.borrow().handle_of(&a).unwrap().send_text("git sta");
    f.pump_until("the typing", |f| {
        f.ctl.borrow_mut().host_wake();
        !f.ctl.borrow().hub.at_prompt(&a)
    });
    remove_account(&f, WORK);
    later(&f, 1000);
    assert!(!removed(&io), "its shell still names the folder");
    assert_eq!(f.made_with("C:\\a").len(), 1, "typed text is never lost");
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, VAR), None);
    assert_eq!(
        env_var(new, "FLARE_RESUME_ID"),
        None,
        "a plain shell stays one"
    );
    // The old one ends on a thread of its own.
    f.pump_until("a's old shell gone", |f| f.made_with("C:\\a")[0].killed());
    assert!(f.ctl.borrow().model().accounts_of(&a).is_empty());
    f.pump_until("the folder", |f| {
        f.ctl.borrow_mut().host_wake();
        removed(&io)
    });
}

/// Rule 1608: a program the shell runs in the background is not stopped: the tab waits, and is looked at again.
#[test]
fn a_shell_that_runs_a_program_waits() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    tab_under_work(&f);
    let free = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = Arc::clone(&free);
    f.ctl.borrow_mut().leaving.shell_free =
        Arc::new(move |_| asked.load(std::sync::atomic::Ordering::SeqCst));
    plain_shell(&f, "C:\\a");
    remove_account(&f, WORK);
    later(&f, 60_000);
    later(&f, 60_000);
    assert_eq!(f.made_with("C:\\a").len(), 1);
    assert!(!removed(&io));
    free.store(true, std::sync::atomic::Ordering::SeqCst);
    later(&f, 60_000);
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    f.pump_until("the folder", |f| {
        f.ctl.borrow_mut().host_wake();
        removed(&io)
    });
}

/// Rules 1608 and 1609: the resume failed under the removed account, so the tab's new shell resumes that session on
/// the account in use. Once something was entered in the shell, it stays a plain shell.
#[test]
fn a_failed_resume_is_tried_again_on_the_account_in_use() {
    for entered in [false, true] {
        let f = fx_with(Opts {
            saved: vec![("C:\\a", Some(AgentKind::Claude))],
            saved_sessions: vec![Some(SID)],
            saved_accounts: vec![vec![("claude", WORK)]],
            lookup: lookup_of(&FixedSessions::new(&[SID])),
            shells: Some(vec![resume_pwsh()]),
            plugin_dir: Some("C:\\plugin".into()),
            ..Opts::default()
        });
        let io = with_accounts(&f);
        f.start_restore_and_wait();
        f.wait_made("C:\\a");
        let a = id_of(&f, "C:\\a");
        fail_resume(&f, &a, "C:\\a");
        if entered {
            prompt(&f, "C:\\a");
        }
        remove_account(&f, WORK);
        f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
        let new = &f.made_with("C:\\a")[1];
        assert_eq!(env_var(new, VAR), None);
        let resumes = env_var(new, "FLARE_RESUME_ID");
        assert_eq!(resumes.as_deref(), (!entered).then_some(SID));
        f.pump_until("the folder", |f| {
            f.ctl.borrow_mut().host_wake();
            removed(&io)
        });
    }
}

/// Rule 1609: the conversation of a failed resume that the person opened in another tab is that tab's: it is never
/// resumed a second time, nor saved twice.
#[test]
fn a_kept_session_another_tab_runs_is_not_resumed_twice() {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", Some(AgentKind::Claude))],
        saved_sessions: vec![Some(SID)],
        saved_accounts: vec![vec![("claude", WORK)]],
        lookup: lookup_of(&FixedSessions::new(&[SID])),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    with_accounts(&f);
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    let a = id_of(&f, "C:\\a");
    fail_resume(&f, &a, "C:\\a");
    assert_eq!(f.ctl.borrow().model().kept_session(&a), Some(SID));
    f.open_tabs(&["C:\\b"]);
    idle_claude(&f, "C:\\b");
    remove_account(&f, WORK);
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    assert_eq!(env_var(&f.made_with("C:\\a")[1], "FLARE_RESUME_ID"), None);
    let mut c = f.ctl.borrow_mut();
    c.sync_model_agents();
    let saved = c.model().saved();
    let with = |s: &SavedTab| s.session.as_deref() == Some(SID);
    assert_eq!(saved.tabs.iter().filter(|t| with(t)).count(), 1);
}

/// Rule 1609: a resumed Claude that ended before anything was typed in its tab was not ended by the person, whatever it
/// said: its session stays. One the person typed in, and ended, leaves none.
#[test]
fn a_resume_that_ended_by_itself_keeps_the_session() {
    for typed in [false, true] {
        let f = fx_with(Opts {
            saved: vec![("C:\\a", Some(AgentKind::Claude))],
            saved_sessions: vec![Some(SID)],
            lookup: lookup_of(&FixedSessions::new(&[SID])),
            shells: Some(vec![resume_pwsh()]),
            plugin_dir: Some("C:\\plugin".into()),
            ..Opts::default()
        });
        f.start_restore_and_wait();
        f.wait_made("C:\\a");
        let a = f.claude_in("C:\\a");
        if typed {
            f.ctl.borrow().handle_of(&a).unwrap().send_text("/exit\r");
        }
        f.say("C:\\a", "\r\nerror: some other words\r\n\x1b]0;\x07");
        prompt(&f, "C:\\a");
        f.agent_exits(&a);
        f.pump_until("claude gone", |f| !f.ctl.borrow().hub.agent_here(&a));
        later(&f, 20_000);
        let mut c = f.ctl.borrow_mut();
        c.sync_model_agents();
        let t = c.model().saved().tabs[0].clone();
        let want = (!typed).then(|| SID.to_string());
        assert_eq!(t.session, want, "typed: {typed}");
        assert_eq!(t.agent.is_some(), !typed);
    }
}

/// Rule 1609: a saved session whose file was not found stays with the tab under the blank Claude, and once the person
/// ended that one.
#[test]
fn a_session_not_found_stays_when_the_blank_claude_is_ended() {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", Some(AgentKind::Claude))],
        saved_sessions: vec![Some(SID)],
        lookup: lookup_of(&FixedSessions::new(&[])),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    let a = f.claude_in("C:\\a");
    let saved = |f: &Fx| {
        let mut c = f.ctl.borrow_mut();
        c.sync_model_agents();
        c.model().saved().tabs[0].session.clone()
    };
    assert_eq!(saved(&f).as_deref(), Some(SID), "under the blank Claude");
    f.ctl.borrow().handle_of(&a).unwrap().send_text("/exit\r");
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.agent_exits(&a);
    f.pump_until("claude gone", |f| !f.ctl.borrow().hub.agent_here(&a));
    later(&f, 20_000);
    assert_eq!(saved(&f).as_deref(), Some(SID), "once it was ended");
}

/// Rule 1608: a key typed while the worker looked at the shell, its event still waiting, holds the new shell back.
#[test]
fn a_key_typed_during_the_look_is_not_lost() {
    let f = pwsh_fx();
    with_accounts(&f);
    let a = tab_under_work(&f);
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    f.ctl.borrow_mut().leaving.shell_free = Arc::new(move |_| {
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5)); // sync-ok: test code only
        true
    });
    plain_shell(&f, "C:\\a");
    remove_account(&f, WORK);
    let answered = |f: &Fx| {
        let q = f.q.lock().unwrap();
        q.iter().any(|m| matches!(m, UiMsg::AccountTabChecked(_)))
    };
    f.pump();
    go.send(()).unwrap();
    let t = Instant::now();
    while !answered(&f) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(2)); // sync-ok: test code only
    }
    assert!(answered(&f));
    f.ctl.borrow().handle_of(&a).unwrap().send_text("g");
    f.pump();
    later(&f, 1000);
    assert_eq!(f.made_with("C:\\a").len(), 1, "the typed key stands");
}

/// Rule 1602: a Claude on a removed account whose folder is gone has no "Fork session": the new tab would run under
/// another account, which cannot read the conversation. Another tab's Claude still has it.
#[test]
fn a_claude_on_a_deleted_account_has_no_fork_row() {
    let f = pwsh_fx();
    with_accounts(&f);
    let a = tab_under_work(&f);
    remove_account(&f, WORK);
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow_mut().drop_left(&|_, _| false);
    f.pump_until("the folder", |_| {
        hub.borrow().store().claude.leaving.is_empty()
    });
    f.open_tabs(&["C:\\b"]);
    idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    let forks = |tab: &str| {
        let rows = tab_menu(&f, tab);
        rows.iter().any(|r| r.0 == crate::claude_sessions::FORK_TAB)
    };
    assert_eq!(f.ctl.borrow().hub.claude_session(&a), Some(SID));
    assert!(forks(&b));
    assert!(!forks(&a));
}

/// Rules 1602 and 1609: a fork of a Claude on a removed account whose folder is still there starts on the account in
/// use, as a restored tab does: no new shell names the removed account.
#[test]
fn a_fork_from_a_removed_account_starts_on_the_account_in_use() {
    let f = pwsh_fx();
    let io = with_accounts(&f);
    let a = tab_under_work(&f);
    idle_claude(&f, "C:\\a");
    // At work, so the account move does not end this Claude first.
    working(&f, "C:\\a");
    remove_account(&f, WORK);
    assert!(!removed(&io), "its folder is still there");
    assert!(env_var(&f.made_with("C:\\a")[0], VAR).is_some_and(|v| v.ends_with(WORK)));
    let rows = tab_menu(&f, &a);
    assert!(rows.iter().any(|r| r.0 == crate::claude_sessions::FORK_TAB));
    f.ctl
        .borrow_mut()
        .session_pick(&a, crate::claude_sessions::Pick::ForkTab);
    f.pump_until("the fork's shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, VAR), None);
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    let line = new.spec().args.join(" ");
    assert!(
        line.contains("--fork-session --allow-account-switch"),
        "{line}"
    );
    assert_eq!(written(&f, "C:\\a"), "", "the first goes on");
}

/// Rule 1609: a Claude the person ended leaves no session behind, as before.
#[test]
fn a_claude_the_person_ended_keeps_nothing() {
    let f = pwsh_fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.ctl.borrow().handle_of(&a).unwrap().send_text("/exit\r");
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.agent_exits(&a);
    f.pump_until("claude gone", |f| !f.ctl.borrow().hub.agent_here(&a));
    later(&f, 20_000);
    let mut c = f.ctl.borrow_mut();
    c.sync_model_agents();
    let t = c.model().saved().tabs[0].clone();
    assert_eq!((t.agent, t.session), (None, None));
}

/// Rule 1609: a resume that failed ("No conversation found") keeps the tab's session in `tabs.json`: at the bare shell,
/// and under a new Claude that has named none. A session that one names takes its place.
#[test]
fn a_failed_resume_never_forgets_the_session() {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", Some(AgentKind::Claude))],
        saved_sessions: vec![Some(SID)],
        lookup: lookup_of(&FixedSessions::new(&[SID])),
        shells: Some(vec![resume_pwsh()]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    let a = id_of(&f, "C:\\a");
    fail_resume(&f, &a, "C:\\a");
    let saved = |f: &Fx| {
        let mut c = f.ctl.borrow_mut();
        c.sync_model_agents();
        let t = c.model().saved().tabs[0].clone();
        (t.agent, t.session)
    };
    let kept = (Some(AgentKind::Claude), Some(SID.to_string()));
    assert_eq!(saved(&f), kept, "at the bare shell");
    f.claude_in("C:\\a");
    assert_eq!(saved(&f), kept, "never turned into new");
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=working;session={SESSION_B}\x07"),
    );
    f.pump_until("the new session", |f| {
        f.ctl.borrow().hub.claude_session(&a) == Some(SESSION_B)
    });
    assert_eq!(saved(&f).1.as_deref(), Some(SESSION_B));
}

/// `claude --resume` in `cwd` finds nothing, says so and ends: the shell shows its prompt.
fn fail_resume(f: &Fx, tab: &str, cwd: &str) {
    f.say(
        cwd,
        &format!("{TITLE_IDLE}\r\nNo conversation found with session ID: {SID}\r\n\x1b]0;\x07"),
    );
    f.pump();
    prompt(f, cwd);
    f.agent_exits(tab);
    f.pump_until("claude gone", |f| !f.ctl.borrow().hub.agent_here(tab));
    later(f, 20_000);
}
