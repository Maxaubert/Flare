//! The places a file manager keeps at its side: on Windows the folders pinned in Explorer's Quick access, in the
//! person's order, then the drives. On macOS the usual folders of the home, then the volumes: whether Finder's own
//! sidebar can be read without a permission question is not known, so it is not read.
//!
//! Everything here can wait on a drive that is gone, so [`here`] works on threads of its own and answers within a time
//! limit with what it has by then. A pinned folder is never looked at: its name and its path are what the shell keeps.
//! No path or name is logged.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long [`here`] waits on this computer. Explorer's list takes about a third of a second.
pub const LIMIT: Duration = Duration::from_secs(3);

/// What a place is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Folder,
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Drive,
    NetworkDrive,
}

impl PlaceKind {
    pub const ALL: [PlaceKind; 10] = [
        PlaceKind::Folder,
        PlaceKind::Home,
        PlaceKind::Desktop,
        PlaceKind::Documents,
        PlaceKind::Downloads,
        PlaceKind::Pictures,
        PlaceKind::Music,
        PlaceKind::Videos,
        PlaceKind::Drive,
        PlaceKind::NetworkDrive,
    ];

    /// Its word between two computers.
    pub fn word(self) -> &'static str {
        match self {
            PlaceKind::Folder => "folder",
            PlaceKind::Home => "home",
            PlaceKind::Desktop => "desktop",
            PlaceKind::Documents => "documents",
            PlaceKind::Downloads => "downloads",
            PlaceKind::Pictures => "pictures",
            PlaceKind::Music => "music",
            PlaceKind::Videos => "videos",
            PlaceKind::Drive => "drive",
            PlaceKind::NetworkDrive => "network-drive",
        }
    }

    /// The kind of a word; a word this Flare does not know is a plain folder.
    pub fn parse(word: &str) -> PlaceKind {
        PlaceKind::ALL
            .into_iter()
            .find(|k| k.word() == word)
            .unwrap_or(PlaceKind::Folder)
    }

    pub fn is_drive(self) -> bool {
        matches!(self, PlaceKind::Drive | PlaceKind::NetworkDrive)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub path: String,
    pub kind: PlaceKind,
}

impl Place {
    pub fn is_drive(&self) -> bool {
        matches!(self.kind, PlaceKind::Drive | PlaceKind::NetworkDrive)
    }
}

/// A part of the list says what it has, and says it again when it knows more.
type Work = fn(&dyn Fn(Vec<Place>));

#[derive(Default)]
struct Look {
    running: bool,
    /// What the newest look that said something said last.
    list: Option<Vec<Place>>,
}

/// One part of the list. Its looks never overlap: a dead drive holds one thread, never one more for each time the list
/// is asked for, and who asks meanwhile waits for the look under way and takes its answer.
struct Part {
    look: Mutex<Look>,
    over: Condvar,
}

impl Part {
    const fn new() -> Part {
        Part {
            look: Mutex::new(Look {
                running: false,
                list: None,
            }),
            over: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Look> {
        self.look.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a look on a thread of its own when none is under way.
    fn start(&'static self, work: Work) {
        struct Over(&'static Part);
        impl Drop for Over {
            fn drop(&mut self) {
                self.0.lock().running = false;
                self.0.over.notify_all();
            }
        }
        let mut look = self.lock();
        if std::mem::replace(&mut look.running, true) {
            return;
        }
        drop(look);
        let over = Over(self);
        // Without a thread the look is over at once: `over` goes with the closure.
        let _ = std::thread::Builder::new()
            .name("flare-places".into())
            .spawn(move || {
                // The whole of it moves in here: its drop says that the look is over.
                let over: Over = over;
                work(&|places| over.0.lock().list = Some(places));
            });
    }

    /// Waits until the look is over or the time runs out: what it said last by then.
    fn answer_by(&self, end: Instant) -> Option<Vec<Place>> {
        let left = end.saturating_duration_since(Instant::now());
        // sync-ok: the places' caller is a worker, and the wait ends with its time limit
        let (look, out) = (self.over)
            .wait_timeout_while(self.lock(), left, |l| l.running)
            .unwrap_or_else(PoisonError::into_inner);
        if out.timed_out() {
            log::info!("places: a part of the list did not answer in time");
        }
        look.list.clone()
    }
}

static PINS: Part = Part::new();
static DRIVES: Part = Part::new();

/// BLOCKING, at most `limit`: a worker's call. The places of this computer now. Without the pinned folders (no answer
/// in time) the usual ones stand in their place; a drive that does not answer keeps its letter.
pub fn here(limit: Duration) -> Vec<Place> {
    let end = Instant::now() + limit;
    PINS.start(pinned);
    DRIVES.start(drives);
    gather(&PINS, &DRIVES, usual, end)
}

fn gather(pins: &Part, drives: &Part, usual: fn() -> Vec<Place>, end: Instant) -> Vec<Place> {
    let mut all = pins.answer_by(end).unwrap_or_else(usual);
    all.extend(drives.answer_by(end).unwrap_or_default());
    all
}

/// The last part of a path, or the path when it has none.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

fn folder(path: PathBuf, kind: PlaceKind) -> Place {
    Place {
        name: name_of(&path),
        path: path.to_string_lossy().into_owned(),
        kind,
    }
}

#[cfg(windows)]
use win::{drives, pinned, usual};

#[cfg(windows)]
mod win {
    use super::{Place, PlaceKind, folder};
    use std::path::PathBuf;

    use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::SystemServices::{SFGAO_FLAGS, SFGAO_FOLDER, SFGAO_STREAM};
    use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
        FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos, IEnumShellItems, IShellItem,
        IShellItem2, KF_FLAG_DONT_VERIFY, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN,
        SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    };
    use windows::core::{GUID, Interface, PWSTR, w};
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode,
    };

    /// Explorer never shows so many pins; a broken list ends here.
    const PINS_MAX: usize = 64;

    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const REMOTE: u32 = 4;
    const DISC: u32 = 5;
    const RAM_DISK: u32 = 6;

    /// COM on this thread, closed again when this call opened it.
    struct Com(bool);

    impl Com {
        fn open() -> Option<Com> {
            // SAFETY: COM init on this thread; a mode set before is fine.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            (hr.is_ok() || hr == RPC_E_CHANGED_MODE).then_some(Com(hr.is_ok()))
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances the successful CoInitializeEx of `open` on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Text the shell gave out, copied and freed.
    fn taken(p: PWSTR) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: a NUL-ended string from COM's task memory, copied and then freed once here.
        unsafe {
            let text = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            text.filter(|t| !t.is_empty())
        }
    }

    /// Where Windows keeps a known folder. The folder itself is not looked at.
    fn known(id: &GUID) -> Option<PathBuf> {
        // SAFETY: the shell gives out a string, which `taken` frees.
        let p = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None) }.ok()?;
        taken(p).map(PathBuf::from)
    }

    fn known_kinds() -> Vec<(PathBuf, PlaceKind)> {
        [
            (&FOLDERID_Desktop, PlaceKind::Desktop),
            (&FOLDERID_Documents, PlaceKind::Documents),
            (&FOLDERID_Downloads, PlaceKind::Downloads),
            (&FOLDERID_Pictures, PlaceKind::Pictures),
            (&FOLDERID_Music, PlaceKind::Music),
            (&FOLDERID_Videos, PlaceKind::Videos),
            (&FOLDERID_Profile, PlaceKind::Home),
        ]
        .into_iter()
        .filter_map(|(id, kind)| Some((known(id)?, kind)))
        .collect()
    }

    /// The folders that stand in for the pinned ones when Explorer's list cannot be read.
    pub(super) fn usual() -> Vec<Place> {
        known_kinds()
            .into_iter()
            .filter(|(_, k)| {
                matches!(
                    k,
                    PlaceKind::Desktop
                        | PlaceKind::Documents
                        | PlaceKind::Downloads
                        | PlaceKind::Home
                )
            })
            .map(|(path, kind)| folder(path, kind))
            .collect()
    }

    /// Explorer's Quick access: the pinned folders only, in their order, by the names Explorer shows.
    pub(super) fn pinned(say: &dyn Fn(Vec<Place>)) {
        let Some(_com) = Com::open() else {
            return;
        };
        if let Err(e) = read_pins(say) {
            log::info!("places: Quick access not read: {:#010x}", e.code().0);
        }
    }

    /// Sends the list again with each pin, so one that hangs keeps those before it.
    fn read_pins(say: &dyn Fn(Vec<Place>)) -> windows::core::Result<()> {
        let kinds = known_kinds();
        let mut out = Vec::new();
        let mut is_pinned = PROPERTYKEY::default();
        // SAFETY: COM is open on this thread (`pinned`), the strings are static and NUL-ended, and every out-pointer is
        // a local. The interfaces are released when they go out of scope, before COM closes.
        unsafe {
            PSGetPropertyKeyFromName(w!("System.Home.IsPinned"), &mut is_pinned)?;
            let home: IShellItem = SHCreateItemFromParsingName(
                w!("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}"),
                None,
            )?;
            let items: IEnumShellItems = home.BindToHandler(None, &BHID_EnumItems)?;
            while out.len() < PINS_MAX {
                let mut next = [None];
                let mut got = 0;
                items.Next(&mut next, Some(&mut got))?;
                let Some(item) = next[0].take().filter(|_| got == 1) else {
                    break;
                };
                let pinned = item
                    .cast::<IShellItem2>()
                    .and_then(|i| i.GetBool(&is_pinned))
                    .is_ok_and(|b| b.as_bool());
                if !pinned || !is_folder(&item) {
                    continue;
                }
                let text = |form: SIGDN| item.GetDisplayName(form).ok().and_then(taken);
                let Some(path) = text(SIGDN_FILESYSPATH).map(PathBuf::from) else {
                    continue; // a place with no path of its own, a phone for one
                };
                let kind = kinds
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map_or(PlaceKind::Folder, |(_, k)| *k);
                let mut place = folder(path, kind);
                if let Some(name) = text(SIGDN_NORMALDISPLAY) {
                    place.name = name;
                }
                out.push(place);
                say(out.clone());
            }
        }
        say(out);
        Ok(())
    }

    /// A folder, not a file and not a zip (which is both a folder and a file to the shell).
    fn is_folder(item: &IShellItem) -> bool {
        let ask = SFGAO_FLAGS(SFGAO_FOLDER.0 | SFGAO_STREAM.0);
        // SAFETY: a live interface on the thread that made it. S_FALSE (not all of them) is an answer too.
        let have = unsafe { item.GetAttributes(ask) };
        have.is_ok_and(|a| a.0 & ask.0 == SFGAO_FOLDER.0)
    }

    /// The drives by letter. First with no drive looked at, then again with the names of those that answer.
    pub(super) fn drives(say: &dyn Fn(Vec<Place>)) {
        // SAFETY: a drive with no disk in it must not ask the person for one; this thread only, and it ends here.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) };
        // SAFETY: no arguments.
        let mask = unsafe { GetLogicalDrives() };
        let found: Vec<(char, u32)> = (0..26u8)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| (char::from(b'A' + i), i))
            .map(|(letter, _)| (letter, type_of(letter)))
            .collect();
        let sure = found
            .iter()
            .filter_map(|&(letter, kind)| drive(letter, kind, None))
            .collect();
        say(sure);
        let named = found
            .iter()
            .filter_map(|&(letter, kind)| {
                // A network drive that is gone would hold this up for long: it keeps its plain name.
                let label = (kind != REMOTE).then(|| label_of(letter)).flatten();
                drive(letter, kind, label)
            })
            .collect();
        say(named);
    }

    fn root(letter: char) -> [u16; 4] {
        [letter as u16, u16::from(b':'), u16::from(b'\\'), 0]
    }

    fn type_of(letter: char) -> u32 {
        // SAFETY: a NUL-ended wide string that outlives the call.
        unsafe { GetDriveTypeW(root(letter).as_ptr()) }
    }

    /// A drive's own name, which can be empty. `None` when it holds no disk or does not answer.
    fn label_of(letter: char) -> Option<String> {
        let mut name = [0u16; 64];
        let none = std::ptr::null_mut();
        // SAFETY: a NUL-ended root and a buffer with its true length, both outliving the call; the rest is not asked.
        let ok = unsafe {
            GetVolumeInformationW(
                root(letter).as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                none,
                none,
                none,
                std::ptr::null_mut(),
                0,
            )
        };
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        (ok != 0).then(|| String::from_utf16_lossy(&name[..end]))
    }

    /// A drive as Explorer names it. One that takes a disk is only there while it holds one.
    pub(super) fn drive(letter: char, kind: u32, label: Option<String>) -> Option<Place> {
        let plain = match kind {
            FIXED | RAM_DISK => "Local Disk",
            REMOTE => "Network drive",
            REMOVABLE if label.is_some() => "Removable drive",
            DISC if label.is_some() => "Disc",
            _ => return None,
        };
        let label = label.filter(|l| !l.trim().is_empty());
        Some(Place {
            name: format!("{} ({letter}:)", label.as_deref().unwrap_or(plain)),
            path: format!("{letter}:\\"),
            kind: if kind == REMOTE {
                PlaceKind::NetworkDrive
            } else {
                PlaceKind::Drive
            },
        })
    }
}

#[cfg(not(windows))]
fn pinned(say: &dyn Fn(Vec<Place>)) {
    say(usual());
}

#[cfg(not(windows))]
fn usual() -> Vec<Place> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| usual_in(Path::new(&h)))
        .unwrap_or_default()
}

#[cfg(not(windows))]
fn drives(say: &dyn Fn(Vec<Place>)) {
    say(volumes_in(Path::new("/Volumes")));
}

/// The usual folders of a home, and the home. None of them is looked at.
#[cfg(any(not(windows), test))]
fn usual_in(home: &Path) -> Vec<Place> {
    vec![
        folder(home.join("Desktop"), PlaceKind::Desktop),
        folder(home.join("Documents"), PlaceKind::Documents),
        folder(home.join("Downloads"), PlaceKind::Downloads),
        folder(home.to_path_buf(), PlaceKind::Home),
    ]
}

/// The volumes listed in `dir`, the start-up disk (a link to `/`) first. Only names are read: a server that is gone
/// would hold up any look at its volume.
#[cfg(any(not(windows), test))]
fn volumes_in(dir: &Path) -> Vec<Place> {
    // sync-ok: runs on the places' own thread
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Place> = listing
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let kind = e.file_type().ok()?;
            if name.starts_with('.') || name.starts_with("com.apple.") {
                return None;
            }
            let path = if kind.is_symlink() {
                // sync-ok: runs on the places' own thread; it reads the link and not what it points to
                std::fs::read_link(e.path())
                    .ok()
                    .filter(|to| to == Path::new("/"))?
            } else if kind.is_dir() {
                e.path()
            } else {
                return None;
            };
            Some(Place {
                name,
                path: path.to_string_lossy().into_owned(),
                kind: PlaceKind::Drive,
            })
        })
        .collect();
    out.sort_by_key(|p| (p.path != "/", p.name.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn place(name: &str) -> Place {
        folder(PathBuf::from(name), PlaceKind::Folder)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn the_kinds_words_round_trip_and_an_unknown_one_is_a_folder() {
        for k in PlaceKind::ALL {
            assert_eq!(PlaceKind::parse(k.word()), k);
        }
        assert_eq!(PlaceKind::parse("hologram"), PlaceKind::Folder);
    }

    #[test]
    fn a_part_that_hangs_leaves_what_it_said_and_the_other_part() {
        static HANGS: Part = Part::new();
        static FINE: Part = Part::new();
        static GATE: Mutex<()> = Mutex::new(());
        let shut = GATE.lock().expect("the gate");
        let hang: Work = |say| {
            say(vec![place("C")]);
            drop(GATE.lock());
            say(vec![place("Games (C:)")]);
        };
        // The second ask comes while the first look still hangs, and has the drives too.
        for _ in 0..2 {
            FINE.start(|say| say(vec![place("pin")]));
            HANGS.start(hang);
            let end = Instant::now() + Duration::from_millis(200);
            assert_eq!(
                gather(&FINE, &HANGS, Vec::new, end),
                [place("pin"), place("C")]
            );
        }
        drop(shut);
        assert_eq!(HANGS.answer_by(soon()), Some(vec![place("Games (C:)")]));
    }

    #[test]
    fn who_asks_during_a_look_waits_for_it_and_starts_no_other() {
        static PART: Part = Part::new();
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        static GATE: Mutex<()> = Mutex::new(());
        let shut = GATE.lock().expect("the gate");
        let work: Work = |say| {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            drop(GATE.lock());
            say(vec![place("C")]);
        };
        PART.start(work);
        PART.start(work);
        let other = std::thread::spawn(|| PART.answer_by(soon()));
        drop(shut);
        assert_eq!(PART.answer_by(soon()), Some(vec![place("C")]));
        assert_eq!(other.join().expect("the other"), Some(vec![place("C")]));
        assert_eq!(LOOKS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn no_pins_in_time_gives_the_usual_folders_and_an_empty_list_stays_empty() {
        static NOTHING: Part = Part::new();
        static UNPINNED: Part = Part::new();
        static NO_DRIVES: Part = Part::new();
        let usual = || vec![place("usual")];
        NOTHING.start(|_| {});
        assert_eq!(
            gather(&NOTHING, &NO_DRIVES, usual, soon()),
            [place("usual")]
        );
        UNPINNED.start(|say| say(Vec::new()));
        assert!(gather(&UNPINNED, &NO_DRIVES, usual, soon()).is_empty());
    }

    #[test]
    fn a_mac_shows_its_usual_folders_and_its_volumes() {
        let home = Path::new("/Users/me");
        let kinds: Vec<PlaceKind> = usual_in(home).iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            [
                PlaceKind::Desktop,
                PlaceKind::Documents,
                PlaceKind::Downloads,
                PlaceKind::Home
            ]
        );
        assert_eq!(usual_in(home)[3].name, "me");
        let tmp = tempfile::tempdir().expect("tmp");
        for name in [
            "work",
            "Backup",
            ".hidden",
            "com.apple.TimeMachine.localsnapshots",
        ] {
            std::fs::create_dir(tmp.path().join(name)).expect("dir");
        }
        std::fs::write(tmp.path().join("file"), "x").expect("file");
        let names: Vec<String> = volumes_in(tmp.path()).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Backup", "work"]);
        assert!(volumes_in(&tmp.path().join("gone")).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_drives_have_explorers_names_and_an_empty_one_is_left_out() {
        let name = |kind, label: Option<&str>| {
            win::drive('X', kind, label.map(str::to_string)).map(|p| (p.name, p.path, p.kind))
        };
        let of = |n: &str, k| Some((n.to_string(), "X:\\".to_string(), k));
        assert_eq!(name(3, Some("Games")), of("Games (X:)", PlaceKind::Drive));
        assert_eq!(name(3, Some("")), of("Local Disk (X:)", PlaceKind::Drive));
        assert_eq!(
            name(4, None),
            of("Network drive (X:)", PlaceKind::NetworkDrive)
        );
        assert_eq!(
            name(2, Some("")),
            of("Removable drive (X:)", PlaceKind::Drive)
        );
        assert_eq!(name(2, None), None);
        assert_eq!(name(5, None), None);
        assert_eq!(name(1, Some("x")), None);
    }

    /// This computer's own list: it comes in time and holds the drive Windows is on.
    #[cfg(windows)]
    #[test]
    fn this_computer_answers_with_its_drives() {
        let all = here(Duration::from_secs(20));
        let system = std::env::var("SystemDrive").expect("a system drive") + "\\";
        assert!(
            all.iter()
                .any(|p| p.kind == PlaceKind::Drive && p.path == system)
        );
        assert!(all.iter().all(|p| !p.name.is_empty() && !p.path.is_empty()));
        // The pins come before the drives.
        let first_drive = all.iter().position(|p| p.kind.is_drive()).expect("a drive");
        assert!(all[first_drive..].iter().all(|p| p.kind.is_drive()));
    }
}
