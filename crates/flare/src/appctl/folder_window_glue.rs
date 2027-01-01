//! The folder window on the UI thread (`crate::folder_window` has its state and its rules): the places, the folders and the
//! past sessions of this computer or of a linked one, and the way into a new tab or a session.
//!
//! Nothing here waits (rule 34). This computer's folders and places come from workers (`crate::folder_here`), its sessions
//! from `past_list`; a linked computer is asked over one [`FarDesk`] that lives as long as the window. Every ask has a
//! number and only the newest answer of each kind is taken, so nothing of an earlier folder shows in the next one. The
//! rows are put on the window only when they changed: a mark that moves replaces none of them (rule 1299).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use flare_tabs::tabs::Os;
use serde_json::json;
use slint::{ModelRc, SharedString, VecModel};

use super::session_rows::{row_of, show_now};
use super::{AppCtl, UiMsg};
use crate::folder_here::{self, HereMsg, HerePorts};
use crate::folder_window::{Area, At, End, FolderWindow, Side};
use crate::menus_ui::OpenAs;
use crate::past_far::{FarAnswer, FarAsk, FarDesk, FarMsg};
use crate::past_sessions::{Found, Looking, PastSession, Want, Why};
use crate::places::PlaceKind;
use crate::remote_folder::Listing;
use crate::session_search::{Key, key_of};
use crate::{RemoteCrumb, SessionSearchRow, SidePlace};

/// The second press of a double-click goes to no folder: one click went in, and other names stand under the pointer by
/// then. As long as Windows counts two presses as one double-click.
const DOUBLE_MS: u64 = 500;

/// The numbers of the newest asks.
#[derive(Default)]
struct Asked {
    folder: u64,
    places: u64,
    sessions: u64,
    /// The computer had too much to do and is asked once more by itself: the folder, the places, the sessions.
    again: [bool; 3],
}

/// The open window.
pub(super) struct FolderUi {
    /// Its own number: an answer for a window that was closed never fits the next one.
    id: u64,
    win: FolderWindow,
    /// The line to the linked computer it is on; `None` on this one.
    desk: Option<FarDesk>,
    /// The look at this computer's sessions. Dropping it stops it.
    looking: Option<Looking>,
    /// One model as long as the window is open.
    rows: Rc<VecModel<SessionSearchRow>>,
    asked: Asked,
    want: Option<Want>,
    /// When a click last went to another folder.
    went: Option<u64>,
}

/// A number no other ask of this run has.
fn next() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

impl AppCtl {
    /// What reads this computer's folders and places (the window's start; a fake in a test and in a scene).
    pub fn set_here_ports(&mut self, ports: HerePorts) {
        self.here_ports = ports;
    }

    /// How long a linked computer has for its answer, for the tests.
    #[cfg(test)]
    pub fn set_far_limit(&mut self, limit: std::time::Duration) {
        self.far_limit = Some(limit);
    }

    /// Opens the window on linked computer `machine` (its id), at its home.
    pub(crate) fn open_remote_folder(&mut self, machine: &str) {
        let Some(m) = self.machines.iter().find(|m| m.id == machine).cloned() else {
            return;
        };
        let post = Arc::clone(&self.deps.post);
        let desk = self.far_desk(&m.id, Arc::new(move |m| post(UiMsg::Far(m))));
        if let Some(desk) = desk {
            self.open_folder_window(FolderWindow::far(&m.id, &m.name, m.kind), Some(desk));
        }
    }

    /// "Choose a folder...": the window on this computer, at the folder of a new tab.
    pub(crate) fn choose_folder(&mut self) {
        let win = FolderWindow::here(&self.here_label().0, &self.new_tab_dir(), &self.deps.home);
        self.open_folder_window(win, None);
    }

    /// Not under a question, another sheet or the update window: they have the keys.
    fn open_folder_window(&mut self, win: FolderWindow, desk: Option<FarDesk>) {
        let Some(app) = self.app() else { return };
        let taken = app.get_dialog_open() || app.get_pask_open() || app.get_wtree_open();
        if taken || self.search_sheet_up() || self.ask.is_some() || self.update_up() {
            return;
        }
        self.close_menu_quietly();
        self.clear_tip();
        self.term.hide_thumb();
        let ui = FolderUi {
            id: next(),
            win,
            desk,
            looking: None,
            rows: Rc::new(VecModel::default()),
            asked: Asked::default(),
            want: None,
            went: None,
        };
        let title = match &ui.win.machine {
            Some(_) => format!("Choose a folder on {}", ui.win.name),
            None => "Choose a folder".to_string(),
        };
        app.set_rfolder_title(title.into());
        app.set_rfolder_sessions(ModelRc::from(Rc::clone(&ui.rows)));
        self.rfolder = Some(ui);
        self.rfolder_ask_places();
        self.rfolder_ask();
        app.set_rfolder_open(true);
        // To the window: it is open. A web page that holds the keys gives them back (Escape must reach the window).
        self.focus_terminal();
    }

    // ---- the asks ----

    fn here_post(&self) -> Arc<dyn Fn(HereMsg) + Send + Sync> {
        let post = Arc::clone(&self.deps.post);
        Arc::new(move |m| post(UiMsg::FolderHere(m)))
    }

    fn rfolder_ask_places(&mut self) {
        let post = self.here_post();
        let Some(ui) = &mut self.rfolder else { return };
        ui.asked.places = match &ui.desk {
            Some(desk) => desk.ask(FarAsk::Places),
            None => {
                let seq = next();
                folder_here::places(&self.here_ports, seq, post);
                seq
            }
        };
    }

    /// Asks for the names of the folder the window went to, when it needs them, and shows where it is.
    fn rfolder_ask(&mut self) {
        let post = self.here_post();
        let Some(ui) = &mut self.rfolder else { return };
        // What the folder before it was still asked for is not wanted.
        ui.looking = None;
        ui.want = None;
        ui.asked.sessions = 0;
        ui.asked.again = [false, ui.asked.again[1], false];
        ui.rows.clear();
        let path = ui.win.path().map(str::to_string);
        ui.asked.folder = match (&ui.desk, path) {
            _ if !ui.win.loading() => 0,
            (Some(desk), path) => desk.ask(FarAsk::Folder(path)),
            (None, Some(dir)) => {
                let seq = next();
                folder_here::list(&self.here_ports, seq, dir, post);
                seq
            }
            (None, None) => 0,
        };
        self.push_rfolder();
    }

    /// Asks for sessions of the folder shown: its own first.
    fn rfolder_ask_sessions(&mut self) {
        let Some(ui) = &mut self.rfolder else { return };
        let Some(path) = ui.win.path().map(str::to_string) else {
            return;
        };
        ui.rows.clear();
        ui.asked.again[2] = false;
        let want = ui.win.sessions.begin(&path);
        self.rfolder_look(want);
    }

    fn rfolder_look(&mut self, want: Want) {
        let Some(mut ui) = self.rfolder.take() else {
            return;
        };
        ui.asked.sessions = match &ui.desk {
            Some(desk) => desk.ask(FarAsk::Sessions(want.clone())),
            None => {
                let (seq, post) = (next(), self.here_post());
                let post = Arc::new(move |found| post(HereMsg::Found { seq, found }));
                ui.looking = Some(self.past_list(want.clone(), post));
                seq
            }
        };
        ui.want = Some(want);
        self.rfolder = Some(ui);
        self.push_rfolder_sessions();
    }

    /// The part of the sessions that was looked for is there: the next one, or the end.
    fn rfolder_looked(&mut self) {
        let Some(ui) = &mut self.rfolder else { return };
        let path = ui.win.path().unwrap_or_default().to_string();
        ui.asked.again[2] = false;
        match ui.win.sessions.next(&path) {
            Some(want) => self.rfolder_look(want),
            None => {
                ui.win.sessions.over(End::Well);
                self.push_rfolder_sessions();
            }
        }
    }

    // ---- the answers ----

    /// A worker of this computer.
    pub(super) fn folder_here_msg(&mut self, m: HereMsg) {
        let Some(ui) = &mut self.rfolder else { return };
        match m {
            HereMsg::Places { seq, places } if seq == ui.asked.places => {
                ui.win.set_places(places);
                self.push_rfolder_places();
            }
            HereMsg::Listed { seq, answer } if seq == ui.asked.folder => match answer {
                Ok(l) => self.rfolder_listed(l),
                Err(why) => {
                    ui.win.failed(&why);
                    self.push_rfolder();
                }
            },
            HereMsg::Found { seq, found } if seq == ui.asked.sessions => match found {
                Found::Session(s) => {
                    self.rfolder_add(*s);
                    self.push_rfolder_sessions();
                }
                Found::Done { .. } => self.rfolder_looked(),
            },
            HereMsg::Checked { seq, key, why } if seq == ui.id => self.rfolder_checked(&key, why),
            // Late: another folder is shown, or another window.
            _ => {}
        }
    }

    /// A linked computer.
    pub(super) fn folder_far_msg(&mut self, m: FarMsg) {
        let Some(ui) = &mut self.rfolder else { return };
        let Some(desk) = &ui.desk else { return };
        let a = &mut ui.asked;
        let kind = [a.folder, a.places, a.sessions]
            .iter()
            .position(|seq| *seq == m.seq);
        let Some(kind) = kind else { return };
        if matches!(m.answer, FarAnswer::Busy) && !a.again[kind] {
            a.again[kind] = true;
            match (kind, &ui.want) {
                (0, _) => {
                    let path = ui.win.path().map(str::to_string);
                    a.folder = desk.ask(FarAsk::Folder(path));
                }
                (1, _) => a.places = desk.ask(FarAsk::Places),
                (_, Some(want)) => a.sessions = desk.ask(FarAsk::Sessions(want.clone())),
                _ => {}
            }
            return;
        }
        let name = ui.win.name.clone();
        match (kind, m.answer) {
            (_, FarAnswer::Folder(l)) => self.rfolder_listed(l),
            (_, FarAnswer::Places(p)) if !p.is_empty() => {
                ui.win.set_places(p);
                self.push_rfolder_places();
            }
            (_, FarAnswer::Sessions(list)) => {
                // Later than the line that said there is no answer: it counts.
                ui.win.sessions.late();
                for s in list.sessions {
                    self.rfolder_add(s);
                }
                self.rfolder_looked();
            }
            (0, FarAnswer::Failed(line)) => {
                ui.win.failed(&line);
                self.push_rfolder();
            }
            (0, FarAnswer::Older) => {
                let title = format!("{name} has an older Flare");
                ui.win
                    .failed_with(title, "Update Flare there to see its folders.");
                self.push_rfolder();
            }
            (0, FarAnswer::Busy) => {
                let title = format!("{name} is busy");
                ui.win.failed_with(title, "Try again in a moment.");
                self.push_rfolder();
            }
            (2, answer) => {
                let older = matches!(answer, FarAnswer::Older);
                ui.win
                    .sessions
                    .over(if older { End::Older } else { End::Silent });
                self.push_rfolder_sessions();
            }
            (1, _) => {
                ui.win.no_places();
                self.push_rfolder_side();
            }
            _ => {}
        }
    }

    fn rfolder_listed(&mut self, l: Listing) {
        if let Some(ui) = &mut self.rfolder {
            ui.win.listed(l);
            self.push_rfolder();
            self.rfolder_ask_sessions();
        }
    }

    fn rfolder_add(&mut self, mut s: PastSession) {
        self.past_now(&mut s);
        let Some(ui) = &mut self.rfolder else { return };
        let place = ui.win.place_of(&s);
        let row = row_of(&s, &place, None, SystemTime::now());
        let Some(added) = ui.win.add_session(s) else {
            return;
        };
        if let Some(app) = self.weak.upgrade() {
            app.set_rfolder_own(count(ui.win.sessions.own()));
        }
        if let Some(i) = added.removed {
            ui.rows.remove(i);
        }
        ui.rows.insert(added.at, row);
        if added.popped {
            use slint::Model;
            ui.rows.remove(ui.rows.row_count() - 1);
        }
        // The mark goes with its session.
        self.push_rfolder_mark();
    }

    /// The tabs changed: the cards say what runs now.
    pub(super) fn rfolder_rows_step(&mut self) {
        let Some(mut ui) = self.rfolder.take() else {
            return;
        };
        let mut changed = Vec::new();
        for (i, s) in ui.win.sessions.iter_mut().enumerate() {
            if self.past_changed(s) {
                changed.push(i);
            }
        }
        for i in changed {
            if let Some(s) = ui.win.sessions.get(i) {
                show_now(&ui.rows, i, s);
            }
        }
        self.rfolder = Some(ui);
    }

    pub(super) fn rfolder_settled(&self) -> bool {
        self.rfolder.as_ref().is_none_or(|ui| {
            let w = &ui.win;
            !w.loading() && !w.sessions.loading() && w.has_drives()
        })
    }

    /// Whether a ring turns, or the lines that stand for an answer pulse.
    pub(super) fn rfolder_moves(&self) -> bool {
        self.rfolder.as_ref().is_some_and(|ui| {
            let s = &ui.win.sessions;
            ui.win.loading() || (s.loading() && s.len() == 0) || s.iter().any(|s| s.working)
        })
    }

    // ---- what the window shows ----

    /// All of it but the cards themselves, which are in their model already.
    fn push_rfolder(&mut self) {
        let (Some(app), Some(ui)) = (self.app(), &self.rfolder) else {
            return;
        };
        let w = &ui.win;
        let names: Vec<SharedString> = w.folders().iter().map(|n| n.as_str().into()).collect();
        app.set_rfolder_rows(ModelRc::new(VecModel::from(names)));
        app.set_rfolder_truncated(w.truncated());
        app.set_rfolder_path(w.path().unwrap_or_default().into());
        app.set_rfolder_loading(w.loading());
        let fail = w.fail();
        app.set_rfolder_error(fail.map(|f| f.title.as_str()).unwrap_or_default().into());
        app.set_rfolder_error_line(fail.map(|f| f.line.as_str()).unwrap_or_default().into());
        app.set_rfolder_no_folders(w.no_folders().into());
        app.set_rfolder_can_open(w.target().is_some());
        self.push_rfolder_side();
        self.push_rfolder_sessions();
    }

    /// New places. Where the drives stand in the middle, their list is new too.
    fn push_rfolder_places(&mut self) {
        if self.rfolder.as_ref().is_some_and(|ui| ui.win.at_drives()) {
            self.push_rfolder();
        } else {
            self.push_rfolder_side();
        }
    }

    /// The places and the path: the places say from where the path is told.
    fn push_rfolder_side(&mut self) {
        let (Some(app), Some(ui)) = (self.app(), &self.rfolder) else {
            return;
        };
        let w = &ui.win;
        // Only Explorer's own list has pins.
        let pins = match &w.machine {
            None => cfg!(windows),
            Some(m) => self
                .machines
                .iter()
                .any(|x| x.id == *m && x.kind == Some(Os::Pc)),
        };
        let on = w.side_on();
        let rows: Vec<SidePlace> = w
            .side()
            .iter()
            .map(|s| SidePlace {
                name: w.side_name(s).into(),
                kind: match s {
                    Side::Computer => COMPUTER_ICON,
                    s => icon_of(w.side_kind(s)),
                },
                pinned: pins && matches!(s, Side::Place(_)),
                on: on.as_ref() == Some(s),
                rule: *s == Side::Computer,
                child: matches!(s, Side::Drive(_)),
                fold: match s {
                    Side::Computer if w.has_drives() => 1 + i32::from(w.folded()),
                    _ => 0,
                },
            })
            .collect();
        let crumbs = w.crumbs();
        let last = crumbs.len().saturating_sub(1);
        let crumbs: Vec<RemoteCrumb> = crumbs
            .into_iter()
            .enumerate()
            .map(|(i, c)| RemoteCrumb {
                label: c.label.into(),
                live: c.go.is_some(),
                last: i == last,
            })
            .collect();
        app.set_rfolder_places(ModelRc::new(VecModel::from(rows)));
        app.set_rfolder_crumbs(ModelRc::new(VecModel::from(crumbs)));
        app.set_rfolder_can_up(w.can_up());
        self.push_rfolder_mark();
    }

    /// Only where the keys are.
    fn push_rfolder_mark(&self) {
        let (Some(app), Some(ui)) = (self.app(), &self.rfolder) else {
            return;
        };
        app.set_rfolder_part(match ui.win.area() {
            Area::Places => 0,
            Area::Folders => 1,
            Area::Sessions => 2,
        });
        app.set_rfolder_at(ui.win.marked().map_or(-1, count));
    }

    /// What stands beside and in place of the cards.
    fn push_rfolder_sessions(&mut self) {
        let (Some(app), Some(ui)) = (self.app(), &self.rfolder) else {
            return;
        };
        let w = &ui.win;
        app.set_rfolder_own(count(w.sessions.own()));
        app.set_rfolder_sessions_loading(w.loading() || w.sessions.loading());
        let (title, line, again) = w.session_note();
        app.set_rfolder_note(title.into());
        app.set_rfolder_note_line(line.into());
        app.set_rfolder_note_again(again);
        self.update_clock();
    }

    // ---- what the person does ----

    fn rfolder_go(&mut self, to: Option<At>) {
        let (Some(ui), Some(to)) = (&mut self.rfolder, to) else {
            return;
        };
        ui.win.go(to);
        self.rfolder_ask();
    }

    /// A click that goes to another folder. The second press of a double-click goes nowhere.
    fn rfolder_click(&mut self, to: impl FnOnce(&FolderWindow) -> Option<At>) {
        let now = self.now();
        let Some(ui) = &mut self.rfolder else { return };
        if ui.went.is_some_and(|t| now.saturating_sub(t) < DOUBLE_MS) {
            return;
        }
        let to = to(&ui.win);
        if to.is_some() {
            ui.went = Some(now);
        }
        self.rfolder_go(to);
    }

    pub(super) fn rfolder_place(&mut self, i: i32) {
        self.rfolder_click(|w| w.place(usize::try_from(i).ok()?));
    }

    pub(super) fn rfolder_crumb(&mut self, i: i32) {
        self.rfolder_click(|w| w.crumbs().get(usize::try_from(i).ok()?)?.go.clone());
    }

    pub(super) fn rfolder_enter(&mut self, i: i32) {
        self.rfolder_click(|w| w.enter(usize::try_from(i).ok()?));
    }

    /// The arrow before the computer.
    pub(super) fn rfolder_fold(&mut self) {
        if let Some(ui) = &mut self.rfolder {
            ui.win.fold();
            self.push_rfolder_side();
        }
    }

    pub(super) fn rfolder_up(&mut self) {
        if self
            .rfolder
            .as_mut()
            .is_some_and(|ui| ui.win.up().is_some())
        {
            self.rfolder_ask();
        }
    }

    /// 0 up, 1 down, 2 into, 3 out, 4 Enter, 5 Tab, 6 Shift+Tab (`folder_window.slint`).
    pub(super) fn rfolder_key(&mut self, k: i32) {
        let Some(ui) = &mut self.rfolder else { return };
        match k {
            0 | 1 => ui.win.step(k == 1),
            5 | 6 => ui.win.next_area(k == 5),
            3 => return self.rfolder_up(),
            2 | 4 => {
                let at = ui.win.marked();
                let to = match (ui.win.area(), at) {
                    (Area::Places, Some(i)) => ui.win.place(i),
                    (Area::Folders, Some(i)) => ui.win.enter(i),
                    (Area::Sessions, Some(i)) if k == 4 => return self.rfolder_session(count(i)),
                    // Nothing is marked: Enter takes the folder shown.
                    (_, None) if k == 4 => return self.rfolder_open_here(),
                    _ => None,
                };
                return self.rfolder_go(to);
            }
            _ => return,
        }
        self.push_rfolder_mark();
    }

    pub(super) fn rfolder_letter(&mut self, text: &str) {
        let now = self.now();
        if let Some(ui) = &mut self.rfolder {
            ui.win.letter(text, now);
            self.push_rfolder_mark();
        }
    }

    /// Try again (rule 1374): the folder that did not list once more, and the places when there are none.
    pub(super) fn rfolder_retry(&mut self) {
        let Some(ui) = &mut self.rfolder else { return };
        if !ui.win.retry() {
            return;
        }
        if !ui.win.has_drives() || ui.win.places_are_a_guess() {
            self.rfolder_ask_places();
        }
        self.rfolder_ask();
    }

    pub(super) fn rfolder_retry_sessions(&mut self) {
        self.rfolder_ask_sessions();
    }

    /// New tab here: in the folder shown, or in the home of a linked computer that has not named it yet.
    pub(super) fn rfolder_open_here(&mut self) {
        let target = self.rfolder.as_ref().and_then(|ui| ui.win.target());
        let Some(target) = target else { return };
        let Some(ui) = self.drop_rfolder() else {
            return;
        };
        match &ui.win.machine {
            Some(machine) => {
                self.open_remote(machine, &target, None, true);
            }
            None => {
                self.open_place(&target, OpenAs::Set);
                self.deps.host.prewarm(&target);
            }
        }
        self.focus_terminal();
    }

    /// A right click on folder `i` of the list, or on "New tab here" (-1: the folder shown). A linked computer has no
    /// menu here: its tabs are terminals.
    pub(super) fn rfolder_folder_menu(&mut self, i: i32, x: f32, y: f32) {
        let Some(ui) = &self.rfolder else { return };
        if ui.win.machine.is_some() {
            return;
        }
        let folder = match usize::try_from(i) {
            Ok(i) => match ui.win.enter(i) {
                Some(At::Folder(p)) => Some(p),
                _ => None,
            },
            Err(_) => ui.win.target(),
        };
        if let Some(folder) = folder {
            self.open_in_menu(folder, x, y);
        }
    }

    /// A click on a card, or Enter on it: to the session's tab, else it opens. One of this computer is looked at by a
    /// worker first; the Flare of a linked one looks at its own.
    pub(super) fn rfolder_session(&mut self, i: i32) {
        // The saved tabs may hold the session: not before they are back.
        if !self.model.restore_done() {
            return;
        }
        let Ok(i) = usize::try_from(i) else { return };
        let picked = self.rfolder.as_ref().and_then(|ui| ui.win.sessions.get(i));
        let Some(picked) = picked.cloned() else {
            return;
        };
        if picked.machine.is_some() || self.holder_of(&picked.id).is_some() {
            return self.open_card(&picked);
        }
        let post = self.here_post();
        let Some(ui) = &mut self.rfolder else { return };
        let seq = ui.id;
        let Some(s) = ui.win.sessions.begin_open(i) else {
            return;
        };
        let key = key_of(&s);
        let of = key.clone();
        let spawned = self.check_past(s, move |why| {
            post(HereMsg::Checked { seq, key: of, why });
        });
        if let Err(e) = spawned {
            log::warn!("folder window: no worker to open with: {:?}", e.kind());
            self.rfolder_checked(&key, Some(Why::NotThere));
        }
    }

    fn rfolder_checked(&mut self, key: &Key, why: Option<Why>) {
        let Some(ui) = &mut self.rfolder else { return };
        let Some(s) = ui.win.sessions.checked(key) else {
            return;
        };
        match why {
            None => self.open_card(&s),
            Some(why) => self.refuse_card(key, why),
        }
    }

    /// Goes to the tab that holds the session, else a new tab at the end resumes it; or its card says why not. The
    /// window is gone before the keys go to the tab: an open one would take them back.
    fn open_card(&mut self, s: &PastSession) {
        if let Some(why) = self.why_not_now(s) {
            return self.refuse_card(&key_of(s), why);
        }
        self.drop_rfolder();
        // Nothing changed since the line above.
        let _ = self.open_past(s);
    }

    fn refuse_card(&mut self, key: &Key, why: Why) {
        let Some(ui) = &mut self.rfolder else { return };
        if let Some(at) = ui.win.sessions.refuse(key, why)
            && let Some(s) = ui.win.sessions.get(at)
        {
            show_now(&ui.rows, at, s);
        }
    }

    /// Escape or a press outside: the window closes and nothing opens.
    pub(super) fn rfolder_cancel(&mut self) {
        if self.drop_rfolder().is_some() {
            self.refresh();
            self.focus_terminal();
        }
    }

    /// The window goes: its looks and its link end, and nothing that was said stays on it.
    pub(super) fn drop_rfolder(&mut self) -> Option<FolderUi> {
        let mut ui = self.rfolder.take()?;
        // The small menu stood over it.
        self.take_open_in();
        ui.looking = None;
        ui.desk = None;
        self.clear_tip();
        if let Some(app) = self.app() {
            app.set_rfolder_open(false);
            app.set_rfolder_sessions(ModelRc::default());
            app.set_rfolder_loading(false);
            app.set_rfolder_sessions_loading(false);
        }
        self.update_clock();
        Some(ui)
    }

    /// The window for the e2e (`app.state`'s `remote_folder`) and the tests. No title and no word of a session is in it.
    pub fn rfolder_state(&self) -> serde_json::Value {
        let Some(ui) = &self.rfolder else {
            return json!({ "open": false });
        };
        let w = &ui.win;
        json!({
            "open": true,
            "machine": w.machine,
            "path": w.path(),
            "target": w.target(),
            "loading": w.loading(),
            "error": w.fail().map(|f| f.title.as_str()),
            "names": w.folders(),
            "marked": w.marked(),
            "crumbs": w.crumbs().into_iter().map(|c| c.label).collect::<Vec<_>>(),
            "sessions": w.sessions.len(),
        })
    }
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// `SidePlace.kind` of the computer's own row.
const COMPUTER_ICON: i32 = 9;

fn icon_of(kind: PlaceKind) -> i32 {
    match kind {
        PlaceKind::Folder => 0,
        PlaceKind::Home => 1,
        PlaceKind::Desktop => 2,
        PlaceKind::Documents => 3,
        PlaceKind::Downloads => 4,
        PlaceKind::Pictures => 5,
        PlaceKind::Music => 6,
        PlaceKind::Videos => 7,
        PlaceKind::Drive | PlaceKind::NetworkDrive => 8,
    }
}
