//! The CPU temperature helper's UI (rule 1485), headless at 100 and 150 percent: the sheet before the UAC prompt (the
//! FACEIT paragraph, the "Also remove PawnIO" box only on Flare's own PawnIO, Cancel and the primary button, Escape and
//! Return) and the Settings > Agents row in each state, its button posted to the window. Nothing is installed, no
//! pipe is read and no UAC prompt can open: the helper's OS calls are `NoHelperOs` and the facts are set by hand.
//!
//! `FLARE_TEMPHELPER_SHOTS=<folder>` saves the screenshots (the sheet and the row states).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use flare_settings::kv::PrefStore;
use flare_settings::look::LookStore;
use flare_settings::page::ThemeColours;
use flare_settings::verb::{FakeDiag, FakeVerb, VerbState};
use flare_temp_helper::frame::Status;
use flare_temp_helper::install_plan::Record;
use slint::{ComponentHandle, Model};

use crate::appctl::{Post, UiMsg};
use crate::settings_ctl::{SettingsCtl, SettingsDeps};
use crate::temp_helper::{Ask, Facts, Job, NoHelperOs, Reach, TempHelper, TempMsg, sheet};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{AppWindow, SetRow, SettingsBridge, TempHelperSheetPreview, TempSheetLook};

fn look_of(s: &crate::temp_helper::SheetLook) -> TempSheetLook {
    TempSheetLook {
        title: s.title.as_str().into(),
        body: s.body.as_str().into(),
        faceit: s.faceit.as_str().into(),
        tick_shown: s.tick_shown,
        ticked: s.ticked,
        primary: s.primary.into(),
    }
}

fn rec(installed_pawnio: bool, restart_pending: bool) -> Record {
    Record {
        version: 100,
        installed_pawnio,
        restart_pending,
    }
}

fn facts(record: Option<Record>, reach: Reach, pawnio_current: bool) -> Facts {
    Facts {
        supported: true,
        record,
        reach: Some(reach),
        pawnio_current,
    }
}

fn ok() -> Reach {
    Reach::Frame {
        status: Status::Ok,
        version: 100,
    }
}

/// The sheets the person can meet: install on a PC without PawnIO, install where PawnIO already is (Max's PC),
/// remove with Flare's PawnIO (the box, ticked), remove with someone else's PawnIO (no box).
fn sheets() -> Vec<(&'static str, crate::temp_helper::SheetLook)> {
    vec![
        (
            "install",
            sheet(Ask::Install, &facts(None, Reach::Absent, false)),
        ),
        (
            "install-pawnio-present",
            sheet(Ask::Install, &facts(None, Reach::Absent, true)),
        ),
        (
            "remove-flares-pawnio",
            sheet(
                Ask::Remove { tick: true },
                &facts(Some(rec(true, false)), ok(), true),
            ),
        ),
        (
            "remove-other-pawnio",
            sheet(
                Ask::Remove { tick: false },
                &facts(Some(rec(false, false)), ok(), true),
            ),
        ),
    ]
}

struct Sheet {
    h: Harness<TempHelperSheetPreview>,
    said: Rc<RefCell<Vec<&'static str>>>,
}

fn sheet_at(scale: f32, look: TempSheetLook) -> Sheet {
    let h = Harness::new(scale, 640, 520, move || {
        let c = TempHelperSheetPreview::new().expect("the preview builds");
        c.set_look(look);
        c
    });
    let said = Rc::new(RefCell::new(Vec::new()));
    let s = Rc::clone(&said);
    h.comp.on_cancel(move || s.borrow_mut().push("cancel"));
    let s = Rc::clone(&said);
    h.comp.on_primary(move || s.borrow_mut().push("primary"));
    let s = Rc::clone(&said);
    h.comp.on_tick(move || s.borrow_mut().push("tick"));
    h.advance(0);
    Sheet { h, said }
}

impl Sheet {
    fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.said.borrow_mut())
    }
}

/// The sheet fits the window at every scale, its words wrap inside the box, and its buttons, box and keys answer.
#[test]
fn the_sheet_fits_and_its_buttons_and_keys_answer() {
    for s in SCALES {
        for (name, look) in sheets() {
            let p = sheet_at(s, look_of(&look));
            let c = &p.h.comp;
            let (x, y, w, h) = (c.get_box_x(), c.get_box_y(), c.get_box_w(), c.get_box_h());
            assert!(w <= 420.0 + 0.5 && x >= 0.0, "{name} at {s}: {x} {w}");
            assert!(
                y >= 0.0 && y + h <= 520.0,
                "{name} at {s}: the box fits ({y} {h})"
            );
            // The primary button is inside the box, at its right.
            let (px, py) = (c.get_primary_x(), c.get_primary_y());
            assert!(
                px > x + w / 2.0 && px < x + w && py > y && py < y + h,
                "{name} at {s}"
            );
            p.h.click(px + 10.0, py + 15.0);
            assert_eq!(p.take(), vec!["primary"], "{name} at {s}");
            if look.tick_shown {
                p.h.click(c.get_tick_x() + 7.0, c.get_tick_y() + 10.0);
                assert_eq!(p.take(), vec!["tick"], "{name} at {s}");
            }
            // A press outside the box is Cancel; a press inside it is nothing.
            p.h.click(x + 8.0, y + 8.0);
            assert!(p.take().is_empty(), "{name} at {s}");
            p.h.click(4.0, 4.0);
            assert_eq!(p.take(), vec!["cancel"], "{name} at {s}");
        }
    }
    // The sheet takes the keys from its open (as the window opens it).
    let p = sheet_at(1.0, look_of(&sheets()[0].1));
    p.h.comp.set_open(false);
    p.h.advance(0);
    p.h.comp.set_open(true);
    p.h.advance(0);
    p.h.key_text("\u{1b}");
    assert_eq!(p.take(), vec!["cancel"], "Escape");
    p.h.key_text("\n");
    assert_eq!(p.take(), vec!["primary"], "Return");
}

/// The box draws only when the person ticked it, and only on Flare's own PawnIO (rule 1483).
#[test]
fn the_pawnio_box_shows_only_on_flares_pawnio() {
    let all = sheets();
    let shown: Vec<&str> = all
        .iter()
        .filter(|(_, l)| l.tick_shown)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(shown, vec!["remove-flares-pawnio"]);
    // Off by default: the sheet opened by Remove has it unticked.
    let fresh = sheet(
        Ask::Remove { tick: false },
        &facts(Some(rec(true, false)), ok(), true),
    );
    assert!(fresh.tick_shown && !fresh.ticked);
    let p = sheet_at(1.0, look_of(&fresh));
    let c = &p.h.comp;
    assert!(c.get_tick_y() > c.get_box_y() && c.get_tick_y() < c.get_primary_y());
    // Space ticks the box from the keyboard; on a sheet without the box it does nothing.
    c.set_open(false);
    p.h.advance(0);
    c.set_open(true);
    p.h.advance(0);
    p.h.key_text(" ");
    assert_eq!(p.take(), vec!["tick"], "Space");
    let q = sheet_at(1.0, look_of(&sheets()[3].1));
    q.h.comp.set_open(false);
    q.h.advance(0);
    q.h.comp.set_open(true);
    q.h.advance(0);
    q.h.key_text(" ");
    assert!(q.take().is_empty(), "no box, no tick");
}

// ---- Settings > Agents ----

type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

struct Fx {
    h: Harness<AppWindow>,
    ctl: Rc<RefCell<SettingsCtl>>,
    temp: Rc<RefCell<TempHelper>>,
    q: Queue,
}

fn fx(scale: f32) -> Fx {
    fx_tall(scale, 640)
}

/// The page in a window h px tall (the screenshots show the Claude Code section whole).
fn fx_tall(scale: f32, tall: u32) -> Fx {
    let prefs = PrefStore::memory();
    let look = LookStore::new(prefs.clone());
    let q: Queue = Arc::default();
    let post: Post = {
        let q = Arc::clone(&q);
        Arc::new(move |m| {
            q.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(m);
        })
    };
    let h = Harness::new(scale, 1000, tall, || AppWindow::new().unwrap());
    h.comp.set_front_kind(1);
    h.advance(0);
    let deps = SettingsDeps {
        prefs,
        look,
        diag: Rc::new(FakeDiag::new("C:/logs", false)),
        verb: Arc::new(FakeVerb::new(VerbState::Off)),
        shell_restart: Arc::new(flare_settings::app_icon::FakeShellRestart::new()),
        dictation: Rc::new(crate::dictation_page::DictationPageProvider),
        pick_folder: Rc::new(|_, done| done(None)),
        open_path: Rc::new(|_: &Path| {}),
        clipboard: Rc::new(|_: &str| {}),
        shell_list: Arc::new(|| vec![("pwsh".to_string(), "PowerShell".to_string())]),
        face_of: Rc::new(|_: &str| String::new()),
        theme_colours: Rc::new(|| ThemeColours {
            accent: String::new(),
            background: String::new(),
            secondary: String::new(),
            surface: String::new(),
        }),
        agent_colours: Rc::new(|| [String::new(), String::new(), String::new()]),
        post,
        version: "1.2.3".to_string(),
        copyright: "Copyright 2026".to_string(),
        e2e: true,
        clock: Rc::new(|| 1_000),
        still: Rc::new(|| false),
    };
    let ctl = SettingsCtl::new(&h.comp, deps);
    let temp = Rc::new(RefCell::new(TempHelper::new(
        Arc::new(NoHelperOs),
        Arc::new(|_| {}),
    )));
    ctl.borrow_mut().set_temp_helper(Rc::clone(&temp));
    ctl.borrow_mut().show();
    h.comp
        .global::<SettingsBridge>()
        .invoke_page_chosen("agents".into());
    h.advance(0);
    Fx { h, ctl, temp, q }
}

impl Fx {
    fn set(&self, f: Facts, job: Option<Job>, note: Option<&str>) {
        {
            let mut t = self.temp.borrow_mut();
            t.facts = f;
            t.job = job;
            t.note = note.map(str::to_string);
        }
        self.ctl.borrow_mut().temp_helper_changed();
        self.h.advance(0);
    }

    fn row(&self) -> Option<SetRow> {
        self.h
            .comp
            .global::<SettingsBridge>()
            .get_sections()
            .iter()
            .flat_map(|s| s.rows.iter().collect::<Vec<_>>())
            .find(|r| r.id == "temp-helper")
    }

    fn row_ids(&self) -> Vec<String> {
        self.h
            .comp
            .global::<SettingsBridge>()
            .get_sections()
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.id.to_string()).collect::<Vec<_>>())
            .collect()
    }
}

/// The row states (rule 1485): (name, facts, job, note).
#[allow(clippy::type_complexity)]
fn states() -> Vec<(&'static str, Facts, Option<Job>, Option<&'static str>)> {
    vec![
        (
            "not-installed",
            facts(None, Reach::Absent, true),
            None,
            None,
        ),
        (
            "installing",
            facts(None, Reach::Absent, true),
            Some(Job::Installing),
            None,
        ),
        (
            "installed",
            facts(Some(rec(false, false)), ok(), true),
            None,
            None,
        ),
        (
            "restart",
            facts(
                Some(rec(true, true)),
                Reach::Frame {
                    status: Status::NoDriver,
                    version: 100,
                },
                true,
            ),
            None,
            None,
        ),
        (
            "update",
            facts(
                Some(rec(false, false)),
                Reach::Frame {
                    status: Status::Ok,
                    version: 99,
                },
                true,
            ),
            None,
            None,
        ),
        (
            "blocked",
            facts(
                Some(rec(false, false)),
                Reach::Frame {
                    status: Status::DriverRefused,
                    version: 100,
                },
                true,
            ),
            None,
            None,
        ),
        (
            "driver-not-running",
            facts(
                Some(rec(false, false)),
                Reach::Frame {
                    status: Status::NoDriver,
                    version: 100,
                },
                true,
            ),
            None,
            None,
        ),
        (
            "no-pawnio",
            facts(None, Reach::Absent, false),
            None,
            Some(crate::temp_helper::NO_PAWNIO),
        ),
    ]
}

/// An unsupported PC (or before the first look): no row. A supported one: the row under Usage in the sidebar, its
/// words and its one button following the state; the button is posted to the window.
#[test]
fn the_agents_row_follows_the_helper_and_posts_its_button() {
    let f = fx(1.0);
    assert!(f.row().is_none(), "not known yet: no row");
    f.set(Facts::default(), None, None);
    assert!(f.row().is_none(), "an unsupported PC: no row");
    for (name, facts, job, note) in states() {
        f.set(facts.clone(), job, note);
        let want = crate::temp_helper::row(&facts, job, note).unwrap();
        let r = f.row().unwrap_or_else(|| panic!("{name}: the row"));
        assert_eq!(r.label, "CPU temperature helper", "{name}");
        assert_eq!(r.sub.as_str(), want.sub, "{name}");
        assert_eq!(r.warn, want.warn, "{name}");
        let buttons: Vec<(String, String)> = r
            .buttons
            .iter()
            .map(|b| (b.id.to_string(), b.label.to_string()))
            .collect();
        let wanted: Vec<(String, String)> = want
            .button
            .iter()
            .map(|(i, l)| (i.to_string(), l.to_string()))
            .collect();
        assert_eq!(buttons, wanted, "{name}");
    }
    let ids = f.row_ids();
    let at = ids.iter().position(|i| i == "temp-helper").unwrap();
    assert_eq!(ids[at - 1], "quickview-on", "under Usage in the sidebar");
    // The button goes to the window, which opens the sheet.
    f.set(facts(None, Reach::Absent, true), None, None);
    f.h.comp
        .global::<SettingsBridge>()
        .invoke_row_button("temp-helper".into(), "install".into());
    let posted: Vec<UiMsg> =
        f.q.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect();
    assert!(
        posted
            .iter()
            .any(|m| matches!(m, UiMsg::TempHelper(TempMsg::Button(b)) if b == "install")),
        "{posted:?}"
    );
}

#[test]
fn screenshots_of_the_sheet_and_the_row() {
    let Ok(dir) = std::env::var("FLARE_TEMPHELPER_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    for s in [1.0_f32, 1.5] {
        let pct = (s * 100.0) as u32;
        let save =
            |f: Frame, name: &str| f.save_png(&dir.join(format!("{name}-{pct}.png"))).unwrap();
        for (name, look) in sheets() {
            save(
                sheet_at(s, look_of(&look)).h.render(),
                &format!("sheet-{name}"),
            );
        }
        let f = fx_tall(s, 900);
        for (name, facts, job, note) in states() {
            f.set(facts, job, note);
            save(f.h.render(), &format!("row-{name}"));
        }
    }
}
