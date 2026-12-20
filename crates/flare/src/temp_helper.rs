//! Flare's side of the CPU temperature helper (issue #354; spec `docs/superpowers/specs/2026-12-05-cpu-temp-helper.md`,
//! rules 1480 to 1485): what the quick view popover and Settings > Agents say about it, the sheet before the UAC
//! prompt, and the install and remove runs, all behind [`HelperOs`] (a fake in the tests and under `--e2e`, like
//! `SharingOs` in `sharing.rs`).
//!
//! Flare stays an unelevated, per-user app. Install: Flare downloads PawnIO's pinned installer only when PawnIO 2.2.0
//! or newer is missing (checked here and again in the elevated helper), then starts `flare-temp-helper.exe --install`
//! through the `runas` verb: one UAC prompt. Remove: `--uninstall`, with `--remove-pawnio` only when Flare installed
//! PawnIO and the person ticked the box. The helper reports through its exit code only (`flare_temp_helper::exit`).
//!
//! The reading itself is `pc_read.rs`'s (the helper is the first CPU temp source, `cpu_temp::Order`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flare_temp_helper::exit::{self, Outcome};
use flare_temp_helper::frame::Status;
use flare_temp_helper::install_plan::Record;
use flare_temp_helper::{HELPER_VERSION, version_text};

/// Settings > Agents: the row's buttons' ids (the row is `flare_settings::page::agents::TEMP_HELPER_ROW`).
pub const INSTALL: &str = "install";
pub const UPDATE: &str = "update";
pub const REMOVE: &str = "remove";

/// What the helper's pipe gave.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only Windows' helper gives every one of them")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// No pipe: not installed, or the service is not running.
    Absent,
    /// A pipe that is not the helper's (not SYSTEM's), or that gave no frame.
    NotHelper,
    Frame {
        status: Status,
        version: u16,
    },
}

/// How an elevated run of the helper ended.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only Windows' helper gives every one of them")
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    Exit(u32),
    /// The person said no at the UAC prompt.
    Declined,
    Failed(String),
}

/// What Flare asks of Windows for the helper.
pub trait HelperOs: Send + Sync {
    /// Windows with an AMD CPU of family 17h to 1Ah.
    fn supported(&self) -> bool;
    /// `HKLM\SOFTWARE\Flare\TempHelper` (users may read it).
    fn record(&self) -> Option<Record>;
    /// PawnIO 2.2.0 or newer is installed.
    fn pawnio_current(&self) -> bool;
    /// One frame from the pipe, with the server check (SYSTEM owner, session 0).
    fn reach(&self) -> Reach;
    /// Downloads the pinned PawnIO installer to `to` and checks it (size and SHA-256).
    fn download_pawnio(&self, to: &Path) -> Result<(), String>;
    /// BLOCKING: runs the helper exe beside Flare's with `args`, elevated (one UAC prompt), and waits.
    fn run_helper(&self, args: &str) -> Ran;
    /// A new file name for the downloaded installer, in the user's temp folder.
    fn scratch(&self) -> PathBuf;
}

/// Not Windows, or `--e2e`: no helper is offered and nothing is run.
pub struct NoHelperOs;

impl HelperOs for NoHelperOs {
    fn supported(&self) -> bool {
        false
    }
    fn record(&self) -> Option<Record> {
        None
    }
    fn pawnio_current(&self) -> bool {
        false
    }
    fn reach(&self) -> Reach {
        Reach::Absent
    }
    fn download_pawnio(&self, _to: &Path) -> Result<(), String> {
        Err("no helper here".into())
    }
    fn run_helper(&self, _args: &str) -> Ran {
        Ran::Failed("no helper here".into())
    }
    fn scratch(&self) -> PathBuf {
        std::env::temp_dir()
    }
}

/// What is known about the helper on this PC (read on a worker).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub supported: bool,
    pub record: Option<Record>,
    pub reach: Option<Reach>,
    pub pawnio_current: bool,
}

impl Facts {
    pub fn read(os: &dyn HelperOs) -> Facts {
        let supported = os.supported();
        if !supported {
            return Facts::default();
        }
        Facts {
            supported,
            record: os.record(),
            reach: Some(os.reach()),
            pawnio_current: os.pawnio_current(),
        }
    }

    /// The helper is installed (its record is there).
    pub fn installed(&self) -> bool {
        self.record.is_some()
    }
}

/// A run in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Installing,
    Removing,
}

/// The sheet before the UAC prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Install,
    /// Remove, and whether "Also remove PawnIO" is ticked (off by default).
    Remove {
        tick: bool,
    },
}

/// A worker's answer, or a request from Settings, for the window.
#[derive(Debug)]
pub enum TempMsg {
    Facts(Facts),
    Done(Job, Ran),
    /// Settings' row button: Install, Update or Remove.
    Button(String),
}

/// The Settings row's words and button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowLook {
    pub sub: String,
    /// (button id, label); none while a run is in progress.
    pub button: Option<(&'static str, &'static str)>,
    pub warn: bool,
}

/// The popover foot's offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub line: &'static str,
    /// The Install helper button shows (not while a run is in progress).
    pub button: bool,
}

/// The sheet's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetLook {
    pub title: String,
    pub body: String,
    /// The FACEIT paragraph.
    pub faceit: String,
    /// The "Also remove PawnIO" box shows (Remove, and Flare installed PawnIO).
    pub tick_shown: bool,
    pub ticked: bool,
    pub primary: &'static str,
}

pub const OFFER_LINE: &str = "CPU temperature needs a helper.";
pub const OFFER_BUSY: &str = "Installing the CPU temperature helper.";
pub const NO_PAWNIO: &str = "Could not get PawnIO. Nothing was installed.";

/// Pure: the Settings row, or none when it is not drawn (not a supported PC).
pub fn row(f: &Facts, job: Option<Job>, note: Option<&str>) -> Option<RowLook> {
    if !f.supported {
        return None;
    }
    let look = |sub: String, button: Option<(&'static str, &'static str)>, warn: bool| RowLook {
        sub,
        button,
        warn,
    };
    if let Some(j) = job {
        let sub = match j {
            Job::Installing => "Installing. Windows asks for admin rights.",
            Job::Removing => "Removing. Windows asks for admin rights.",
        };
        return Some(look(sub.into(), None, false));
    }
    let Some(rec) = f.record else {
        let sub = note.map_or_else(
            || "Reads the CPU's own sensor. Not installed.".to_string(),
            str::to_string,
        );
        return Some(look(sub, Some((INSTALL, "Install")), note.is_some()));
    };
    let v = version_text(rec.version);
    if let Some(n) = note {
        return Some(look(n.to_string(), Some((REMOVE, "Remove")), true));
    }
    Some(match f.reach {
        Some(Reach::Frame { version, .. }) if version < HELPER_VERSION => look(
            format!("Installed {}. Needs an update.", version_text(version)),
            Some((UPDATE, "Update helper")),
            true,
        ),
        Some(Reach::Frame {
            status: Status::Ok, ..
        })
        | Some(Reach::Frame {
            status: Status::Busy,
            ..
        }) => look(
            format!("Installed {v}. Reads the CPU's own sensor."),
            Some((REMOVE, "Remove")),
            false,
        ),
        Some(Reach::Frame {
            status: Status::NoDriver,
            ..
        }) if rec.restart_pending => look(
            "Restart Windows to finish.".into(),
            Some((REMOVE, "Remove")),
            false,
        ),
        // PawnIO installed but no device: its driver did not start (blocked at load, or a restart is due). Install
        // would do nothing here (PawnIO is current), so the row does not offer it.
        Some(Reach::Frame {
            status: Status::NoDriver,
            ..
        }) if f.pawnio_current => look(
            format!(
                "Installed {v}, but the PawnIO driver is not running (blocked, or Windows needs a restart)."
            ),
            Some((REMOVE, "Remove")),
            true,
        ),
        Some(Reach::Frame {
            status: Status::NoDriver,
            ..
        }) => look(
            format!("Installed {v}, but PawnIO is missing. Install again to get it."),
            Some((INSTALL, "Install")),
            true,
        ),
        Some(Reach::Frame {
            status: Status::DriverRefused,
            ..
        }) => look(
            "The PawnIO driver refused the helper (a policy, Memory Integrity or access).".into(),
            Some((REMOVE, "Remove")),
            true,
        ),
        Some(Reach::Frame {
            status: Status::Unsupported,
            ..
        }) => look(
            format!("Installed {v}. This CPU is not one it reads."),
            Some((REMOVE, "Remove")),
            true,
        ),
        _ => look(
            format!("Installed {v}, not running."),
            Some((REMOVE, "Remove")),
            true,
        ),
    })
}

/// Pure: the popover foot's offer. Only on a supported PC with no helper installed, and only while no CPU temp source
/// reads (with LHM or HWiNFO reading, Settings is the way in).
pub fn offer(f: &Facts, job: Option<Job>, cpu_temp_reads: bool) -> Option<Offer> {
    if !f.supported || f.installed() || cpu_temp_reads {
        return None;
    }
    Some(match job {
        Some(Job::Installing) => Offer {
            line: OFFER_BUSY,
            button: false,
        },
        _ => Offer {
            line: OFFER_LINE,
            button: true,
        },
    })
}

/// Pure: the sheet's words for this ask.
pub fn sheet(ask: Ask, f: &Facts) -> SheetLook {
    let flares = f.record.is_some_and(|r| r.installed_pawnio);
    match ask {
        Ask::Install => {
            let pawnio = if f.pawnio_current {
                "PawnIO is already on this PC: Flare uses it and does not install it again."
            } else {
                "Flare downloads PawnIO 2.2.0 from its official GitHub release and checks it before it runs."
            };
            let faceit = if f.pawnio_current && !flares {
                "FACEIT's anti-cheat blocks the PawnIO driver. PawnIO is already on this PC, so this does not \
                 change that. To play FACEIT games, remove PawnIO in Windows Settings > Apps."
            } else {
                "FACEIT's anti-cheat blocks the PawnIO driver, so FACEIT games do not start while it is \
                 installed. To undo it, use Remove in Settings > Agents and tick \"Also remove PawnIO\"."
            };
            SheetLook {
                title: "Install the CPU temperature helper?".into(),
                body: format!(
                    "Flare reads your CPU's own temperature sensor with two parts:\n\
                     \u{2022}  PawnIO, a driver by namazso, signed by Microsoft. {pawnio}\n\
                     \u{2022}  A small Flare service that only reads the temperature.\n\n\
                     Windows asks for admin rights once."
                ),
                faceit: faceit.into(),
                tick_shown: false,
                ticked: false,
                primary: "Install",
            }
        }
        Ask::Remove { tick } => SheetLook {
            title: "Remove the CPU temperature helper?".into(),
            body: "Windows asks for admin rights once. The Flare service and its files go.".into(),
            faceit: if flares {
                "Flare installed PawnIO. Tick the box to remove it too: FACEIT can start again (a restart may be \
                 needed), and other apps that use PawnIO stop reading sensors."
                    .into()
            } else {
                "PawnIO stays: Flare did not install it. To play FACEIT games, remove PawnIO in Windows Settings \
                 > Apps."
                    .into()
            },
            tick_shown: flares,
            ticked: flares && tick,
            primary: "Remove",
        },
    }
}

/// Pure: what a finished run leaves to say (none when nothing went wrong or the person said no).
pub fn note_after(job: Job, ran: &Ran) -> Option<String> {
    let steps: &[&str] = match job {
        Job::Installing => &exit::INSTALL_STEPS,
        Job::Removing => &exit::UNINSTALL_STEPS,
    };
    match ran {
        Ran::Declined => None,
        Ran::Failed(s) => Some(format!("The helper did not run: {s}.")),
        Ran::Exit(code) => match exit::read(*code, steps) {
            Outcome::Done => None,
            Outcome::Restart => Some("Restart Windows to finish.".into()),
            Outcome::NoPawnIo => Some(NO_PAWNIO.into()),
            Outcome::Failed(s) => Some(format!("The helper {s}.")),
        },
    }
}

/// BLOCKING (a worker): the install run. PawnIO is fetched only when it is missing or older than 2.2.0.
pub fn install_run(os: &dyn HelperOs) -> Ran {
    let mut args = String::from("--install");
    let mut file = None;
    if !os.pawnio_current() {
        let p = os.scratch();
        if os.download_pawnio(&p).is_err() {
            let _ = std::fs::remove_file(&p); // sync-ok: the install worker
            return Ran::Exit(exit::NO_PAWNIO_FILE);
        }
        let Some(q) = p.to_str().filter(|s| !s.contains('"')) else {
            let _ = std::fs::remove_file(&p); // sync-ok: the install worker
            return Ran::Exit(exit::NO_PAWNIO_FILE);
        };
        args.push_str(&format!(" --pawnio \"{q}\""));
        file = Some(p);
    }
    let ran = os.run_helper(&args);
    if let Some(p) = file {
        let _ = std::fs::remove_file(p); // sync-ok: the install worker
    }
    ran
}

/// BLOCKING (a worker): the remove run.
pub fn remove_run(os: &dyn HelperOs, remove_pawnio: bool) -> Ran {
    os.run_helper(if remove_pawnio {
        "--uninstall --remove-pawnio"
    } else {
        "--uninstall"
    })
}

/// How long after a run the helper is looked at once more.
pub const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// The window's helper state: the facts, a run in progress, the last run's note and the open sheet.
pub struct TempHelper {
    os: Arc<dyn HelperOs>,
    post: Arc<dyn Fn(TempMsg) + Send + Sync>,
    pub facts: Facts,
    pub job: Option<Job>,
    pub note: Option<String>,
    pub ask: Option<Ask>,
}

impl TempHelper {
    pub fn new(os: Arc<dyn HelperOs>, post: Arc<dyn Fn(TempMsg) + Send + Sync>) -> Self {
        TempHelper {
            os,
            post,
            facts: Facts::default(),
            job: None,
            note: None,
            ask: None,
        }
    }

    /// The real OS calls (the window, at startup).
    pub fn set_os(&mut self, os: Arc<dyn HelperOs>) {
        self.os = os;
    }

    /// Looks again on a worker (the registry and one pipe read); the answer comes as `TempMsg::Facts`.
    pub fn refresh(&self) {
        let (os, post) = (Arc::clone(&self.os), Arc::clone(&self.post));
        let _ = std::thread::Builder::new()
            .name("flare-temp-helper-look".into())
            .spawn(move || post(TempMsg::Facts(Facts::read(&*os))));
    }

    pub fn row(&self) -> Option<RowLook> {
        row(&self.facts, self.job, self.note.as_deref())
    }

    pub fn offer(&self, cpu_temp_reads: bool) -> Option<Offer> {
        offer(&self.facts, self.job, cpu_temp_reads)
    }

    pub fn sheet(&self) -> Option<SheetLook> {
        self.ask.map(|a| sheet(a, &self.facts))
    }

    /// Opens the sheet for a button (the popover's Install helper, or Settings' Install, Update or Remove).
    pub fn ask_for(&mut self, button: &str) {
        if self.job.is_some() || !self.facts.supported {
            return;
        }
        self.ask = match button {
            INSTALL | UPDATE => Some(Ask::Install),
            REMOVE => Some(Ask::Remove { tick: false }),
            _ => None,
        };
    }

    pub fn toggle_tick(&mut self) {
        if let Some(Ask::Remove { tick }) = self.ask
            && self.facts.record.is_some_and(|r| r.installed_pawnio)
        {
            self.ask = Some(Ask::Remove { tick: !tick });
        }
    }

    pub fn cancel(&mut self) {
        self.ask = None;
    }

    /// The sheet's Install or Remove: the run starts on a worker; its end comes as `TempMsg::Done`.
    pub fn confirm(&mut self) {
        let Some(ask) = self.ask.take() else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        let tick = matches!(ask, Ask::Remove { tick: true })
            && self.facts.record.is_some_and(|r| r.installed_pawnio);
        let job = match ask {
            Ask::Install => Job::Installing,
            Ask::Remove { .. } => Job::Removing,
        };
        self.job = Some(job);
        self.note = None;
        let (os, post) = (Arc::clone(&self.os), Arc::clone(&self.post));
        let spawned = std::thread::Builder::new()
            .name("flare-temp-helper-run".into())
            .spawn(move || {
                let ran = match job {
                    Job::Installing => install_run(&*os),
                    Job::Removing => remove_run(&*os, tick),
                };
                post(TempMsg::Done(job, ran));
            });
        if spawned.is_err() {
            self.job = None;
        }
    }

    /// A run ended: its note, then a fresh look now and one more after [`SETTLE`] (the service starts and reads its
    /// first frame a moment after the install returns).
    pub fn done(&mut self, job: Job, ran: &Ran) {
        self.job = None;
        self.note = note_after(job, ran);
        self.refresh();
        let (os, post) = (Arc::clone(&self.os), Arc::clone(&self.post));
        let _ = std::thread::Builder::new()
            .name("flare-temp-helper-settle".into())
            .spawn(move || {
                std::thread::sleep(SETTLE); // sync-ok: a worker waits for the service to start
                post(TempMsg::Facts(Facts::read(&*os)));
            });
    }
}

/// The real Windows calls.
#[cfg(windows)]
pub struct RealHelperOs;

#[cfg(windows)]
impl HelperOs for RealHelperOs {
    fn supported(&self) -> bool {
        flare_temp_helper::cpu::this_plan().is_some()
    }

    fn record(&self) -> Option<Record> {
        flare_temp_helper::win::install::read_record()
    }

    fn pawnio_current(&self) -> bool {
        flare_temp_helper::win::install::pawnio_version()
            .is_some_and(|v| flare_temp_helper::pins::pawnio_current(&v))
    }

    fn reach(&self) -> Reach {
        use flare_temp_helper::win::client::{ReadError, read};
        match read(std::time::Duration::from_millis(300)) {
            Ok(f) => Reach::Frame {
                status: f.status,
                version: f.helper_version,
            },
            Err(ReadError::Absent) => Reach::Absent,
            Err(_) => Reach::NotHelper,
        }
    }

    fn download_pawnio(&self, to: &Path) -> Result<(), String> {
        use std::io::Write;
        // Redirects are followed (GitHub sends release assets to its download host), https only; whatever arrives is
        // judged by its size and SHA-256 against the pin before it is written.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .into();
        let mut resp = agent // sync-ok: the install worker
            .get(flare_temp_helper::pins::PAWNIO_SETUP_URL)
            .call()
            .map_err(|e| e.to_string())?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(flare_temp_helper::pins::PAWNIO_SETUP_MAX)
            .read_to_vec() // sync-ok: the install worker
            .map_err(|e| e.to_string())?;
        if !flare_temp_helper::pins::setup_ok(&bytes) {
            return Err("not the pinned PawnIO installer".into());
        }
        let mut f = std::fs::OpenOptions::new() // sync-ok: the install worker
            .write(true)
            .create_new(true)
            .open(to)
            .map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string()) // sync-ok: the install worker
    }

    fn run_helper(&self, args: &str) -> Ran {
        use flare_temp_helper::win::elevate::{Elevated, run_elevated};
        let Some(exe) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(flare_temp_helper::EXE_NAME)))
            .filter(|p| p.is_file())
        else {
            return Ran::Failed("flare-temp-helper.exe is not beside Flare".into());
        };
        match run_elevated(&exe, args) {
            Elevated::Exit(c) => Ran::Exit(c),
            Elevated::Declined => Ran::Declined,
            Elevated::Failed(s) => Ran::Failed(s),
        }
    }

    fn scratch(&self) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        std::env::temp_dir().join(format!(
            "flare-PawnIO_setup-{}-{nanos}.exe",
            std::process::id()
        ))
    }
}

/// The helper's OS calls for this run: the real ones on Windows, none under `--e2e` or elsewhere.
pub fn os_for(e2e: bool) -> Arc<dyn HelperOs> {
    #[cfg(windows)]
    if !e2e {
        return Arc::new(RealHelperOs);
    }
    let _ = e2e;
    Arc::new(NoHelperOs)
}

#[cfg(test)]
mod tests;
