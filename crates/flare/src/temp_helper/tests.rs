//! The helper's states, offer, sheet and runs against a fake `HelperOs` (no UAC prompt, no download, no service).

use std::sync::Mutex;

use super::*;

/// A fake PC: what it answers, and what was asked of it.
#[derive(Default)]
struct Fake {
    supported: bool,
    record: Option<Record>,
    pawnio_current: bool,
    reach: Option<Reach>,
    download_ok: bool,
    answer: Option<Ran>,
    runs: Mutex<Vec<String>>,
    downloads: Mutex<u32>,
}

impl HelperOs for Fake {
    fn supported(&self) -> bool {
        self.supported
    }
    fn record(&self) -> Option<Record> {
        self.record
    }
    fn pawnio_current(&self) -> bool {
        self.pawnio_current
    }
    fn reach(&self) -> Reach {
        self.reach.unwrap_or(Reach::Absent)
    }
    fn download_pawnio(&self, _to: &Path) -> Result<(), String> {
        *self.downloads.lock().unwrap() += 1;
        if self.download_ok {
            Ok(())
        } else {
            Err("offline".into())
        }
    }
    fn run_helper(&self, args: &str) -> Ran {
        self.runs.lock().unwrap().push(args.to_string());
        self.answer.clone().unwrap_or(Ran::Exit(0))
    }
    fn scratch(&self) -> PathBuf {
        PathBuf::from("C:\\Users\\me\\AppData\\Local\\Temp\\flare-PawnIO_setup-1-2.exe")
    }
}

fn rec(installed_pawnio: bool) -> Record {
    Record {
        version: 100,
        installed_pawnio,
        restart_pending: false,
    }
}

fn frame(status: Status) -> Option<Reach> {
    Some(Reach::Frame {
        status,
        version: 100,
    })
}

fn facts(record: Option<Record>, reach: Option<Reach>) -> Facts {
    Facts {
        supported: true,
        record,
        reach,
        pawnio_current: true,
    }
}

/// Rule 1484: an Intel or older AMD PC never sees the helper.
#[test]
fn an_unsupported_pc_sees_nothing() {
    let f = Facts::read(&Fake::default());
    assert_eq!(f, Facts::default());
    assert_eq!(row(&f, None, None), None);
    assert_eq!(offer(&f, None, false), None);
}

/// The popover offers the helper only while it is not installed and no source reads CPU temp.
#[test]
fn the_popover_offers_the_helper_only_while_nothing_reads() {
    let none = facts(None, Some(Reach::Absent));
    assert_eq!(
        offer(&none, None, false),
        Some(Offer {
            line: "CPU temperature needs a helper.",
            button: true
        })
    );
    assert_eq!(
        offer(&none, None, true),
        None,
        "LHM or HWiNFO reads: Settings is the way in"
    );
    assert_eq!(
        offer(&facts(Some(rec(false)), frame(Status::Ok)), None, false),
        None,
        "installed"
    );
    assert_eq!(
        offer(&none, Some(Job::Installing), false),
        Some(Offer {
            line: OFFER_BUSY,
            button: false
        }),
        "no second button while it installs"
    );
}

/// Each state of the Settings row.
#[test]
fn the_settings_row_follows_the_state() {
    let r = |f: &Facts, job, note| row(f, job, note).unwrap();
    let not = r(&facts(None, Some(Reach::Absent)), None, None);
    assert_eq!(not.sub, "Reads the CPU's own sensor. Not installed.");
    assert_eq!(not.button, Some((INSTALL, "Install")));
    let ok = r(&facts(Some(rec(false)), frame(Status::Ok)), None, None);
    assert_eq!(ok.sub, "Installed 1.0. Reads the CPU's own sensor.");
    assert_eq!(ok.button, Some((REMOVE, "Remove")));
    assert!(!ok.warn);
    let restart = Record {
        restart_pending: true,
        ..rec(true)
    };
    assert_eq!(
        r(&facts(Some(restart), frame(Status::NoDriver)), None, None).sub,
        "Restart Windows to finish."
    );
    let gone = r(
        &Facts {
            pawnio_current: false,
            ..facts(Some(rec(false)), frame(Status::NoDriver))
        },
        None,
        None,
    );
    assert!(gone.sub.contains("PawnIO is missing"));
    assert_eq!(
        gone.button,
        Some((INSTALL, "Install")),
        "another app removed PawnIO: Install again"
    );
    // PawnIO is installed but its driver did not start: Install would do nothing, so it is not offered.
    let not_running = r(
        &facts(Some(rec(false)), frame(Status::NoDriver)),
        None,
        None,
    );
    assert!(not_running.sub.contains("driver is not running") && not_running.warn);
    assert_eq!(not_running.button, Some((REMOVE, "Remove")));
    let blocked = r(
        &facts(Some(rec(false)), frame(Status::DriverRefused)),
        None,
        None,
    );
    assert!(blocked.sub.contains("refused") && blocked.warn);
    let old = r(
        &facts(
            Some(rec(false)),
            Some(Reach::Frame {
                status: Status::Ok,
                version: 99,
            }),
        ),
        None,
        None,
    );
    assert_eq!(old.button, Some((UPDATE, "Update helper")));
    assert!(old.sub.contains("Needs an update"));
    let stopped = r(&facts(Some(rec(false)), Some(Reach::Absent)), None, None);
    assert_eq!(stopped.sub, "Installed 1.0, not running.");
    let squat = r(&facts(Some(rec(false)), Some(Reach::NotHelper)), None, None);
    assert_eq!(
        squat.sub, "Installed 1.0, not running.",
        "a pipe that is not SYSTEM's counts as none"
    );
    let busy = r(&facts(None, None), Some(Job::Installing), None);
    assert_eq!(busy.button, None);
    let failed = r(&facts(None, None), None, Some(NO_PAWNIO));
    assert_eq!(failed.sub, NO_PAWNIO);
    assert!(failed.warn);
}

/// Max's decision 2026-12-05: the sheet says plainly that FACEIT blocks PawnIO and how to undo it.
#[test]
fn the_sheet_names_faceit_and_how_to_undo_it() {
    let fresh = Facts {
        pawnio_current: false,
        ..facts(None, None)
    };
    let s = sheet(Ask::Install, &fresh);
    assert_eq!(s.title, "Install the CPU temperature helper?");
    assert!(s.body.contains("namazso") && s.body.contains("signed by Microsoft"));
    assert!(s.body.contains("downloads PawnIO 2.2.0"));
    assert!(s.body.contains("admin rights once"));
    assert!(
        s.faceit
            .contains("FACEIT's anti-cheat blocks the PawnIO driver")
    );
    assert!(s.faceit.contains("Also remove PawnIO"));
    assert_eq!(s.primary, "Install");
    // Max's PC: PawnIO 2.2.0 is already there (another app's). The sheet says Flare does not install it, and that
    // removing it is done in Windows' Apps list.
    let mine = sheet(Ask::Install, &facts(None, None));
    assert!(mine.body.contains("already on this PC"));
    assert!(mine.faceit.contains("Windows Settings > Apps"));
    // Remove: the box only when Flare installed PawnIO, off by default.
    let remove = sheet(Ask::Remove { tick: false }, &facts(Some(rec(true)), None));
    assert!(remove.tick_shown && !remove.ticked);
    assert!(
        remove
            .faceit
            .contains("FACEIT can start again (a restart may be needed)")
    );
    let theirs = sheet(Ask::Remove { tick: true }, &facts(Some(rec(false)), None));
    assert!(
        !theirs.tick_shown && !theirs.ticked,
        "never ticks someone else's PawnIO"
    );
    assert!(theirs.faceit.contains("Flare did not install it"));
    for s in [s, mine, remove, theirs] {
        for t in [&s.title, &s.body, &s.faceit] {
            assert!(!t.contains('\u{2014}'), "no em-dash: {t}");
        }
    }
}

#[test]
fn a_finished_run_leaves_its_note() {
    assert_eq!(note_after(Job::Installing, &Ran::Exit(0)), None);
    assert_eq!(
        note_after(Job::Installing, &Ran::Declined),
        None,
        "a no at the UAC prompt says nothing"
    );
    assert_eq!(
        note_after(Job::Installing, &Ran::Exit(3010)).as_deref(),
        Some("Restart Windows to finish.")
    );
    assert_eq!(
        note_after(Job::Installing, &Ran::Exit(93)).as_deref(),
        Some(NO_PAWNIO),
        "the hash"
    );
    assert_eq!(
        note_after(Job::Installing, &Ran::Exit(103)).as_deref(),
        Some("The helper could not create the service.")
    );
    assert_eq!(
        note_after(Job::Removing, &Ran::Exit(104)).as_deref(),
        Some("The helper could not remove the files.")
    );
    assert_eq!(
        note_after(Job::Installing, &Ran::Exit(94)).as_deref(),
        Some("The helper found a newer helper already installed; nothing was changed.")
    );
}

/// Max's PC: PawnIO 2.2.0 present. Nothing is downloaded, and the helper is run with `--install` alone.
#[test]
fn install_on_a_pc_with_pawnio_downloads_nothing() {
    let os = Fake {
        supported: true,
        pawnio_current: true,
        ..Fake::default()
    };
    assert_eq!(install_run(&os), Ran::Exit(0));
    assert_eq!(*os.downloads.lock().unwrap(), 0);
    assert_eq!(*os.runs.lock().unwrap(), vec!["--install"]);
}

#[test]
fn install_without_pawnio_downloads_and_hands_the_file_over() {
    let os = Fake {
        supported: true,
        download_ok: true,
        ..Fake::default()
    };
    assert_eq!(install_run(&os), Ran::Exit(0));
    assert_eq!(*os.downloads.lock().unwrap(), 1);
    assert_eq!(
        *os.runs.lock().unwrap(),
        vec![
            "--install --pawnio \"C:\\Users\\me\\AppData\\Local\\Temp\\flare-PawnIO_setup-1-2.exe\""
        ]
    );
    // A failed download runs nothing.
    let os = Fake {
        supported: true,
        ..Fake::default()
    };
    assert_eq!(install_run(&os), Ran::Exit(exit::NO_PAWNIO_FILE));
    assert!(os.runs.lock().unwrap().is_empty());
    assert_eq!(
        note_after(Job::Installing, &install_run(&os)).as_deref(),
        Some(NO_PAWNIO)
    );
}

/// Rule 1483: `--remove-pawnio` is passed only when Flare installed PawnIO and the box is ticked.
#[test]
fn remove_passes_the_pawnio_flag_only_when_ticked_on_flares_pawnio() {
    let (tx, rx) = std::sync::mpsc::channel::<TempMsg>();
    let tx = Mutex::new(tx);
    let post: Arc<dyn Fn(TempMsg) + Send + Sync> = Arc::new(move |m| {
        let _ = tx.lock().unwrap().send(m);
    });
    for (installed_pawnio, tick, want) in [
        (true, false, "--uninstall"),
        (true, true, "--uninstall --remove-pawnio"),
        (false, true, "--uninstall"),
    ] {
        let os = Arc::new(Fake {
            supported: true,
            record: Some(rec(installed_pawnio)),
            ..Fake::default()
        });
        let mut t = TempHelper::new(os.clone(), Arc::clone(&post));
        t.facts = facts(Some(rec(installed_pawnio)), frame(Status::Ok));
        t.ask_for(REMOVE);
        assert_eq!(t.ask, Some(Ask::Remove { tick: false }), "off by default");
        if tick {
            t.toggle_tick();
        }
        t.confirm();
        assert_eq!(t.job, Some(Job::Removing));
        // A look posted by an earlier round's settle may come first: the run's end is waited for.
        let m = loop {
            let m = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(); // sync-ok: a test waits for its worker
            if !matches!(m, TempMsg::Facts(_)) {
                break m;
            }
        };
        assert!(matches!(m, TempMsg::Done(Job::Removing, Ran::Exit(0))));
        assert_eq!(*os.runs.lock().unwrap(), vec![want]);
        t.done(Job::Removing, &Ran::Exit(0));
        assert_eq!(t.job, None);
    }
}

#[test]
fn the_sheet_opens_for_each_button_and_cancel_closes_it() {
    let post: Arc<dyn Fn(TempMsg) + Send + Sync> = Arc::new(|_| {});
    let mut t = TempHelper::new(Arc::new(NoHelperOs), post);
    t.ask_for(INSTALL);
    assert_eq!(t.ask, None, "an unsupported PC opens nothing");
    t.facts = facts(None, Some(Reach::Absent));
    t.ask_for(INSTALL);
    assert_eq!(t.ask, Some(Ask::Install));
    t.cancel();
    assert_eq!(t.ask, None);
    t.ask_for(UPDATE);
    assert_eq!(t.ask, Some(Ask::Install), "Update runs the install again");
    t.job = Some(Job::Installing);
    t.ask = None;
    t.ask_for(REMOVE);
    assert_eq!(t.ask, None, "nothing while a run is in progress");
}
