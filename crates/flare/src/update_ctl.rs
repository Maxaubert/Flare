//! M9 Task 30: UpdateCtl, the update flow into the window (issue #502: the button, the window's stages, the restart).
//!
//! Everything with a rule lives in `flare_update` (the reducer, the copy, the notes parser, the
//! engine); this file only moves data between that model and the `AppWindow` the button, the toast
//! and the window draw from. The controller pushes one [`UpdateView`] after every change of the flow
//! and binds the callbacks the window reports. The release notes are plain strings all the way
//! (`Text`, never markup).
//!
//! What a restart installs is kept in a small file in the profile ([`Pending`]), so the next start can say what
//! it runs now and what is new in it.
#![allow(dead_code)] // the engine glue (Task 32) is the caller of `PostEvents` and `std_spawn`

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flare_update::copy;
use flare_update::engine::{Engine, Events, Fld};
use flare_update::flow::{Action, Flow, News, reduce};
use flare_update::geom::{TOAST_MS, notes_max_h};
use flare_update::groups::{ReleaseKind, group_release_notes};
use flare_update::notes::{more_line, parse_release_notes, split_summary};
use flare_update::types::{Fail, Offer, Outcome, Phase};
use flare_update::version::newer_version;
use slint::{ComponentHandle, ModelRc, TimerMode, VecModel};

use crate::appctl::{Post, UiMsg};
use crate::{AppWindow, NoteRow};

/// A job for a worker thread.
pub type Job = Box<dyn FnOnce() + Send>;
/// Runs a job on a worker thread.
pub type Spawn = Rc<dyn Fn(Job)>;
/// The answer to the host's close question: go ahead, or not.
pub type Answer = Box<dyn FnOnce(bool)>;
/// The host's close question for an install.
pub type AskInstall = Rc<dyn Fn(Answer)>;

/// What is new in a version, ready to draw. `kind` is the icon: 0 new, 1 faster, 2 fixed, 3 under the hood.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NotesView {
    /// The release's own line, "" when it has none.
    pub summary: String,
    pub counts: Vec<(i32, String)>,
    pub rows: Vec<(i32, String)>,
    pub empty_note: String,
    pub more: String,
}

fn notes_view(body: &str) -> NotesView {
    let (summary, body) = split_summary(body);
    let notes = parse_release_notes(Some(&body));
    let mut v = NotesView {
        summary: summary.unwrap_or_default(),
        ..NotesView::default()
    };
    if notes.empty {
        v.empty_note = notes.entries.first().cloned().unwrap_or_default();
        return v;
    }
    if notes.more > 0 {
        v.more = more_line(notes.more);
    }
    for section in group_release_notes(&notes) {
        let (kind, word) = match section.kind {
            ReleaseKind::Features => (0, "new"),
            ReleaseKind::Improvements => (1, "faster"),
            ReleaseKind::Fixes => (2, "fixed"),
            ReleaseKind::Internal => (3, ""),
        };
        // With lines left out, a count of what is shown would be wrong.
        if !word.is_empty() && notes.more == 0 {
            v.counts
                .push((kind, format!("{} {word}", section.entries.len())));
        }
        v.rows
            .extend(section.entries.into_iter().map(|e| (kind, e)));
    }
    v
}

/// Everything the window draws of the update.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct UpdateView {
    pub chip_shown: bool,
    pub chip_label: String,
    /// The words the title bar's chip takes its width from.
    pub chip_widest: String,
    /// 0 to 100 while a download runs, -1 otherwise.
    pub chip_pct: i32,
    pub chip_bad: bool,
    /// The toast after an update, "" for none, and its button.
    pub toast: String,
    pub toast_button: String,
    pub open: bool,
    /// The window's stage (`update.slint`): 0 on offer, 1 downloading, 2 checking, 3 ready, 4 restarting, 5 failed,
    /// 6 what's new after an update.
    pub stage: i32,
    pub title: String,
    pub sub: String,
    pub notes: NotesView,
    pub from: String,
    pub status: String,
    pub amount: String,
    pub pct: u8,
    pub left: String,
    pub left_enabled: bool,
    pub main: String,
}

/// The view of a flow.
pub fn view_of(flow: &Flow, current: &str) -> UpdateView {
    let mut view = UpdateView {
        left_enabled: true,
        chip_pct: -1,
        ..UpdateView::default()
    };
    if let Some(v) = &flow.missed {
        view.toast = copy::not_installed_line(v);
    } else if let Some(news) = flow.news.as_ref().filter(|_| flow.news_toast) {
        view.toast = copy::now_line(&news.version);
        view.toast_button = copy::WHATS_NEW.into();
    }
    if let Some(info) = &flow.info {
        view.chip_shown = true;
        view.chip_label = copy::button_label(&info.version, flow.phase, flow.pct);
        // One width for the whole download, "Checking" included.
        view.chip_widest = copy::button_label(
            &info.version,
            if flow.loading() {
                Phase::Downloading
            } else {
                flow.phase
            },
            100,
        );
        view.chip_pct = if flow.loading() {
            i32::from(flow.pct)
        } else {
            -1
        };
        view.chip_bad = matches!(flow.phase, Phase::Failed(f) if f != Fail::Preview);
    }
    if let Some(news) = flow.news.as_ref().filter(|_| flow.news_open) {
        view.open = true;
        view.stage = 6;
        view.title = copy::title(&news.version, Phase::Idle, false);
        view.notes = notes_view(&news.notes);
        view.sub = view.notes.summary.clone();
        view.main = copy::OK.into();
        return view;
    }
    let Some(info) = &flow.info else {
        return view;
    };
    view.open = flow.open;
    view.title = copy::title(&info.version, flow.phase, flow.aborting);
    view.sub = copy::sub(current, flow.phase);
    view.pct = flow.pct;
    let (stage, left, main) = match flow.phase {
        Phase::Idle => (0, copy::LATER, copy::DOWNLOAD),
        Phase::Downloading => (1, copy::CANCEL, ""),
        Phase::Checking => (2, copy::CANCEL, ""),
        Phase::Ready => (3, copy::LATER, copy::RESTART),
        Phase::Restarting => (4, "", ""),
        Phase::Failed(_) => (5, copy::CLOSE, copy::TRY_AGAIN),
    };
    view.stage = stage;
    view.left = left.into();
    view.main = main.into();
    view.left_enabled = !flow.aborting;
    view.notes = notes_view(&info.notes);
    match flow.phase {
        Phase::Idle => {
            view.sub = view.notes.summary.clone();
            view.from = copy::from_line(current, info.size);
        }
        Phase::Downloading => {
            view.status = "Downloading".into();
            view.amount = copy::amount(flow.pct, info.size);
        }
        Phase::Checking => view.status = "Checking".into(),
        _ => {}
    }
    view
}

/// What a restart is about to install: written beside the profile's other files before the updater gets the package, and
/// read once by the next start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub version: String,
    pub notes: String,
}

/// The file in the profile folder that holds a [`Pending`].
pub const PENDING_FILE: &str = "update-pending.json";

impl Pending {
    fn write(&self, path: &Path) {
        let doc = serde_json::json!({ "version": self.version, "notes": self.notes });
        write_atomic(path, &doc.to_string());
    }

    /// Reads the file and removes it: what it says is said once.
    fn take(path: &Path) -> Option<Pending> {
        let text = std::fs::read_to_string(path).ok()?; // sync-ok: runs on a worker thread
        let _ = std::fs::remove_file(path); // sync-ok: runs on a worker thread
        let doc: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(Pending {
            version: doc["version"].as_str().filter(|v| !v.is_empty())?.into(),
            notes: doc["notes"].as_str().unwrap_or_default().into(),
        })
    }
}

/// What a worker or a timer tells the controller.
#[derive(Clone, Debug)]
pub enum UpdateMsg {
    Offer(Offer),
    Progress(u8),
    Downloaded(Outcome),
    /// The restart did not happen.
    NotRestarted(Fail),
    /// The last run left this to be installed by a restart.
    Pending(Pending),
    PreviewRequested,
    QuitIn(u64),
    ToastOver,
}

/// What the controller needs from the outside.
pub struct UpdateDeps {
    pub engine: Arc<Engine>,
    pub post: Post,
    pub current_version: String,
    /// The host's close question, asked before the restart. Answers `true` (go ahead) at
    /// once when no agent is at work, else later through the dialog.
    pub ask_install: AskInstall,
    /// Pre-answers the close question; called by the engine's worker once the installer is started.
    pub agree: Arc<dyn Fn() + Send + Sync>,
    /// Runs a closure on a worker thread (tests record it).
    pub spawn: Spawn,
    /// Under `--e2e`: where `update-state.json`, `update-calls.json` and `update-command` live.
    pub e2e_dir: Option<PathBuf>,
    /// The profile folder, for [`PENDING_FILE`]; `None` keeps nothing.
    pub profile: Option<PathBuf>,
    /// The end of life: flush, kill the shells, wait, exit.
    pub quit: Rc<dyn Fn()>,
}

/// The engine's events, posted to the UI thread as [`UpdateMsg`]s.
pub struct PostEvents {
    pub post: Post,
}

impl Events for PostEvents {
    fn offer(&self, o: Offer) {
        (self.post)(UiMsg::Update(UpdateMsg::Offer(o)));
    }

    fn progress(&self, pct: u8) {
        (self.post)(UiMsg::Update(UpdateMsg::Progress(pct)));
    }

    fn crumb(&self, name: &str, fields: Vec<(String, Fld)>) {
        let fields: Vec<(&str, serde_json::Value)> = fields
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    Fld::Bool(b) => serde_json::Value::Bool(*b),
                    Fld::Num(n) => serde_json::Value::from(*n),
                    Fld::Str(s) => serde_json::Value::String(s.clone()),
                };
                (k.as_str(), v)
            })
            .collect();
        crate::diag_ctl::crumb(name, &fields);
    }

    fn quit_in(&self, ms: u64) {
        (self.post)(UiMsg::Update(UpdateMsg::QuitIn(ms)));
    }

    fn rss_mb(&self) -> Option<u64> {
        crate::memory::process_memory().map(|m| (m.working_set as u64) >> 20)
    }
}

/// A worker thread per closure, named.
pub fn std_spawn() -> Spawn {
    Rc::new(|f| {
        if let Err(e) = std::thread::Builder::new()
            .name("flare-update-job".into())
            .spawn(f)
        {
            log::warn!("could not start an update worker: {e}");
        }
    })
}

pub struct UpdateCtl {
    weak: slint::Weak<AppWindow>,
    me: Weak<RefCell<UpdateCtl>>,
    deps: UpdateDeps,
    flow: Flow,
    view: UpdateView,
    counts: Rc<VecModel<NoteRow>>,
    rows: Rc<VecModel<NoteRow>>,
    toast_timer: slint::Timer,
    toast_on: bool,
    /// "What's new" while it steps aside for a question.
    aside: Option<News>,
    quit_timer: slint::Timer,
    cmd_timer: slint::Timer,
    /// Counts the e2e state writes; a worker skips its write when a later one exists.
    write_seq: Arc<AtomicU64>,
    write_lock: Arc<Mutex<()>>,
}

impl UpdateCtl {
    /// Binds the callbacks, hands the window its notes models, pushes the empty view and looks for what the last run
    /// left to say.
    pub fn new(app: &AppWindow, deps: UpdateDeps) -> Rc<RefCell<UpdateCtl>> {
        let counts: Rc<VecModel<NoteRow>> = Rc::new(VecModel::default());
        let rows: Rc<VecModel<NoteRow>> = Rc::new(VecModel::default());
        app.set_update_counts(ModelRc::from(counts.clone()));
        app.set_update_rows(ModelRc::from(rows.clone()));
        let e2e = deps.e2e_dir.is_some();
        let rc = Rc::new(RefCell::new(UpdateCtl {
            weak: app.as_weak(),
            me: Weak::new(),
            deps,
            flow: Flow::default(),
            view: UpdateView::default(),
            counts,
            rows,
            toast_timer: slint::Timer::default(),
            toast_on: false,
            aside: None,
            quit_timer: slint::Timer::default(),
            cmd_timer: slint::Timer::default(),
            write_seq: Arc::new(AtomicU64::new(0)),
            write_lock: Arc::new(Mutex::new(())),
        }));
        rc.borrow_mut().me = Rc::downgrade(&rc);
        macro_rules! bind {
            ($on:ident, |$c:ident| $body:expr) => {{
                let me = Rc::downgrade(&rc);
                app.$on(move || {
                    if let Some(rc) = me.upgrade()
                        && let Ok(mut $c) = rc.try_borrow_mut()
                    {
                        crate::diag_ctl::timed(stringify!($on), || $body)
                    } else {
                        crate::diag_ctl::lost(stringify!($on));
                    }
                });
            }};
        }
        bind!(on_update_chip_clicked, |c| c.chip_clicked());
        bind!(on_update_main, |c| c.main_pressed());
        bind!(on_update_left, |c| c.left_pressed());
        bind!(on_update_close, |c| c.close());
        bind!(on_update_notice_clicked, |c| c.apply(Action::ShowNews));
        {
            let mut c = rc.borrow_mut();
            if e2e {
                c.start_command_poll();
            }
            c.push();
            c.look_for_pending();
        }
        rc
    }

    /// The one entry for everything the engine and the timers say.
    pub fn on_msg(&mut self, m: UpdateMsg) {
        match m {
            UpdateMsg::Offer(o) => self.apply(Action::Available(o)),
            UpdateMsg::Progress(p) => self.apply(Action::Progress(f64::from(p))),
            UpdateMsg::Downloaded(end) => self.apply(Action::Downloaded(end)),
            UpdateMsg::NotRestarted(f) => self.apply(Action::NotRestarted(f)),
            UpdateMsg::Pending(p) => {
                // The version that runs says whether the restart installed it.
                let a = if newer_version(&p.version, &self.deps.current_version) {
                    Action::Missed(p.version)
                } else if newer_version(&self.deps.current_version, &p.version) {
                    // A newer version came another way: this restart has nothing left to say.
                    return;
                } else {
                    Action::Updated(News {
                        version: p.version,
                        notes: p.notes,
                    })
                };
                self.apply(a);
            }
            UpdateMsg::PreviewRequested => self.deps.engine.preview_if_none(),
            UpdateMsg::QuitIn(ms) => {
                let quit = Rc::clone(&self.deps.quit);
                self.quit_timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(ms),
                    move || quit(),
                );
            }
            UpdateMsg::ToastOver => self.apply(Action::ToastOver),
        }
    }

    /// A click on the button opens the window. It never downloads and never restarts.
    pub fn chip_clicked(&mut self) {
        self.update_crumb("update-open");
        self.apply(Action::Open);
    }

    /// The window's main button: Download, Restart to update, Try again, or OK under what's new.
    pub fn main_pressed(&mut self) {
        if self.flow.news_open {
            self.close();
            return;
        }
        match self.flow.phase {
            Phase::Idle | Phase::Failed(_) => self.begin_download(),
            Phase::Ready => self.restart_pressed(),
            Phase::Downloading | Phase::Checking | Phase::Restarting => {}
        }
    }

    /// The window's other button: Later and Close put the window away, Cancel stops the download.
    pub fn left_pressed(&mut self) {
        if self.flow.news_open || !self.flow.loading() {
            self.close();
            return;
        }
        let was = self.flow.aborting;
        self.apply(Action::Abort);
        if self.flow.aborting && !was {
            self.deps.engine.cancel();
        }
    }

    /// Escape, a press outside, or a question that takes the window's place: the window goes and a download goes on.
    /// While Flare restarts the window stays.
    pub fn close(&mut self) {
        if self.flow.phase != Phase::Restarting || self.flow.news_open {
            self.apply(Action::Close);
        }
    }

    /// Restart to update was pressed. The host's close question comes first: the restart is the one step that quits the
    /// app under a working agent (rule 2029).
    fn restart_pressed(&mut self) {
        let inline = Rc::new(Cell::new(true));
        let answer: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let me = self.me.clone();
        let ask = Rc::clone(&self.deps.ask_install);
        {
            let inline = Rc::clone(&inline);
            let answer = Rc::clone(&answer);
            ask(Box::new(move |go| {
                if inline.get() {
                    // Answered at once, while `restart_pressed` still holds the controller.
                    answer.set(Some(go));
                    return;
                }
                if let Some(rc) = me.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    if go {
                        c.begin_restart();
                    } else {
                        c.show_again();
                    }
                }
            }));
        }
        inline.set(false);
        match answer.get() {
            Some(true) => self.begin_restart(),
            Some(false) => {}
            // The question is up: the update window steps aside until it is answered.
            None => self.step_aside(),
        }
    }

    /// A question takes the window's place: it goes, and [`Self::show_again`] brings it back as it was.
    pub fn step_aside(&mut self) {
        self.aside = self.flow.news.clone().filter(|_| self.flow.news_open);
        self.close();
    }

    /// `update-open`, `update-install` (the download) and `update-restart`: the offered version and whether it is a preview.
    fn update_crumb(&self, name: &str) {
        let Some(info) = &self.flow.info else { return };
        crate::diag_ctl::crumb(
            name,
            &[
                ("version", crate::diag_ctl::txt(&info.version)),
                ("preview", serde_json::Value::Bool(info.mock)),
            ],
        );
    }

    /// The window comes back (the close question was answered no).
    pub fn show_again(&mut self) {
        match self.aside.take() {
            Some(news) => {
                self.flow.news = Some(news);
                self.apply(Action::ShowNews);
            }
            None => self.apply(Action::Open),
        }
    }

    /// The window is up: the keys and the chords belong to it.
    pub fn window_up(&self) -> bool {
        self.flow.window_up()
    }

    /// The window changed size or scale: the notes list is capped by the window's height.
    pub fn on_scale_or_size(&mut self, _win_w: f32, win_h: f32, _scale: f32) {
        if let Some(app) = self.weak.upgrade() {
            app.set_update_notes_max_h(notes_max_h(win_h));
        }
    }

    fn begin_download(&mut self) {
        // A check may have found a newer version during the last download: the press takes the offer that stands.
        if let Some(offer) = self.deps.engine.offer()
            && self
                .flow
                .info
                .as_ref()
                .is_some_and(|i| i.token != offer.token)
        {
            self.apply(Action::Available(offer));
        }
        let Some(token) = self.flow.info.as_ref().map(|i| i.token) else {
            return;
        };
        self.update_crumb("update-install");
        self.apply(Action::Download);
        let engine = Arc::clone(&self.deps.engine);
        let post = Arc::clone(&self.deps.post);
        (self.deps.spawn)(Box::new(move || {
            // It waits on the network: never a slow work item.
            let end =
                crate::diag_ctl::timed_waits("update_download", || engine.download(Some(token)));
            post(UiMsg::Update(UpdateMsg::Downloaded(end)));
        }));
    }

    fn begin_restart(&mut self) {
        let Some(info) = self.flow.info.clone() else {
            return;
        };
        if self.flow.phase != Phase::Ready {
            return;
        }
        self.update_crumb("update-restart");
        self.apply(Action::Restart);
        let engine = Arc::clone(&self.deps.engine);
        let post = Arc::clone(&self.deps.post);
        let agree = Arc::clone(&self.deps.agree);
        let file = self
            .deps
            .profile
            .as_ref()
            .filter(|_| !info.mock)
            .map(|p| p.join(PENDING_FILE));
        (self.deps.spawn)(Box::new(move || {
            // Before the hand-off: the app may be gone a moment after it.
            if let Some(file) = &file {
                Pending {
                    version: info.version,
                    notes: info.notes,
                }
                .write(file);
            }
            let end = crate::diag_ctl::timed_waits("update_restart", || {
                engine.restart(Some(info.token), &*agree)
            });
            if let Some(fail) = end {
                if let Some(file) = &file {
                    let _ = std::fs::remove_file(file); // sync-ok: runs on a worker thread
                }
                post(UiMsg::Update(UpdateMsg::NotRestarted(fail)));
            }
        }));
    }

    /// Reads what the last run left (on a worker): the first start of a new version says so.
    fn look_for_pending(&self) {
        let Some(file) = self.deps.profile.as_ref().map(|p| p.join(PENDING_FILE)) else {
            return;
        };
        let post = Arc::clone(&self.deps.post);
        (self.deps.spawn)(Box::new(move || {
            if let Some(p) = Pending::take(&file) {
                post(UiMsg::Update(UpdateMsg::Pending(p)));
            }
        }));
    }

    fn apply(&mut self, a: Action) {
        self.flow = reduce(&self.flow, &a);
        self.push();
    }

    /// Puts the whole view on the window, runs the toast's timer and writes the e2e files.
    fn push(&mut self) {
        let v = view_of(&self.flow, &self.deps.current_version);
        if let Some(app) = self.weak.upgrade() {
            // Only a change: a progress step must not build the list again.
            let fill = |model: &VecModel<NoteRow>, rows: &[(i32, String)]| {
                model.set_vec(
                    rows.iter()
                        .map(|(kind, text)| NoteRow {
                            kind: *kind,
                            text: text.into(),
                        })
                        .collect::<Vec<_>>(),
                );
            };
            if v.notes.counts != self.view.notes.counts {
                fill(&self.counts, &v.notes.counts);
            }
            if v.notes.rows != self.view.notes.rows {
                fill(&self.rows, &v.notes.rows);
            }
            app.set_update_chip_shown(v.chip_shown);
            app.set_update_chip_label((&v.chip_label).into());
            app.set_update_chip_widest((&v.chip_widest).into());
            app.set_update_chip_pct(v.chip_pct);
            app.set_update_chip_bad(v.chip_bad);
            app.set_update_notice((&v.toast).into());
            app.set_update_notice_button((&v.toast_button).into());
            app.set_update_stage(v.stage);
            app.set_update_title((&v.title).into());
            app.set_update_sub((&v.sub).into());
            app.set_update_empty_note((&v.notes.empty_note).into());
            app.set_update_more((&v.notes.more).into());
            app.set_update_from((&v.from).into());
            app.set_update_status((&v.status).into());
            app.set_update_amount((&v.amount).into());
            app.set_update_pct(i32::from(v.pct));
            app.set_update_left_label((&v.left).into());
            app.set_update_left_enabled(v.left_enabled);
            app.set_update_main_label((&v.main).into());
            // Last: the window takes the focus as it opens, with its buttons in place.
            app.set_update_open(v.open);
        }
        self.sync_toast_timer(!v.toast.is_empty());
        self.view = v;
        self.write_e2e_files();
    }

    /// The toast after an update goes by itself.
    fn sync_toast_timer(&mut self, shown: bool) {
        if shown && !self.toast_on {
            let me = self.me.clone();
            self.toast_timer.start(
                TimerMode::SingleShot,
                Duration::from_millis(TOAST_MS),
                move || {
                    if let Some(rc) = me.upgrade()
                        && let Ok(mut c) = rc.try_borrow_mut()
                    {
                        c.on_msg(UpdateMsg::ToastOver);
                    }
                },
            );
        } else if !shown && self.toast_on {
            self.toast_timer.stop();
        }
        self.toast_on = shown;
    }

    // ---- the e2e seams (Appendix F): only under `--e2e` -----------------------------------------

    fn start_command_poll(&mut self) {
        let Some(dir) = self.deps.e2e_dir.clone() else {
            return;
        };
        let me = self.me.clone();
        self.cmd_timer
            .start(TimerMode::Repeated, Duration::from_millis(250), move || {
                let Some(word) = claim_command(&dir) else {
                    return;
                };
                if let Some(rc) = me.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    match word.trim() {
                        "open" => c.chip_clicked(),
                        "install" => c.main_pressed(),
                        "cancel" => c.left_pressed(),
                        _ => {}
                    }
                }
            });
    }

    fn write_e2e_files(&self) {
        let Some(dir) = self.deps.e2e_dir.clone() else {
            return;
        };
        let f = &self.flow;
        let state = serde_json::json!({
            "chip": f.info.is_some(),
            "version": f.info.as_ref().map(|o| o.version.clone()).unwrap_or_default(),
            "mock": f.info.as_ref().is_some_and(|o| o.mock),
            "open": f.open,
            "phase": match f.phase {
                Phase::Idle => "idle",
                Phase::Downloading => "downloading",
                Phase::Checking => "checking",
                Phase::Ready => "ready",
                Phase::Restarting => "restarting",
                Phase::Failed(_) => "failed",
            },
            "pct": f.pct,
            "toast": self.view.toast,
        })
        .to_string();
        let calls = self.deps.engine.calls();
        let calls =
            serde_json::json!({"checks": calls.checks, "installs": calls.installs}).to_string();
        let seq = self.write_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let latest = Arc::clone(&self.write_seq);
        let lock = Arc::clone(&self.write_lock);
        (self.deps.spawn)(Box::new(move || {
            let _held = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if latest.load(Ordering::SeqCst) != seq {
                return;
            }
            for (path, text) in e2e_writes(&dir, state, calls) {
                write_atomic(&path, &text);
            }
        }));
    }
}

/// The two e2e files of one push, in the order they are written: the calls first, then the state.
/// Tests wait on the state and then read the calls, so a state they see never sits beside the
/// calls of an earlier push (a refused install read as `installs 0`).
fn e2e_writes(
    dir: &std::path::Path,
    state: String,
    calls: String,
) -> [(std::path::PathBuf, String); 2] {
    [
        (dir.join("update-calls.json"), calls),
        (dir.join("update-state.json"), state),
    ]
}

/// Takes the e2e command: renames `update-command` to a claimed name first (so a command written
/// meanwhile is a new file, never deleted unread), then reads and removes the claimed copy.
/// Writers put the word in `update-command.tmp` and rename it, so a half-written word is never read.
fn claim_command(dir: &std::path::Path) -> Option<String> {
    let path = dir.join("update-command");
    let claimed = dir.join("update-command.claimed");
    // sync-ok: the e2e command file, polled only under --e2e
    std::fs::rename(&path, &claimed).ok()?;
    let word = std::fs::read_to_string(&claimed).ok(); // sync-ok: the e2e command file
    let _ = std::fs::remove_file(&claimed); // sync-ok: the e2e command file
    word
}

/// Writes next to the target, then renames over it, so a reader never sees half a file.
fn write_atomic(path: &std::path::Path, text: &str) {
    let tmp = path.with_extension("json.tmp");
    // sync-ok: runs on a worker thread
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp); // sync-ok: runs on a worker thread
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use flare_update::engine::{CondvarSleeper, Mode};
    use flare_update::feed::{FakeFeed, Feed};
    use flare_update::preview::{SAMPLE_NOTES, Waiter};

    use super::*;
    use crate::ui_harness::Harness;

    struct NoWait;
    impl Waiter for NoWait {
        fn wait(&self, _ms: u64) {}
    }

    type Queue = Arc<Mutex<VecDeque<UiMsg>>>;
    type Jobs = Rc<RefCell<Vec<Box<dyn FnOnce() + Send>>>>;
    type Asks = Rc<RefCell<Vec<Box<dyn FnOnce(bool)>>>>;

    struct Fx {
        h: Harness<AppWindow>,
        ctl: Rc<RefCell<UpdateCtl>>,
        q: Queue,
        engine: Arc<Engine>,
        jobs: Jobs,
        asks: Asks,
        quits: Rc<Cell<u32>>,
        agreed: Arc<Mutex<Vec<usize>>>,
        feed: FakeFeed,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Ask {
        Yes,
        Hold,
    }

    fn notes() -> &'static str {
        "## What's Changed\n* feat: a thing by @x in https://github.com/x/y/pull/1\n* fix: another by @x in https://github.com/x/y/pull/2"
    }

    fn build(
        mode: Mode,
        feed: FakeFeed,
        dyn_feed: Option<Arc<dyn Feed>>,
        ask: Ask,
        dir: Option<(PathBuf, bool)>,
    ) -> Fx {
        let q: Queue = Arc::default();
        let post: Post = {
            let q = q.clone();
            Arc::new(move |m| q.lock().unwrap().push_back(m))
        };
        let feed_arc: Arc<dyn Feed> = dyn_feed.unwrap_or_else(|| Arc::new(feed.clone()));
        let engine = Engine::new(
            mode,
            feed_arc,
            "0.1.0",
            None,
            Arc::new(PostEvents { post: post.clone() }),
            Arc::new(CondvarSleeper::new()),
            Arc::new(NoWait),
        );
        let jobs: Jobs = Rc::default();
        let asks: Asks = Rc::default();
        let quits = Rc::new(Cell::new(0));
        let agreed: Arc<Mutex<Vec<usize>>> = Arc::default();
        let h = Harness::new(1.0, 1000, 640, || AppWindow::new().unwrap());
        let deps = UpdateDeps {
            engine: engine.clone(),
            post,
            current_version: "0.1.0".to_string(),
            ask_install: {
                let asks = asks.clone();
                Rc::new(move |cb| match ask {
                    Ask::Yes => cb(true),
                    Ask::Hold => asks.borrow_mut().push(cb),
                })
            },
            agree: {
                let agreed = agreed.clone();
                let feed = feed.clone();
                Arc::new(move || agreed.lock().unwrap().push(feed.applies()))
            },
            spawn: {
                let jobs = jobs.clone();
                Rc::new(move |f| jobs.borrow_mut().push(f))
            },
            e2e_dir: dir.as_ref().filter(|d| d.1).map(|d| d.0.clone()),
            profile: dir.map(|d| d.0),
            quit: {
                let quits = quits.clone();
                Rc::new(move || quits.set(quits.get() + 1))
            },
        };
        let ctl = UpdateCtl::new(&h.comp, deps);
        Fx {
            h,
            ctl,
            q,
            engine,
            jobs,
            asks,
            quits,
            agreed,
            feed,
        }
    }

    fn live(feed: FakeFeed, ask: Ask) -> Fx {
        build(Mode::Live, feed, None, ask, None)
    }

    impl Fx {
        fn pump(&self) {
            loop {
                let m = self.q.lock().unwrap().pop_front();
                let Some(m) = m else { break };
                if let UiMsg::Update(m) = m {
                    self.ctl.borrow_mut().on_msg(m);
                }
            }
        }

        fn run_jobs(&self) {
            let jobs: Vec<_> = self.jobs.borrow_mut().drain(..).collect();
            for j in jobs {
                j();
            }
        }

        fn offered(&self) {
            self.engine.tick();
            self.pump();
        }

        fn app(&self) -> &AppWindow {
            &self.h.comp
        }

        fn view(&self) -> UpdateView {
            self.ctl.borrow().view.clone()
        }

        fn click_chip(&self) {
            self.ctl.borrow_mut().chip_clicked();
        }

        fn main(&self) {
            self.ctl.borrow_mut().main_pressed();
        }

        /// The download, whole: the window is at "ready".
        fn downloaded(&self) {
            self.offered();
            self.click_chip();
            self.main();
            self.run_jobs();
            self.pump();
            assert_eq!(self.ctl.borrow().flow.phase, Phase::Ready);
        }
    }

    fn offering() -> FakeFeed {
        FakeFeed::new().offering("99.0.0", notes())
    }

    #[test]
    fn no_offer_no_chip() {
        let f = live(FakeFeed::new().nothing(), Ask::Yes);
        f.offered();
        assert!(!f.view().chip_shown);
        assert!(!f.app().get_update_chip_shown());
        assert!(!f.app().get_update_open());
    }

    #[test]
    fn an_offer_shows_the_button_and_does_not_open_the_window() {
        let f = live(offering(), Ask::Yes);
        f.offered();
        assert!(f.app().get_update_chip_shown());
        assert_eq!(f.app().get_update_chip_label(), "Update to 99.0.0");
        assert!(!f.app().get_update_open());
    }

    #[test]
    fn a_click_opens_the_window_and_never_downloads() {
        let f = live(offering(), Ask::Yes);
        f.offered();
        f.app().invoke_update_chip_clicked();
        assert!(f.app().get_update_open());
        assert_eq!(f.app().get_update_title(), "Flare 99.0.0");
        assert_eq!(f.app().get_update_from(), "From 0.1.0");
        assert_eq!(f.engine.calls().installs, 0);
        assert!(f.jobs.borrow().is_empty());
        f.app().invoke_update_left();
        assert!(!f.app().get_update_open(), "Later");
        assert!(f.app().get_update_chip_shown());
    }

    /// Rule 2029: the download asks nothing, and the app goes on until "Restart to update".
    #[test]
    fn the_download_ends_in_ready_and_the_app_goes_on() {
        let f = live(offering(), Ask::Hold);
        f.downloaded();
        assert!(f.asks.borrow().is_empty(), "a download asks nothing");
        assert_eq!(f.app().get_update_title(), "Flare 99.0.0 is ready");
        assert_eq!(f.app().get_update_chip_label(), "Restart to update");
        assert_eq!((f.feed.downloads(), f.feed.applies()), (1, 0));
        // Later keeps it: the button still offers the restart, and there is no second download.
        f.app().invoke_update_left();
        f.h.advance(10_000);
        assert_eq!(f.quits.get(), 0);
        assert!(f.agreed.lock().unwrap().is_empty());
        f.click_chip();
        assert_eq!(f.app().get_update_main_label(), "Restart to update");
        assert!(f.jobs.borrow().is_empty());
    }

    #[test]
    fn a_restart_with_a_working_agent_asks_first_and_no_starts_nothing() {
        let f = live(offering(), Ask::Hold);
        f.downloaded();
        f.main();
        assert_eq!(f.asks.borrow().len(), 1, "the host was asked");
        assert!(!f.app().get_update_open(), "the window steps aside");
        let cb = f.asks.borrow_mut().pop().unwrap();
        cb(false);
        assert!(f.app().get_update_open(), "and comes back");
        assert_eq!(f.ctl.borrow().flow.phase, Phase::Ready);
        assert!(f.jobs.borrow().is_empty());
        f.main();
        let cb = f.asks.borrow_mut().pop().unwrap();
        cb(true);
        assert_eq!(f.ctl.borrow().flow.phase, Phase::Restarting);
        assert!(f.app().get_update_open());
        assert_eq!(f.jobs.borrow().len(), 1);
    }

    #[test]
    fn the_restart_pre_answers_the_close_question_and_quits_400_ms_later() {
        let f = live(offering(), Ask::Yes);
        f.downloaded();
        f.main();
        assert!(f.agreed.lock().unwrap().is_empty(), "not at the press");
        assert_eq!(f.app().get_update_title(), "Installing Flare 99.0.0");
        f.app().invoke_update_close();
        assert!(f.app().get_update_open(), "it stays while Flare restarts");
        f.run_jobs();
        assert_eq!(*f.agreed.lock().unwrap(), [1], "after the apply");
        f.pump();
        f.h.advance(399);
        assert_eq!(f.quits.get(), 0);
        f.h.advance(1);
        assert_eq!(f.quits.get(), 1, "the app quits 400 ms after the apply");
    }

    #[test]
    fn progress_fills_the_button_and_the_window_and_100_is_the_check() {
        let f = build(Mode::Off, FakeFeed::new(), None, Ask::Yes, None);
        f.engine.set_offer(Offer {
            version: "99.0.0".into(),
            size: 38_000_000,
            ..Offer::default()
        });
        f.pump();
        f.main();
        let app = f.app();
        f.ctl.borrow_mut().on_msg(UpdateMsg::Progress(42));
        assert_eq!((app.get_update_stage(), app.get_update_pct()), (1, 42));
        assert_eq!(app.get_update_amount(), "16.0 of 38 MB");
        assert_eq!(app.get_update_chip_label(), "Downloading 42%");
        assert_eq!(app.get_update_chip_pct(), 42);
        assert_eq!(app.get_update_chip_widest(), "Downloading 100%");
        f.ctl.borrow_mut().on_msg(UpdateMsg::Progress(100));
        assert_eq!(app.get_update_stage(), 2);
        assert_eq!(app.get_update_title(), "Checking the download");
        assert_eq!(app.get_update_chip_label(), "Checking");
    }

    #[test]
    fn cancel_stops_the_download_and_the_offer_stands() {
        let f = live(offering(), Ask::Yes);
        f.offered();
        f.click_chip();
        f.main();
        f.ctl.borrow_mut().on_msg(UpdateMsg::Progress(30));
        f.app().invoke_update_left();
        assert_eq!(f.app().get_update_title(), "Stopping the download");
        assert!(!f.app().get_update_left_enabled());
        f.ctl
            .borrow_mut()
            .on_msg(UpdateMsg::Downloaded(Outcome::Cancelled));
        assert_eq!(f.app().get_update_stage(), 0, "back to what is new");
        assert!(f.app().get_update_open());
        assert_eq!(f.app().get_update_chip_label(), "Update to 99.0.0");
        assert!(f.app().get_update_left_enabled());
    }

    /// What a restart installs is written before the hand-off, and only the next start reads it: once, and as what it
    /// is. A restart that did not happen leaves nothing.
    #[test]
    fn the_first_start_of_a_new_version_says_so_once() {
        let dir = tempfile::tempdir().unwrap();
        let at = || Some((dir.path().to_path_buf(), false));
        let file = dir.path().join(PENDING_FILE);
        let start = |notes: &str, version: &str| {
            Pending {
                version: version.into(),
                notes: notes.into(),
            }
            .write(&file);
            let f = build(Mode::Off, FakeFeed::new(), None, Ask::Yes, at());
            f.run_jobs();
            f.pump();
            assert!(!file.exists(), "read once");
            f
        };

        // The fixture runs 0.1.0: the restart worked.
        let f = start("One line\n\n- New: a thing\n", "0.1.0");
        let app = f.app();
        assert_eq!(app.get_update_notice(), "Flare is now 0.1.0");
        assert_eq!(app.get_update_notice_button(), "What's new");
        assert!(!app.get_update_open());
        app.invoke_update_notice_clicked();
        assert_eq!(app.get_update_notice(), "");
        assert!(app.get_update_open());
        assert_eq!(app.get_update_sub(), "One line");
        assert_eq!(f.view().notes.rows, [(0, "A thing".to_string())]);
        // A question takes its place and gives it back.
        f.ctl.borrow_mut().step_aside();
        assert!(!app.get_update_open());
        f.ctl.borrow_mut().show_again();
        assert_eq!(app.get_update_stage(), 6);
        app.invoke_update_main();
        assert!(!app.get_update_open());

        // It goes by itself when nobody presses it.
        let f = start("", "0.1.0");
        f.h.advance(TOAST_MS - 1);
        assert!(!f.app().get_update_notice().is_empty());
        f.h.advance(1);
        assert_eq!(f.app().get_update_notice(), "");

        // The old version still runs.
        let f = start("", "0.2.0");
        assert_eq!(f.app().get_update_notice(), "Flare 0.2.0 was not installed");
        assert_eq!(f.app().get_update_notice_button(), "");

        // A newer version came another way since: the old word names a version that does not run.
        let f = start("", "0.0.9");
        assert_eq!(f.app().get_update_notice(), "");

        // Nothing was left: nothing is said.
        let f = build(Mode::Off, FakeFeed::new(), None, Ask::Yes, at());
        f.run_jobs();
        f.pump();
        assert_eq!(f.app().get_update_notice(), "");
    }

    /// An offer found during a download was not taken then: the next press must not ask for the old one for ever.
    #[test]
    fn a_download_takes_the_offer_that_stands() {
        let f = live(offering(), Ask::Yes);
        f.offered();
        f.ctl.borrow_mut().flow.info.as_mut().unwrap().token = 77;
        f.click_chip();
        f.main();
        f.run_jobs();
        f.pump();
        assert_eq!(f.ctl.borrow().flow.phase, Phase::Ready);
        assert_eq!(f.ctl.borrow().flow.info, f.engine.offer());
    }

    #[test]
    fn a_restart_leaves_word_for_the_next_start_and_a_failed_one_does_not() {
        for fails in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(PENDING_FILE);
            let feed = if fails {
                offering().fail_apply()
            } else {
                offering()
            };
            let at = Some((dir.path().to_path_buf(), false));
            let f = build(Mode::Live, feed, None, Ask::Yes, at);
            f.run_jobs();
            f.downloaded();
            assert!(!file.exists(), "not before the restart");
            f.main();
            f.run_jobs();
            f.pump();
            if fails {
                assert!(!file.exists());
                assert_eq!(f.app().get_update_title(), "The update did not start");
                assert_eq!(f.app().get_update_main_label(), "Try again");
                f.h.advance(1_000);
                assert_eq!(f.quits.get(), 0);
            } else {
                let p = Pending::take(&file).expect("the word");
                assert_eq!((p.version.as_str(), p.notes.as_str()), ("99.0.0", notes()));
            }
        }
    }

    #[test]
    fn a_changelogs_own_line_its_counts_and_its_kinds() {
        let v = notes_view("Search it all\n\n- Fixed: b\n- New: a\n- New: c\n- Faster: d\n");
        assert_eq!(v.summary, "Search it all");
        let row = |k: i32, t: &str| (k, t.to_string());
        assert_eq!(
            v.counts,
            [row(0, "2 new"), row(1, "1 faster"), row(2, "1 fixed")]
        );
        assert_eq!(v.rows, [row(0, "A"), row(0, "C"), row(1, "D"), row(2, "B")]);
        // With lines left out there are no counts: they would be wrong.
        let long: String = (0..25).map(|i| format!("- New: line {i}\n")).collect();
        let v = notes_view(&long);
        assert_eq!((v.rows.len(), v.counts.len()), (20, 0));
        assert_eq!(v.more, "+ 5 more");
    }

    #[test]
    fn notes_are_plain_strings() {
        let body = "## What's Changed\n* <script>alert(1)</script> by @x in https://github.com/x/y/pull/1\n* fix: <b>bold</b> & more";
        let f = live(FakeFeed::new().offering("99.0.0", body), Ask::Yes);
        f.offered();
        f.click_chip();
        use slint::Model;
        let rows: Vec<String> = f
            .app()
            .get_update_rows()
            .iter()
            .map(|r| r.text.to_string())
            .collect();
        assert!(!rows.is_empty());
        assert!(
            !rows.join("|").contains('<'),
            "no markup survives: {rows:?}"
        );
    }

    #[test]
    fn the_view_pushes_notes_max_h_for_the_window_height() {
        let f = live(offering(), Ask::Yes);
        f.ctl.borrow_mut().on_scale_or_size(1000.0, 420.0, 1.0);
        assert!((f.app().get_update_notes_max_h() - 184.8).abs() < 0.01);
        f.ctl.borrow_mut().on_scale_or_size(1000.0, 2000.0, 1.0);
        assert!((f.app().get_update_notes_max_h() - 300.0).abs() < 0.01);
    }

    #[test]
    fn the_e2e_state_file_is_written_only_under_e2e() {
        let none = live(offering(), Ask::Yes);
        none.offered();
        none.run_jobs();
        assert!(none.jobs.borrow().is_empty());

        let dir = tempfile::tempdir().unwrap();
        let f = build(
            Mode::Live,
            offering(),
            None,
            Ask::Yes,
            Some((dir.path().to_path_buf(), true)),
        );
        f.offered();
        f.run_jobs();
        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("update-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["chip"], true);
        assert_eq!(state["version"], "99.0.0");
        assert_eq!(state["mock"], false);
        assert_eq!(state["open"], false);
        assert_eq!(state["phase"], "idle");
        assert_eq!(state["pct"], 0);
        assert_eq!(state["toast"], "");
        let calls: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("update-calls.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(calls["checks"], 1);
        assert_eq!(calls["installs"], 0);
    }

    #[test]
    fn the_e2e_calls_file_is_written_before_the_state_file() {
        // update_quiet waits on the state, then reads the calls: the calls must already be new.
        let dir = std::path::Path::new("p");
        let [(first, calls), (second, state)] = e2e_writes(dir, "S".into(), "C".into());
        assert_eq!(first, dir.join("update-calls.json"));
        assert_eq!(calls, "C");
        assert_eq!(second, dir.join("update-state.json"));
        assert_eq!(state, "S");
    }

    #[test]
    fn the_e2e_command_file_drives_open_install_cancel_and_is_consumed() {
        let dir = tempfile::tempdir().unwrap();
        let f = build(
            Mode::Live,
            offering(),
            None,
            Ask::Yes,
            Some((dir.path().to_path_buf(), true)),
        );
        f.offered();
        let cmd = dir.path().join("update-command");
        std::fs::write(&cmd, "open").unwrap();
        f.h.advance(250);
        assert!(f.app().get_update_open());
        assert!(!cmd.exists(), "the file is consumed");
        std::fs::write(&cmd, "install").unwrap();
        f.h.advance(250);
        assert_eq!(f.ctl.borrow().flow.phase, Phase::Downloading);
        std::fs::write(&cmd, "cancel").unwrap();
        f.h.advance(250);
        assert!(f.ctl.borrow().flow.aborting);
        std::fs::write(&cmd, "nonsense").unwrap();
        f.h.advance(250);
        assert!(!cmd.exists(), "an unknown word is consumed and ignored");
    }

    #[test]
    fn claiming_a_command_takes_it_whole_and_never_eats_the_next_or_a_half_written_one() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = dir.path().join("update-command");
        assert_eq!(claim_command(dir.path()), None);
        // A writer still filling its temp file is invisible.
        std::fs::write(dir.path().join("update-command.tmp"), "inst").unwrap();
        assert_eq!(claim_command(dir.path()), None);
        std::fs::write(&cmd, "open").unwrap();
        assert_eq!(claim_command(dir.path()).as_deref(), Some("open"));
        assert!(!cmd.exists());
        assert!(!dir.path().join("update-command.claimed").exists());
        // The next command lands after a claim: it is a new file and is read in its turn.
        std::fs::write(&cmd, "install").unwrap();
        assert_eq!(claim_command(dir.path()).as_deref(), Some("install"));
        // A claimed copy left by a crash does not block the next claim.
        std::fs::write(dir.path().join("update-command.claimed"), "old").unwrap();
        std::fs::write(&cmd, "cancel").unwrap();
        assert_eq!(claim_command(dir.path()).as_deref(), Some("cancel"));
    }

    #[test]
    fn view_of_nothing_is_empty_and_sample_notes_group_under_headings() {
        let none = view_of(&Flow::default(), "1.0.0");
        assert!(!none.chip_shown && !none.open && none.toast.is_empty());
        let flow = reduce(
            &Flow::default(),
            &Action::Available(Offer {
                version: "1.1.0".into(),
                notes: SAMPLE_NOTES.into(),
                mock: true,
                size: 0,
                token: 0,
            }),
        );
        let v = view_of(&flow, "1.0.0");
        assert!(!v.notes.rows.is_empty());
        assert_eq!(v.notes.empty_note, "");
    }
}
