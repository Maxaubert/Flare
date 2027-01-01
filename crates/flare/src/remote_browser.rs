//! The web panel of a remote tab uses the linked computer's own browsers (`flare_web::remote`, `web_ctl::remote`): the
//! one switch for it, and the deleting of the browsers' folders of a computer that was removed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flare_surfaces::hostproxy::Side;
use flare_web::remote::{Computer, waste};

use crate::host_tunnels::computer;
use crate::machines::{Machine, list_lock, sure_machines};

/// Remote tabs use the linked computer's browser. The owner knows two points and took both (2027-01-01): the door that
/// ssh opens on this PC's loopback answers any program here while a page is open, and passkeys stay on.
const WANTED: bool = true;

/// Only Windows has these browsers: a Mac keeps the Preview through a tunnel, whatever is wanted.
fn usable(wanted: bool, windows: bool) -> bool {
    wanted && windows
}

/// The switch. Where it is off (a Mac, and under `--e2e`, which never runs ssh) a remote tab's Preview goes through a
/// tunnel, and a page is the person's own browser's.
pub fn on() -> bool {
    usable(WANTED, cfg!(windows))
}

/// How long a removed computer's folders are tried. A browser's processes end seconds after its last page closed; what
/// Flare keeps of it for 30 s (rule 1788) holds no file, and is well over by then.
pub const DELETE_FOR: Duration = Duration::from_secs(90);
const TRY_EVERY: Duration = Duration::from_millis(500);

/// Where the folders are, and the list that says whose may stay.
#[derive(Clone, Debug)]
pub struct Folders {
    /// The web panel's folder, each place it can be in. The computers' folders are beside it.
    pub web: Vec<PathBuf>,
    /// `machines.json`.
    pub machines: PathBuf,
}

impl Folders {
    /// BLOCKING. The computers in the list; None when it cannot be read whole, is blank or is not there: then nobody knows
    /// what may go, and nothing does.
    fn listed(&self) -> Option<HashSet<Computer>> {
        let _one = list_lock();
        match sure_machines(&self.machines) {
            Ok(list) => Some(list.iter().map(name_of).collect()),
            Err(e) => {
                log::warn!(
                    "no browser folder of a linked computer is deleted, machines.json does not say whose: {e}"
                );
                None
            }
        }
    }

    /// BLOCKING, for [`DELETE_FOR`] at most: a worker's call. Deletes the folders of computers that were removed, each
    /// once its browser ended. One that is still, or again, in the list keeps its own. What is left goes at the next
    /// start ([`Folders::sweep`]).
    pub fn delete(&self, gone: &[(String, String)], time: Duration) {
        let Some(listed) = self.listed() else { return };
        let mut left: Vec<PathBuf> = gone
            .iter()
            .map(|(id, who)| Computer::new(id, who))
            .filter(|c| !listed.contains(c))
            .flat_map(|c| {
                let both = [Side::Host, Side::Public];
                (self.web.iter()).flat_map(move |web| both.map(|s| c.folder(web, s)))
            })
            .collect();
        let until = Instant::now() + time;
        loop {
            left.retain(|f| delete_folder(f).is_err());
            if left.is_empty() {
                return;
            }
            if Instant::now() >= until {
                log::warn!(
                    "{} browser folders of a removed computer are in use; they go at the next start",
                    left.len()
                );
                return;
            }
            std::thread::sleep(TRY_EVERY); // sync-ok: a worker's call
        }
    }

    /// BLOCKING, once at the start: a worker's call. Deletes the folders of every computer that is not in the list.
    pub fn sweep(&self) {
        // The folders first: a computer that is added meanwhile makes its own later, and is in the list by then.
        let found: Vec<(PathBuf, Computer, bool)> =
            (self.web.iter()).flat_map(|web| beside(web)).collect();
        if found.is_empty() {
            return;
        }
        let Some(listed) = self.listed() else { return };
        for (folder, who, going) in found {
            let gone = match (going, listed.contains(&who)) {
                (true, _) => remove(&folder),
                (false, true) => continue,
                (false, false) => delete_folder(&folder),
            };
            if let Err(e) = gone {
                log::info!("a browser folder of a removed computer stays for now: {e}");
            }
        }
    }
}

fn name_of(m: &Machine) -> Computer {
    let (id, who) = computer(m);
    Computer::new(&id, &who)
}

/// The computers' folders beside the web panel's folder `web`, and whether each only waits to be deleted.
fn beside(web: &Path) -> Vec<(PathBuf, Computer, bool)> {
    // sync-ok: a worker's call
    let Some(all) = web.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    all.flatten()
        .filter_map(|e| {
            let (who, going) = Computer::of_folder(web, e.file_name().to_str()?)?;
            Some((e.path(), who, going))
        })
        .collect()
}

/// Deletes one computer's folder, or fails with nothing of it deleted while its browser is there: the folder is renamed
/// first, which Windows refuses while a file in it is open.
fn delete_folder(folder: &Path) -> std::io::Result<()> {
    let going = waste(folder);
    remove(&going)?;
    if !is_folder(folder) {
        return Ok(());
    }
    std::fs::rename(folder, &going)?; // sync-ok: a worker's call
    remove(&going)
}

/// A folder of its own: a link to a folder elsewhere is none, and is left alone.
fn is_folder(path: &Path) -> bool {
    // sync-ok: a worker's call
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn remove(path: &Path) -> std::io::Result<()> {
    if is_folder(path) {
        std::fs::remove_dir_all(path)?; // sync-ok: a worker's call
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machines::machines_json;

    #[test]
    fn the_switch_is_on_for_windows_and_never_where_there_is_no_such_browser() {
        assert_eq!(on(), cfg!(windows));
        assert!(!usable(true, false), "a Mac keeps the tunnel");
        assert!(!usable(false, true));
        assert!(usable(true, true));
    }

    fn machine(id: &str, key: &str) -> Machine {
        Machine {
            id: id.into(),
            name: id.into(),
            ssh: id.into(),
            host_key: Some(key.into()),
            ..Machine::default()
        }
    }

    /// A profile with a list of computers and a folder with a file in it for each name.
    struct Place {
        dir: tempfile::TempDir,
        folders: Folders,
    }

    impl Place {
        fn new(listed: &[Machine]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folders = Folders {
                web: vec![
                    dir.path().join("new").join("WebView2"),
                    dir.path().join("old").join("WebView2"),
                ],
                machines: dir.path().join("machines.json"),
            };
            std::fs::write(&folders.machines, machines_json(listed)).unwrap();
            Self { dir, folders }
        }

        fn fill(&self, path: &Path) {
            std::fs::create_dir_all(path.join("EBWebView")).unwrap();
            std::fs::write(path.join("EBWebView").join("Cookies"), b"x").unwrap();
        }

        /// The folders of `m`, in both places.
        fn of(&self, m: &Machine) -> Vec<PathBuf> {
            let c = name_of(m);
            (self.folders.web.iter())
                .flat_map(|w| [Side::Host, Side::Public].map(|s| c.folder(w, s)))
                .collect()
        }

        /// Everything beside the web panel's folder that is no folder of a linked computer.
        fn others(&self) -> Vec<PathBuf> {
            let web = &self.folders.web[0];
            let p = web.parent().unwrap();
            [
                "WebView2",
                "WebView2-app",
                "WebView2-remote-notes",
                "apps",
                "WebView2-remote-0123456789abcdef0123456789abcdef-old",
            ]
            .iter()
            .map(|n| p.join(n))
            .collect()
        }
    }

    #[test]
    fn a_removed_computers_folders_go_and_nothing_else() {
        let (studio, office) = (machine("studio", "KeyA"), machine("office", "KeyB"));
        let p = Place::new(std::slice::from_ref(&office));
        let (gone, kept) = (p.of(&studio), [p.of(&office), p.others()].concat());
        for f in gone.iter().chain(&kept) {
            p.fill(f);
        }
        // A folder that an earlier try had renamed goes too.
        p.fill(&waste(&gone[0]));
        let keys = [computer(&studio), computer(&office)];
        p.folders.delete(&keys, Duration::ZERO);
        for f in &gone {
            assert!(!f.exists() && !waste(f).exists(), "{f:?}");
        }
        for f in &kept {
            assert!(f.join("EBWebView").join("Cookies").exists(), "{f:?}");
        }
    }

    #[test]
    fn the_start_sweeps_what_is_left_and_keeps_the_computers_in_the_list() {
        let studio = machine("studio", "KeyA");
        let (old_key, mut by_name) = (machine("studio", "KeyB"), machine("attic", ""));
        by_name.host_key = None;
        let p = Place::new(&[studio.clone(), by_name.clone()]);
        let gone = p.of(&old_key);
        let kept = [p.of(&studio), p.of(&by_name), p.others()].concat();
        for f in gone.iter().chain(&kept) {
            p.fill(f);
        }
        p.fill(&waste(&kept[0]));
        p.folders.sweep();
        assert!(gone.iter().all(|f| !f.exists() && !waste(f).exists()));
        assert!(!waste(&kept[0]).exists());
        for f in &kept {
            assert!(f.join("EBWebView").join("Cookies").exists(), "{f:?}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_or_is_not_there_deletes_nothing() {
        let studio = machine("studio", "KeyA");
        let p = Place::new(&[]);
        for f in p.of(&studio) {
            p.fill(&f);
        }
        let all_there = || p.of(&studio).iter().all(|f| f.exists());
        for text in [
            "",
            " \n",
            "\u{feff}",
            "{",
            "{}",
            r#"{"machines":[{"id":7}]}"#,
        ] {
            std::fs::write(&p.folders.machines, text).unwrap();
            p.folders.sweep();
            p.folders.delete(&[computer(&studio)], Duration::ZERO);
            assert!(all_there(), "{text:?}");
        }
        std::fs::remove_file(&p.folders.machines).unwrap();
        p.folders.sweep();
        p.folders.delete(&[computer(&studio)], Duration::ZERO);
        assert!(all_there());
        std::fs::write(&p.folders.machines, machines_json(&[])).unwrap();
        p.folders.sweep();
        assert!(p.of(&studio).iter().all(|f| !f.exists()));
        assert!(p.dir.path().exists());
    }

    /// Windows renames no folder with an open file in it, which is how a browser that still runs is noticed.
    #[cfg(windows)]
    #[test]
    fn a_folder_in_use_stays_whole_until_its_browser_ended() {
        let studio = machine("studio", "KeyA");
        let p = Place::new(&[]);
        let folder = p.of(&studio).remove(0);
        p.fill(&folder);
        let file = folder.join("EBWebView").join("Cookies");
        let held = std::fs::File::open(&file).unwrap();
        p.folders.delete(&[computer(&studio)], Duration::ZERO);
        assert!(file.exists(), "nothing of it went");
        let (folders, key) = (p.folders.clone(), computer(&studio));
        let worker = std::thread::spawn(move || folders.delete(&[key], Duration::from_secs(20)));
        std::thread::sleep(Duration::from_millis(50));
        drop(held);
        worker.join().unwrap();
        assert!(!folder.exists() && !waste(&folder).exists());
    }
}
