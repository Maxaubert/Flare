//! The order of `--install` and `--uninstall` and what they record, against a [`Sys`] (pure; the Windows one is
//! `win::install::WinSys`, the tests use a fake). The exit codes are in `exit.rs`.
//!
//! Rule 1483: PawnIO counts as Flare's (`InstalledPawnIO` 1) only when this install found none and installed it. An
//! existing PawnIO of 2.2.0 or newer is left alone; an older one is updated by the same installer and still is not
//! Flare's. A later run never turns an existing 1 into 0. Remove takes PawnIO away only when the record says 1 and
//! the person ticked it.

use std::path::Path;

use crate::exit::{self, NO_PAWNIO_FILE, PAWNIO_HASH, RESTART, step};

/// The registry record (`HKLM\SOFTWARE\Flare\TempHelper`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub version: u16,
    /// Flare installed PawnIO (rule 1483).
    pub installed_pawnio: bool,
    /// PawnIO's installer asked for a restart; the service clears it once the driver opens.
    pub restart_pending: bool,
}

/// Why PawnIO's installer was not run, or did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PawnIoFail {
    /// The file is not the pinned installer (size or SHA-256), checked after the copy into the admin-only folder.
    Hash,
    /// Anything else (copy, start, wait).
    Other(String),
}

/// What the elevated modes do to Windows.
pub trait Sys {
    /// Stops the service when it exists and runs (an update replaces its exe).
    fn stop_service(&mut self) -> Result<(), String>;
    /// Copies this exe into the admin-only folder under Program Files and checks the folder's and the file's ACL.
    fn copy_self(&mut self) -> Result<(), String>;
    /// PawnIO's installed `DisplayVersion`, if any.
    fn pawnio_version(&self) -> Option<String>;
    /// Copies `file` into the admin-only folder, checks it against the pin there, runs it silently and waits:
    /// its exit code.
    fn install_pawnio(&mut self, file: &Path) -> Result<u32, PawnIoFail>;
    /// Creates the service, or points the existing one at the new exe.
    fn create_service(&mut self) -> Result<(), String>;
    fn record(&self) -> Option<Record>;
    fn write_record(&mut self, r: Record) -> Result<(), String>;
    fn write_apps_entry(&mut self) -> Result<(), String>;
    fn start_service(&mut self) -> Result<(), String>;
    /// Stops and deletes the service (fine when there is none).
    fn delete_service(&mut self) -> Result<(), String>;
    fn remove_apps_entry(&mut self) -> Result<(), String>;
    /// Runs PawnIO's own silent uninstaller: its exit code.
    fn uninstall_pawnio(&mut self) -> Result<u32, String>;
    fn remove_record(&mut self) -> Result<(), String>;
    fn remove_files(&mut self) -> Result<(), String>;
}

/// `--install [--pawnio <file>]`: the exit code.
pub fn install(sys: &mut dyn Sys, pawnio_file: Option<&Path>) -> u32 {
    if sys.stop_service().and_then(|()| sys.copy_self()).is_err() {
        return step(1);
    }
    let prior = sys.record().unwrap_or_default();
    let found = sys.pawnio_version();
    let mut restart = false;
    let mut ours = prior.installed_pawnio;
    if !found.as_deref().is_some_and(crate::pins::pawnio_current) {
        // The file is used only when the elevated process itself found PawnIO missing or old.
        let Some(file) = pawnio_file else {
            return NO_PAWNIO_FILE;
        };
        match sys.install_pawnio(file) {
            Ok(0) => {}
            Ok(RESTART) => restart = true,
            Ok(_) | Err(PawnIoFail::Other(_)) => return step(2),
            Err(PawnIoFail::Hash) => return PAWNIO_HASH,
        }
        // Flare's only when there was none before; an update of another app's PawnIO stays theirs.
        ours |= found.is_none();
    }
    if sys.create_service().is_err() {
        return step(3);
    }
    let rec = Record {
        version: crate::HELPER_VERSION,
        installed_pawnio: ours,
        restart_pending: restart || prior.restart_pending,
    };
    if sys.write_record(rec).is_err() {
        return step(4);
    }
    if sys.write_apps_entry().is_err() {
        return step(5);
    }
    if sys.start_service().is_err() {
        return step(6);
    }
    if restart { RESTART } else { 0 }
}

/// `--uninstall [--remove-pawnio]`: the exit code.
pub fn uninstall(sys: &mut dyn Sys, remove_pawnio: bool) -> u32 {
    if sys.delete_service().is_err() {
        return step(1);
    }
    if sys.remove_apps_entry().is_err() {
        return step(2);
    }
    let rec = sys.record().unwrap_or_default();
    let mut restart = false;
    if remove_pawnio && rec.installed_pawnio {
        match sys.uninstall_pawnio() {
            Ok(0) => {}
            Ok(RESTART) => restart = true,
            _ => return step(3),
        }
    }
    if sys.remove_record().is_err() {
        return step(4);
    }
    if sys.remove_files().is_err() {
        return step(5);
    }
    if restart { exit::RESTART } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake machine: what is there, what each call answers, and what was done.
    #[derive(Default)]
    struct Fake {
        pawnio: Option<String>,
        record: Option<Record>,
        setup_answer: Option<Result<u32, PawnIoFail>>,
        uninstall_answer: Option<u32>,
        fail: Option<&'static str>,
        did: Vec<String>,
    }

    impl Fake {
        fn go(&mut self, what: &'static str) -> Result<(), String> {
            self.did.push(what.into());
            if self.fail == Some(what) {
                Err(what.into())
            } else {
                Ok(())
            }
        }
    }

    impl Sys for Fake {
        fn stop_service(&mut self) -> Result<(), String> {
            self.go("stop")
        }
        fn copy_self(&mut self) -> Result<(), String> {
            self.go("copy")
        }
        fn pawnio_version(&self) -> Option<String> {
            self.pawnio.clone()
        }
        fn install_pawnio(&mut self, file: &Path) -> Result<u32, PawnIoFail> {
            self.did.push(format!("pawnio {}", file.display()));
            let a = self.setup_answer.clone().unwrap_or(Ok(0));
            if matches!(a, Ok(0 | 3010)) {
                self.pawnio = Some("2.2.0.0".into());
            }
            a
        }
        fn create_service(&mut self) -> Result<(), String> {
            self.go("service")
        }
        fn record(&self) -> Option<Record> {
            self.record
        }
        fn write_record(&mut self, r: Record) -> Result<(), String> {
            self.go("record")?;
            self.record = Some(r);
            Ok(())
        }
        fn write_apps_entry(&mut self) -> Result<(), String> {
            self.go("apps")
        }
        fn start_service(&mut self) -> Result<(), String> {
            self.go("start")
        }
        fn delete_service(&mut self) -> Result<(), String> {
            self.go("delete")
        }
        fn remove_apps_entry(&mut self) -> Result<(), String> {
            self.go("unapps")
        }
        fn uninstall_pawnio(&mut self) -> Result<u32, String> {
            self.did.push("unpawnio".into());
            self.pawnio = None;
            Ok(self.uninstall_answer.unwrap_or(0))
        }
        fn remove_record(&mut self) -> Result<(), String> {
            self.go("unrecord")?;
            self.record = None;
            Ok(())
        }
        fn remove_files(&mut self) -> Result<(), String> {
            self.go("unfiles")
        }
    }

    fn file() -> &'static Path {
        Path::new("C:\\Users\\me\\AppData\\Local\\Temp\\PawnIO_setup.exe")
    }

    /// Max's PC: PawnIO 2.2.0 already there. Nothing is downloaded or installed, and it is not Flare's.
    #[test]
    fn an_existing_pawnio_is_kept_and_not_counted_as_flares() {
        let mut f = Fake {
            pawnio: Some("2.2.0.0".into()),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, None), 0);
        assert_eq!(
            f.did,
            vec!["stop", "copy", "service", "record", "apps", "start"]
        );
        assert!(!f.record.unwrap().installed_pawnio);
        // A file handed over anyway is ignored: the elevated process judges for itself.
        let mut f = Fake {
            pawnio: Some("2.2.0.0".into()),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, Some(file())), 0);
        assert!(!f.did.iter().any(|d| d.starts_with("pawnio")));
    }

    #[test]
    fn a_pc_without_pawnio_installs_it_and_records_it_as_flares() {
        let mut f = Fake::default();
        assert_eq!(install(&mut f, Some(file())), 0);
        assert!(f.did.iter().any(|d| d.starts_with("pawnio ")));
        assert!(f.record.unwrap().installed_pawnio);
        // A later Update helper finds PawnIO present and keeps the 1.
        assert_eq!(install(&mut f, None), 0);
        assert!(
            f.record.unwrap().installed_pawnio,
            "a re-run never turns 1 into 0"
        );
    }

    #[test]
    fn an_older_pawnio_is_updated_but_stays_someone_elses() {
        let mut f = Fake {
            pawnio: Some("2.0.1".into()),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, Some(file())), 0);
        assert!(!f.record.unwrap().installed_pawnio);
    }

    #[test]
    fn pawnio_needed_without_a_good_file_stops_before_the_service() {
        let mut f = Fake::default();
        assert_eq!(install(&mut f, None), NO_PAWNIO_FILE);
        assert!(!f.did.contains(&"service".to_string()));
        let mut f = Fake {
            setup_answer: Some(Err(PawnIoFail::Hash)),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, Some(file())), PAWNIO_HASH);
        assert!(
            !f.did.contains(&"service".to_string()),
            "nothing after a wrong hash"
        );
        assert_eq!(f.record, None);
        let mut f = Fake {
            setup_answer: Some(Ok(1603)),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, Some(file())), step(2));
    }

    #[test]
    fn a_restart_from_pawnio_is_recorded_and_reported() {
        let mut f = Fake {
            setup_answer: Some(Ok(3010)),
            ..Fake::default()
        };
        assert_eq!(install(&mut f, Some(file())), RESTART);
        let r = f.record.unwrap();
        assert!(r.restart_pending && r.installed_pawnio);
        assert!(
            f.did.contains(&"start".to_string()),
            "the service starts and waits for the driver"
        );
    }

    #[test]
    fn each_failed_step_has_its_code() {
        for (what, code) in [
            ("copy", step(1)),
            ("service", step(3)),
            ("record", step(4)),
            ("apps", step(5)),
            ("start", step(6)),
        ] {
            let mut f = Fake {
                pawnio: Some("2.2.0.0".into()),
                fail: Some(what),
                ..Fake::default()
            };
            assert_eq!(install(&mut f, None), code, "{what}");
        }
    }

    /// Rule 1483: Remove takes PawnIO only when Flare installed it and the box was ticked.
    #[test]
    fn remove_takes_pawnio_only_when_flare_installed_it_and_it_was_ticked() {
        let flares = Record {
            version: 100,
            installed_pawnio: true,
            restart_pending: false,
        };
        let mut f = Fake {
            pawnio: Some("2.2.0.0".into()),
            record: Some(flares),
            ..Fake::default()
        };
        assert_eq!(uninstall(&mut f, false), 0);
        assert!(!f.did.contains(&"unpawnio".to_string()), "not ticked");
        assert_eq!(f.did, vec!["delete", "unapps", "unrecord", "unfiles"]);
        let mut f = Fake {
            record: Some(flares),
            ..Fake::default()
        };
        assert_eq!(uninstall(&mut f, true), 0);
        assert!(f.did.contains(&"unpawnio".to_string()));
        // Someone else's PawnIO (Max's PC): the tick changes nothing.
        let mut f = Fake {
            pawnio: Some("2.2.0.0".into()),
            record: Some(Record {
                installed_pawnio: false,
                ..flares
            }),
            ..Fake::default()
        };
        assert_eq!(uninstall(&mut f, true), 0);
        assert!(!f.did.contains(&"unpawnio".to_string()));
        assert!(f.pawnio.is_some());
        // No record at all: nothing of PawnIO is touched.
        let mut f = Fake::default();
        assert_eq!(uninstall(&mut f, true), 0);
        assert!(!f.did.contains(&"unpawnio".to_string()));
        // PawnIO's uninstaller asking for a restart is passed on.
        let mut f = Fake {
            record: Some(flares),
            uninstall_answer: Some(3010),
            ..Fake::default()
        };
        assert_eq!(uninstall(&mut f, true), RESTART);
        let mut f = Fake {
            record: Some(flares),
            uninstall_answer: Some(5),
            ..Fake::default()
        };
        assert_eq!(uninstall(&mut f, true), step(3));
    }
}
