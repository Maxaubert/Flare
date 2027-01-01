//! The web panel of a remote tab in the browsers of its linked computer (`web_ctl::remote`), with stand-ins for the
//! browser and for ssh. Most tests turn the switch on: it is off in every build.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Condvar, Mutex};

use flare_ctl::code;
use flare_surfaces::agent_job::Op as AgentOp;
use flare_surfaces::hostproxy::Side;
use flare_surfaces::store::PanelStore;
use flare_web::fake::Call;
use flare_web::remote::Computer;
use flare_web::{Nav, WebEvent};
use serde_json::Value;

use super::web_tests::{Slot, agent_op, app_in, app_op, ask, fake, finish, open_op, with_fake};
use super::*;
use crate::ctl_app::{CtlOp, NavTo};
use crate::host_tunnels::{DoorOpener, Times, computer};
use crate::machines::{Machine, machines_json};
use crate::remote_browser::Folders;
use crate::remote_tunnel::Tunnel;

const OWN: &str = "http://localhost:5173/";
const PUBLIC: &str = "https://site.example/";
const FOLDER: &str = "/work/site";

fn machine(id: &str, key: &str) -> Machine {
    Machine {
        id: id.into(),
        name: format!("The {id}"),
        ssh: id.into(),
        flare: "flare".into(),
        host_key: Some(key.into()),
        ..Machine::default()
    }
}

fn name_of(m: &Machine) -> Computer {
    let (id, who) = computer(m);
    Computer::new(&id, &who)
}

/// A stand-in for ssh: it can be held, and can fail. Never a real ssh.
#[derive(Default)]
struct Door {
    starts: AtomicUsize,
    ends: Arc<AtomicUsize>,
    fails: Mutex<Option<String>>,
    held: Mutex<bool>,
    let_go: Condvar,
}

impl Door {
    fn opener(self: &Arc<Self>) -> DoorOpener {
        let me = Arc::clone(self);
        Arc::new(move |_| {
            me.starts.fetch_add(1, Ordering::SeqCst);
            let held = me.held.lock().unwrap();
            drop(me.let_go.wait_while(held, |h| *h).unwrap());
            if let Some(why) = me.fails.lock().unwrap().clone() {
                return Err(why);
            }
            let ends = Arc::clone(&me.ends);
            Ok(Tunnel::new(
                1,
                Box::new(move || {
                    ends.fetch_add(1, Ordering::SeqCst);
                }),
            ))
        })
    }

    fn hold(&self, on: bool) {
        *self.held.lock().unwrap() = on;
        self.let_go.notify_all();
    }

    fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }

    fn ends(&self) -> usize {
        self.ends.load(Ordering::SeqCst)
    }
}

/// The computer and the side whose browser a page is in, its address, and whether it shows.
type Page = (Option<(Computer, Side)>, String, bool);

struct Case {
    f: Fx,
    _h: Arc<TermHandle>,
    slot: Slot,
    door: Arc<Door>,
}

impl Case {
    fn new() -> Self {
        Self::with(None)
    }

    fn with(folders: Option<Folders>) -> Self {
        let (f, _h, _) = live(Opts::default());
        let slot = with_fake(&f);
        let door = Arc::<Door>::default();
        let times = Times {
            keep: Duration::from_millis(50),
            ..Times::default()
        };
        f.ctl
            .borrow_mut()
            .turn_remote_browsers_on(door.opener(), folders, times);
        Self { f, _h, slot, door }
    }

    fn list(&self, all: &[Machine]) {
        self.f
            .ctl
            .borrow_mut()
            .on_msg(UiMsg::Machines(all.to_vec()));
    }

    /// A remote tab on the computer, in front.
    fn tab(&self, id: &str) -> String {
        let mut c = self.f.ctl.borrow_mut();
        let tab = c.open_remote(id, FOLDER, None, true);
        c.refresh();
        tab
    }

    fn open(&self, tab: &str, url: &str) -> Receiver<Result<Value, flare_ctl::CtlError>> {
        ask(&self.f, open_op(tab, url), Duration::from_secs(20))
    }

    fn front(&self, tab: &str) {
        let mut c = self.f.ctl.borrow_mut();
        c.model_mut().pick(tab);
        c.refresh();
    }

    /// The tab's page in the browser.
    fn page(&self, tab: &str) -> Option<Page> {
        let v = self
            .slot
            .borrow()
            .as_ref()?
            .view(&flare_web::Slot::panel(tab))?;
        Some((v.remote, v.url, v.visible))
    }

    fn wait_page(&self, tab: &str) {
        self.f
            .pump_until("the page", |_| self.page(tab).is_some_and(|p| p.2));
    }

    fn note(&self) -> String {
        self.f.h.comp.get_panel_note().into()
    }

    /// No page was ever opened in the person's own browser.
    fn never_own(&self) -> bool {
        self.slot
            .borrow()
            .as_ref()
            .is_none_or(|b| b.calls().iter().all(|c| !matches!(c, Call::Open { .. })))
    }
}

#[test]
fn with_the_switch_off_a_remote_tab_keeps_the_persons_browser() {
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    assert!(!f.ctl.borrow().web.remote_on());
    let store = Arc::new(PanelStore::new(f.dir.path().join("p.json"), Duration::ZERO));
    f.ctl.borrow_mut().set_panel_store(Arc::clone(&store));
    let studio = machine("studio", "KeyA");
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Machines(vec![studio.clone()]));
    let tab = f.ctl.borrow_mut().open_remote("studio", FOLDER, None, true);
    let _rx = ask(&f, open_op(&tab, OWN), Duration::from_secs(5));
    f.h.advance(0);
    let view = fake(&slot).view(&flare_web::Slot::panel(&tab)).unwrap();
    assert_eq!((view.remote, view.url.as_str()), (None, OWN));
    // The file is written as it always was, and a removed computer changes nothing of the page.
    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![]));
    f.ctl.borrow_mut().refresh();
    store.flush();
    let raw = std::fs::read_to_string(f.dir.path().join("p.json")).unwrap();
    assert!(
        raw.contains(r#""version":1"#) && raw.contains(r#""kind":"web""#),
        "{raw}"
    );
    assert!(!raw.contains("computer"), "{raw}");
    assert!(f.ctl.borrow().panel_snap(&tab).is_some_and(|s| s.open));
}

#[test]
fn a_remote_tabs_page_is_its_computers_and_waits_for_ssh() {
    let c = Case::new();
    let (studio, office) = (machine("studio", "KeyA"), machine("office", "KeyB"));
    c.list(&[studio.clone(), office.clone()]);
    c.door.hold(true);
    let a = c.tab("studio");
    let rx = c.open(&a, OWN);
    c.f.pump_until("ssh starts", |_| c.door.starts() == 1);
    assert!(c.page(&a).is_none(), "no page before its ssh is up");
    assert!(c.f.h.comp.get_panel_web_loading());
    assert_eq!(c.note(), "");
    c.door.hold(false);
    c.wait_page(&a);
    let host = |m: &Machine| Some((name_of(m), Side::Host));
    assert_eq!(c.page(&a), Some((host(&studio), OWN.into(), true)));
    finish(&fake(&c.slot), &a, OWN, true);
    c.f.pump();
    assert_eq!(rx.try_recv().unwrap().unwrap()["url"], OWN, "not rewritten");

    // A second tab of it uses the same browser and ssh; another computer has its own.
    let b = c.tab("studio");
    let _rb = c.open(&b, OWN);
    c.wait_page(&b);
    let o = c.tab("office");
    let _ro = c.open(&o, OWN);
    c.wait_page(&o);
    assert_eq!(c.page(&b).unwrap().0, c.page(&a).unwrap().0);
    assert_eq!(c.page(&o).unwrap().0, host(&office));
    assert_eq!(c.door.starts(), 2, "one ssh for each computer");

    // A public page is the computer's other browser, and needs no ssh. The address bar goes the same way.
    let p = c.tab("studio");
    let _rp = c.open(&p, PUBLIC);
    c.wait_page(&p);
    assert_eq!(
        c.page(&p).unwrap().0,
        Some((name_of(&studio), Side::Public))
    );
    c.f.ctl.borrow_mut().web_submit(&"localhost:3000/a".into());
    c.f.pump_until("the address", |_| {
        fake(&c.slot)
            .calls()
            .iter()
            .any(|x| matches!(x, Call::Navigate(t, u) if *t == p && u == "http://localhost:3000/a"))
    });
    assert!(c.never_own());
    // A tab of this computer is the person's own browser's, at the same address.
    let local = c.f.ctl.borrow().model().state.tabs[0].id.clone();
    c.front(&local);
    let _rl = c.open(&local, OWN);
    c.wait_page(&local);
    assert_eq!(c.page(&local).unwrap().0, None);
}

#[test]
fn a_failed_ssh_is_said_in_its_own_words_and_reload_tries_again() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    *c.door.fails.lock().unwrap() = Some("the tunnel did not open: no route".into());
    let a = c.tab("studio");
    let rx = c.open(&a, OWN);
    c.f.pump_until("the words", |_| !c.note().is_empty());
    assert_eq!(
        c.note(),
        "The page could not be shown: the tunnel did not open: no route"
    );
    assert!(!c.f.h.comp.get_panel_web_loading());
    let e = rx.try_recv().unwrap().unwrap_err();
    let said = "the page could not be shown: the tunnel did not open: no route";
    assert_eq!(e.message, said);
    // A later call is told the same: the web view is not at fault.
    let look = agent_op(&a, AgentOp::Look { picture: false });
    let rx = ask(&c.f, look, Duration::from_secs(5));
    c.f.pump();
    assert_eq!(rx.try_recv().unwrap().unwrap_err().message, said);
    assert!(c.page(&a).is_none());
    *c.door.fails.lock().unwrap() = None;
    c.f.ctl.borrow_mut().web_nav(Nav::Reload);
    c.wait_page(&a);
    assert_eq!(c.note(), "");
    assert!(c.never_own());
}

/// The ssh takes its time: the panel says at once where it goes, also over a page that is there.
#[test]
fn a_page_that_is_there_shows_that_the_next_one_waits_for_ssh() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    let a = c.tab("studio");
    let _rx = c.open(&a, PUBLIC);
    c.wait_page(&a);
    finish(&fake(&c.slot), &a, PUBLIC, true);
    c.f.pump();
    assert!(!c.f.h.comp.get_panel_web_loading());
    c.door.hold(true);
    c.f.ctl.borrow_mut().open_web_link(&a, OWN);
    assert!(c.f.h.comp.get_panel_web_loading());
    assert_eq!(c.f.h.comp.get_panel_web_url().as_str(), OWN);
    c.door.hold(false);
    c.f.pump_until("the page", |_| {
        let calls = fake(&c.slot).calls();
        calls
            .iter()
            .any(|x| matches!(x, Call::Navigate(t, u) if *t == a && u == OWN))
    });
}

/// An app's view that is on the screen must not stay over a page that waits, or over the line that says why there is none.
#[test]
fn an_app_on_a_remote_tab_leaves_the_screen_when_a_page_is_asked_for() {
    for gone in [false, true] {
        let c = Case::new();
        c.list(&[machine("studio", "KeyA")]);
        let a = c.tab("studio");
        let (spec, _root) = app_in(&c.f, 1);
        let _app = ask(
            &c.f,
            app_op(&a, &spec, "Chart", false),
            Duration::from_secs(5),
        );
        finish(&fake(&c.slot), &a, &spec.url, true);
        c.f.pump_until("the app", |_| c.page(&a).is_some_and(|p| p.2));
        if gone {
            c.list(&[]);
            assert!(c.page(&a).is_some(), "the app is Flare's own");
        }
        c.door.hold(true);
        let _rx = c.open(&a, OWN);
        c.f.pump();
        assert!(c.page(&a).is_none(), "gone: {gone}");
        c.door.hold(false);
        if gone {
            assert!(c.note().contains("not in Settings"), "{}", c.note());
            assert_eq!(c.door.starts(), 0);
        } else {
            c.wait_page(&a);
            assert_eq!(c.page(&a).unwrap().1, OWN);
        }
        assert!(c.never_own());
    }
}

#[test]
fn a_tab_or_a_panel_closed_while_ssh_starts_opens_nothing() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    for whole_tab in [true, false] {
        let (starts, ends) = (c.door.starts(), c.door.ends());
        c.door.hold(true);
        let a = c.tab("studio");
        let _rx = c.open(&a, OWN);
        c.f.pump_until("ssh starts", |_| c.door.starts() > starts);
        if whole_tab {
            c.f.ctl.borrow_mut().request_close(&a);
        } else {
            c.f.ctl.borrow_mut().panels.close(&a);
        }
        c.f.ctl.borrow_mut().refresh();
        c.door.hold(false);
        // The start had no page left: its ssh ends at once.
        c.f.pump_until("the ssh ended", |_| c.door.ends() == ends + 1);
        c.f.pump();
        assert!(c.page(&a).is_none());
        assert!(
            c.slot
                .borrow()
                .as_ref()
                .is_none_or(|b| b.calls().is_empty())
        );
    }
}

#[test]
fn the_page_asked_for_last_is_the_one_that_opens() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    c.door.hold(true);
    let a = c.tab("studio");
    let _r1 = c.open(&a, OWN);
    let _r2 = c.open(&a, "http://localhost:8080/");
    c.door.hold(false);
    c.wait_page(&a);
    c.f.h.advance(100);
    c.f.pump();
    assert_eq!(c.page(&a).unwrap().1, "http://localhost:8080/");

    // From a public page to the computer, stopped on the way: the page there stays.
    let b = c.tab("studio");
    let _r3 = c.open(&b, PUBLIC);
    c.wait_page(&b);
    finish(&fake(&c.slot), &b, PUBLIC, true);
    c.f.pump();
    // The ssh is up, so the answer is on its way at once: it must not count after the Stop.
    c.f.ctl.borrow_mut().web_submit(&"localhost:3000".into());
    c.f.ctl.borrow_mut().web_nav(Nav::Stop);
    c.f.h.advance(100);
    std::thread::sleep(Duration::from_millis(100));
    c.f.pump();
    assert!(!c.f.h.comp.get_panel_web_loading());
    assert_eq!(c.f.h.comp.get_panel_web_url().as_str(), PUBLIC);
    assert!(
        fake(&c.slot)
            .calls()
            .iter()
            .all(|x| !matches!(x, Call::Navigate(t, _) if *t == b))
    );
}

#[test]
fn a_page_whose_browser_died_comes_back_in_the_same_computers_browser() {
    let c = Case::new();
    let studio = machine("studio", "KeyA");
    c.list(std::slice::from_ref(&studio));
    let a = c.tab("studio");
    let _rx = c.open(&a, OWN);
    c.wait_page(&a);
    finish(&fake(&c.slot), &a, OWN, true);
    c.f.pump();
    fake(&c.slot).say(WebEvent::Gone {
        tab: a.clone(),
        why: flare_web::BROWSER_ENDED.into(),
    });
    c.f.pump_until("the page again", |_| {
        let calls = fake(&c.slot).calls();
        let opens = calls.iter();
        opens
            .filter(|x| matches!(x, Call::OpenRemote { .. }))
            .count()
            == 2
    });
    c.wait_page(&a);
    assert_eq!(c.page(&a).unwrap().0, Some((name_of(&studio), Side::Host)));
    assert!(c.never_own());
}

#[test]
fn a_page_waits_until_the_computers_are_read() {
    let c = Case::new();
    let studio = machine("studio", "KeyA");
    let a = c.tab("studio");
    let _rx = c.open(&a, PUBLIC);
    c.f.h.advance(50);
    assert!(c.page(&a).is_none());
    assert!(c.f.h.comp.get_panel_web_loading());
    c.list(std::slice::from_ref(&studio));
    c.wait_page(&a);
    assert_eq!(
        c.page(&a).unwrap().0,
        Some((name_of(&studio), Side::Public))
    );
    assert!(c.never_own());
}

/// A profile whose list holds `listed`, with both browser folders of each of `all` in it.
fn profile(listed: &[Machine], all: &[&Machine]) -> (tempfile::TempDir, Folders) {
    let dir = tempfile::tempdir().unwrap();
    let folders = Folders {
        web: vec![dir.path().join("WebView2")],
        machines: dir.path().join("machines.json"),
    };
    std::fs::write(&folders.machines, machines_json(listed)).unwrap();
    for f in all.iter().flat_map(|m| folders_of(&folders, m)) {
        std::fs::create_dir_all(f).unwrap();
    }
    (dir, folders)
}

fn folders_of(folders: &Folders, m: &Machine) -> Vec<std::path::PathBuf> {
    let c = name_of(m);
    [Side::Host, Side::Public]
        .map(|s| c.folder(&folders.web[0], s))
        .to_vec()
}

#[test]
fn a_removed_computer_loses_its_pages_its_ssh_and_its_folders() {
    let (studio, office) = (machine("studio", "KeyA"), machine("office", "KeyB"));
    let (_dir, folders) = profile(std::slice::from_ref(&office), &[&studio, &office]);
    let c = Case::with(Some(folders.clone()));
    c.list(&[studio.clone(), office.clone()]);
    let (a, hidden) = (c.tab("studio"), c.tab("studio"));
    for t in [&a, &hidden] {
        c.front(t);
        let _rx = c.open(t, OWN);
        c.wait_page(t);
    }
    // One panel is closed: it must not come back either.
    c.f.ctl.borrow_mut().panels.close(&hidden);
    c.front(&a);
    c.list(std::slice::from_ref(&office));
    assert!(c.page(&a).is_none());
    for t in [&a, &hidden] {
        assert!(c.f.ctl.borrow().panel_snap(t).is_none(), "closed for good");
    }
    c.f.pump_until("the folders go", |_| {
        folders_of(&folders, &studio).iter().all(|f| !f.exists())
    });
    assert!(folders_of(&folders, &office).iter().all(|f| f.exists()));
    c.f.pump_until("its ssh ended", |_| c.door.ends() == 1);
    // The tab is still there: a page asked for in it is a line, in no browser.
    let calls = c.slot.borrow().as_ref().unwrap().calls().len();
    let rx = c.open(&a, OWN);
    let e = rx.try_recv().unwrap().unwrap_err();
    assert_eq!(e.code, code::UNAVAILABLE);
    assert_eq!(
        e.message,
        "the page could not be shown: The studio is not in Settings > Machines any more"
    );
    assert!(
        c.note().ends_with("is not in Settings > Machines any more"),
        "{}",
        c.note()
    );
    assert_eq!(c.slot.borrow().as_ref().unwrap().calls().len(), calls);
    assert!(c.never_own());
}

#[test]
fn the_same_name_with_another_key_is_another_computer() {
    let (old, new) = (machine("studio", "KeyA"), machine("studio", "KeyB"));
    let (_dir, folders) = profile(std::slice::from_ref(&new), &[&old, &new]);
    let c = Case::with(Some(folders.clone()));
    c.list(std::slice::from_ref(&old));
    let a = c.tab("studio");
    let _rx = c.open(&a, OWN);
    c.wait_page(&a);
    // A new name or address is no other computer: its page stays.
    let mut moved = old.clone();
    moved.name = "Attic".into();
    moved.host = Some("box.example".into());
    c.list(&[moved]);
    assert_eq!(c.page(&a).unwrap().0, Some((name_of(&old), Side::Host)));
    c.list(std::slice::from_ref(&new));
    assert!(c.page(&a).is_none());
    assert!(c.f.ctl.borrow().panel_snap(&a).is_none());
    c.f.pump_until("the old sign-ins go", |_| {
        folders_of(&folders, &old).iter().all(|f| !f.exists())
    });
    assert!(folders_of(&folders, &new).iter().all(|f| f.exists()));
    let _rx = c.open(&a, OWN);
    c.wait_page(&a);
    assert_eq!(c.page(&a).unwrap().0, Some((name_of(&new), Side::Host)));
    assert!(c.never_own());
}

/// A list that came back empty because the file is broken removes no sign-in.
#[test]
fn a_broken_list_deletes_no_folder() {
    let studio = machine("studio", "KeyA");
    let (_dir, folders) = profile(&[], &[&studio]);
    std::fs::write(&folders.machines, "{").unwrap();
    let c = Case::with(Some(folders.clone()));
    c.list(std::slice::from_ref(&studio));
    c.list(&[]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(folders_of(&folders, &studio).iter().all(|f| f.exists()));
}

/// Windows: an open file stands in for the browser that still runs in the folder.
#[cfg(windows)]
#[test]
fn a_computer_added_again_waits_until_its_old_folders_are_gone() {
    let studio = machine("studio", "KeyA");
    let (_dir, folders) = profile(&[], &[&studio]);
    let cookies = folders_of(&folders, &studio)[0].join("Cookies");
    std::fs::write(&cookies, b"x").unwrap();
    let held = std::fs::File::open(&cookies).unwrap();
    let c = Case::with(Some(folders.clone()));
    c.list(std::slice::from_ref(&studio));
    let a = c.tab("studio");
    c.list(&[]);
    c.f.pump_until("the other folder goes", |_| {
        !folders_of(&folders, &studio)[1].exists()
    });
    c.list(std::slice::from_ref(&studio));
    let _rx = c.open(&a, PUBLIC);
    assert!(
        c.note().contains("still deletes the old pages"),
        "{}",
        c.note()
    );
    assert!(c.page(&a).is_none());
    drop(held);
    c.f.pump_until("the page", |f| {
        f.ctl.borrow_mut().web_nav(Nav::Reload);
        c.page(&a).is_some()
    });
    assert!(!cookies.exists());
}

/// Saves the panels of a run, and gives them to the tabs of the next one: `(computer, its page)` in the strip's order,
/// all in one folder; None is a tab of this computer.
fn next_run(
    file: &std::path::Path,
    tabs: &[Option<&str>],
    read: &[Machine],
) -> (Case, Vec<String>) {
    let c = Case::new();
    let ids: Vec<String> = tabs
        .iter()
        .map(|t| match t {
            Some(id) => c.tab(id),
            None => {
                let mut ctl = c.f.ctl.borrow_mut();
                ctl.model_mut().open_tab(FOLDER);
                ctl.refresh();
                ctl.front_id().unwrap()
            }
        })
        .collect();
    {
        let mut ctl = c.f.ctl.borrow_mut();
        ctl.set_panel_store(Arc::new(PanelStore::new(file, Duration::ZERO)));
        ctl.restore_panels();
    }
    // The computers are read later than the tabs come back, and a save in between keeps what was read.
    c.f.ctl.borrow_mut().refresh();
    c.f.ctl.borrow_mut().panels.flush();
    if !read.is_empty() {
        c.list(read);
    }
    (c, ids)
}

#[test]
fn a_local_and_a_remote_tab_with_one_folder_keep_their_own_pages_over_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("panels.json");
    let (studio, office) = (machine("studio", "KeyA"), machine("office", "KeyB"));
    let all = [studio.clone(), office.clone()];
    let order = [Some("studio"), None, Some("office")];
    let (c, ids) = next_run(&file, &order, &all);
    for (tab, port) in ids.iter().zip([1, 2, 3]) {
        c.front(tab);
        let _rx = c.open(tab, &format!("http://localhost:{port}/"));
        c.wait_page(tab);
    }
    c.f.ctl.borrow_mut().panels.flush();

    // In another order, as after tabs were moved in the strip by hand in the file: each takes only its own.
    let want = [
        (Some(&studio), "http://localhost:1/"),
        (None, "http://localhost:2/"),
        (Some(&office), "http://localhost:3/"),
    ];
    let (c, ids) = next_run(&file, &order, &all);
    for (tab, (m, url)) in ids.iter().zip(want) {
        c.front(tab);
        c.wait_page(tab);
        let who = m.map(|m| (name_of(m), Side::Host));
        assert_eq!(c.page(tab), Some((who, url.into(), true)));
    }
    c.f.ctl.borrow_mut().panels.flush();

    // The remote tab is gone: the local one still takes its own page and not the computer's.
    let (c, ids) = next_run(&file, &[None], &all);
    c.front(&ids[0]);
    c.wait_page(&ids[0]);
    assert_eq!(c.page(&ids[0]).unwrap().1, "http://localhost:2/");
}

#[test]
fn a_saved_page_of_a_computer_that_changed_or_went_is_not_opened() {
    let (studio, other) = (machine("studio", "KeyA"), machine("studio", "KeyB"));
    for now in [vec![other], vec![machine("office", "KeyB")]] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("panels.json");
        let (c, ids) = next_run(&file, &[Some("studio")], std::slice::from_ref(&studio));
        let _rx = c.open(&ids[0], PUBLIC);
        c.wait_page(&ids[0]);
        c.f.ctl.borrow_mut().panels.flush();

        let (c, ids) = next_run(&file, &[Some("studio")], &[]);
        assert!(c.page(&ids[0]).is_none(), "nobody knows the computer yet");
        assert!(c.f.ctl.borrow().panel_snap(&ids[0]).is_some());
        c.list(&now);
        c.f.h.advance(50);
        assert!(c.f.ctl.borrow().panel_snap(&ids[0]).is_none());
        assert!(c.slot.borrow().is_none(), "no browser was ever made");
    }
}

/// A list that is broken, blank or not there says of nobody that they were removed: the page is kept for a better one.
#[test]
fn a_saved_page_is_kept_when_the_list_cannot_be_read() {
    let (studio, office) = (machine("studio", "KeyA"), machine("office", "KeyB"));
    let good = machines_json(&[studio.clone(), office.clone()]);
    let half = good.replace(r#""id":"studio""#, r#""id":7"#);
    let half = half.replace(r#""id": "studio""#, r#""id": 7"#);
    assert_ne!(half, good);
    for broken in [None, Some(""), Some("{"), Some(half.as_str())] {
        let dir = tempfile::tempdir().unwrap();
        let (file, list) = (
            dir.path().join("panels.json"),
            dir.path().join("machines.json"),
        );
        let both = [Some("studio"), Some("office")];
        let (c, ids) = next_run(&file, &both, &[studio.clone(), office.clone()]);
        for id in &ids {
            c.front(id);
            let _rx = c.open(id, PUBLIC);
            c.wait_page(id);
        }
        c.f.ctl.borrow_mut().panels.flush();

        if let Some(text) = broken {
            std::fs::write(&list, text).unwrap();
        }
        let (c, ids) = next_run(&file, &both, &[]);
        c.f.ctl.borrow_mut().on_msg(machines_at_start(&list));
        c.front(&ids[0]);
        assert!(c.note().contains("could not be read"), "{}", c.note());
        assert!(!c.f.h.comp.get_panel_web_loading());
        assert!(c.page(&ids[0]).is_none());
        if broken == Some(half.as_str()) {
            c.front(&ids[1]);
            c.wait_page(&ids[1]);
        }
        assert!(c.never_own());
        c.f.ctl.borrow_mut().refresh();
        c.f.ctl.borrow_mut().panels.flush();

        std::fs::write(&list, &good).unwrap();
        let (c, ids) = next_run(&file, &both, &[]);
        c.f.ctl.borrow_mut().on_msg(machines_at_start(&list));
        for (id, m) in ids.iter().zip([&studio, &office]) {
            c.front(id);
            c.wait_page(id);
            assert_eq!(c.page(id).unwrap().0, Some((name_of(m), Side::Public)));
        }
    }
}

#[test]
fn an_older_files_tunnel_page_is_not_brought_back_on_a_remote_tab() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("panels.json");
    let studio = machine("studio", "KeyA");
    let old = |url: &str| {
        let raw = format!(
            r#"{{"version":1,"tabs":[{{"cwd":"{FOLDER}","panel":{{"kind":"web","target":"{url}","open":true}}}}]}}"#
        );
        std::fs::write(&file, raw).unwrap();
    };
    old("http://127.0.0.1:50123/");
    let (c, ids) = next_run(&file, &[Some("studio")], std::slice::from_ref(&studio));
    assert!(c.f.ctl.borrow().panel_snap(&ids[0]).is_none());
    // The same page of a local tab is its own, and a public page of a remote tab opens in the computer's browser.
    old("http://127.0.0.1:50123/");
    let (c, ids) = next_run(&file, &[None], std::slice::from_ref(&studio));
    c.wait_page(&ids[0]);
    assert_eq!(c.page(&ids[0]).unwrap().0, None);
    old(PUBLIC);
    let (c, ids) = next_run(&file, &[Some("studio")], std::slice::from_ref(&studio));
    c.wait_page(&ids[0]);
    assert_eq!(
        c.page(&ids[0]).unwrap().0,
        Some((name_of(&studio), Side::Public))
    );
}

/// A file from a run with the switch on, read by one with it off: the computer's page does not come back in the person's
/// own browser.
#[test]
fn with_the_switch_off_a_computers_saved_page_stays_closed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("panels.json");
    let studio = machine("studio", "KeyA");
    let (c, ids) = next_run(&file, &[Some("studio")], std::slice::from_ref(&studio));
    let _rx = c.open(&ids[0], OWN);
    c.wait_page(&ids[0]);
    c.f.ctl.borrow_mut().panels.flush();
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let mut ctl = f.ctl.borrow_mut();
    let tab = ctl.open_remote("studio", FOLDER, None, true);
    ctl.set_panel_store(Arc::new(PanelStore::new(&file, Duration::ZERO)));
    ctl.restore_panels();
    ctl.on_msg(UiMsg::Machines(vec![studio]));
    assert!(ctl.panel_snap(&tab).is_none());
    assert!(slot.borrow().is_none());
}

#[test]
fn nothing_of_a_remote_tab_goes_to_the_persons_browser_by_itself() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    let a = c.tab("studio");
    let urls = || c.f.log.borrow().urls.clone();
    // A link that goes to the panel: its ssh fails, and the words are in the panel.
    *c.door.fails.lock().unwrap() = Some("no route".into());
    c.f.ctl.borrow_mut().open_web_link(&a, OWN);
    c.f.pump_until("the words", |_| c.note().contains("no route"));
    assert!(urls().is_empty(), "{:?}", urls());
    *c.door.fails.lock().unwrap() = None;
    c.f.ctl.borrow_mut().open_web_link(&a, OWN);
    c.wait_page(&a);
    // A pop-up is up: one short line.
    fake(&c.slot).open_popup(&a, "https://pop.example");
    c.f.pump();
    c.f.ctl.borrow_mut().open_web_link(&a, PUBLIC);
    assert_eq!(c.f.h.comp.get_panel_sub(), crate::web_ctl::POPUP_FIRST);
    assert!(urls().is_empty(), "{:?}", urls());
    fake(&c.slot).say(WebEvent::Popups {
        tab: a.clone(),
        sites: vec![],
    });
    c.f.pump();
    // "Open in browser" is not offered for a page that only the computer has, and is for a public one.
    c.f.ctl.borrow_mut().refresh();
    assert_eq!(c.f.h.comp.get_panel_open_in(), "");
    c.f.ctl.borrow_mut().panel_open_in();
    assert!(urls().is_empty());
    let _rx = c.open(&a, PUBLIC);
    assert_eq!(c.f.h.comp.get_panel_open_in(), "Open in browser");
    // No plugin's login is filled in there.
    let e = c.f.ctl.borrow_mut().ctl_fill_page(&a).unwrap_err();
    assert_eq!(e.code, code::FORBIDDEN);
    assert!(c.never_own());
}

/// Nobody is signed in to the computer's own page in the person's browser, which would look for it on this computer.
#[test]
fn a_link_to_the_computers_own_sign_in_page_opens_in_the_panel() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    let a = c.tab("studio");
    let urls = || c.f.log.borrow().urls.clone();
    for own in [
        "http://localhost:3000/login",
        "http://auth.localhost:3000/",
        "http://127.0.0.1:3000/oauth/start",
    ] {
        c.f.ctl.borrow_mut().open_web_link(&a, own);
        c.f.pump_until("the page", |_| {
            let calls = fake_calls(&c.slot);
            calls.iter().any(|x| match x {
                Call::OpenRemote { url, .. } | Call::Navigate(_, url) => url == own,
                _ => false,
            })
        });
        assert!(urls().is_empty(), "{:?}", urls());
    }
    // One that the panel refuses is a line, not a page of this computer that gets the login.
    c.f.ctl
        .borrow_mut()
        .open_web_link(&a, "http://me:pw@localhost:3000/");
    assert!(urls().is_empty(), "{:?}", urls());
    assert_eq!(c.f.h.comp.get_panel_sub(), "Cannot open that address here");
    // A public site's sign-in is the person's own browser's still, and so is this one with the switch off.
    let public = "https://site.example/login?redirect_uri=http://localhost:3000/";
    c.f.ctl.borrow_mut().open_web_link(&a, public);
    assert_eq!(urls(), [public]);
    assert!(c.never_own());
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let mut ctl = f.ctl.borrow_mut();
    ctl.on_msg(UiMsg::Machines(vec![machine("studio", "KeyA")]));
    let tab = ctl.open_remote("studio", FOLDER, None, true);
    ctl.open_web_link(&tab, "http://localhost:3000/login");
    assert_eq!(f.log.borrow().urls, ["http://localhost:3000/login"]);
    assert!(slot.borrow().is_none());
}

fn fake_calls(slot: &Slot) -> Vec<Call> {
    slot.borrow()
        .as_ref()
        .map(|b| b.calls())
        .unwrap_or_default()
}

#[test]
fn the_agents_navigate_of_a_remote_tab_behind_is_the_computers_too() {
    let c = Case::new();
    let studio = machine("studio", "KeyA");
    c.list(std::slice::from_ref(&studio));
    let local = c.f.ctl.borrow().model().state.tabs[0].id.clone();
    let a = c.tab("studio");
    c.front(&local);
    let _rx = c.open(&a, PUBLIC);
    c.f.pump_until("the page", |_| c.page(&a).is_some());
    let to = CtlOp::BrowserNavigate {
        agent: true,
        tab: a.clone(),
        to: NavTo::Url(OWN.into()),
    };
    let _rn = ask(&c.f, to, Duration::from_secs(20));
    c.f.pump_until("sent on", |_| {
        fake(&c.slot)
            .calls()
            .iter()
            .any(|x| matches!(x, Call::Navigate(t, u) if *t == a && u == OWN))
    });
    assert!(!c.page(&a).unwrap().2, "its tab is behind");
    c.front(&a);
    c.wait_page(&a);
    assert!(c.never_own());
}

#[test]
fn flares_end_ends_every_ssh() {
    let c = Case::new();
    c.list(&[machine("studio", "KeyA")]);
    let a = c.tab("studio");
    let _rx = c.open(&a, OWN);
    c.wait_page(&a);
    c.f.ctl.borrow_mut().web.close_all();
    assert_eq!(c.door.ends(), 1);
}
