//! The folder window (the owner, 2026-12-26, mockup W3; rule 1282): the places, the folders and the past sessions of one
//! computer, this one or a linked one. This is its state, with no window and no disk: what is shown, where a click or a
//! key goes, and which answer is still wanted. `appctl/folder_window_glue.rs` asks and draws.
//!
//! One click goes into a folder. The folder asked for is the folder shown from that moment, so "New tab here" never opens
//! the one before it; its names come when they are listed. A folder that does not list says so in its own place and
//! nothing opens there. A linked computer's paths are joined and cut by its own rules, whatever this one is.
//!
//! The titles and the words of the sessions are here only while the window is open (`crate::past_sessions`).

use flare_tabs::sidebar_rows::PathRules;
use flare_tabs::tabs::Os;

use crate::past_sessions::{Added, PastSession, Want, Why, add_newest};
use crate::places::{Place, PlaceKind};
use crate::remote_folder::{Listing, below, child, crumbs, unreachable_line};
use crate::session_search::{Key, key_of};

/// The sessions of the folder itself, and those of the folders inside it, at most.
const OWN_MAX: usize = 50;
const INSIDE_MAX: usize = 30;
/// The most crumbs of a path: the first, a `…`, and the last ones.
const CRUMBS_SHOWN: usize = 4;
/// How long typed letters belong to one name.
const LETTERS_MS: u64 = 900;

/// Where the window is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// The home of a linked computer, which only it can name.
    Home,
    Folder(String),
    /// The computer itself: its drives stand where the folders do.
    Drives,
}

/// The parts the keys go through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Places,
    Folders,
    Sessions,
}

/// A row at the left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Side {
    /// The home, where the computer names no places.
    Home,
    Place(usize),
    Computer,
    Drive(usize),
}

/// One crumb: its words and where it goes; `None` goes nowhere (the folder shown, or the `…` for those between).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrumbView {
    pub label: String,
    pub go: Option<At>,
}

/// Why there is no folder to show: a heading and a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fail {
    pub title: String,
    pub line: String,
}

/// Pure: the places a computer has for certain, from the list of its home: the home, the usual folders that are in it,
/// and the drive it is on.
fn places_of_home(l: &Listing, rules: PathRules) -> Vec<Place> {
    const USUAL: [(&str, PlaceKind); 7] = [
        ("Desktop", PlaceKind::Desktop),
        ("Documents", PlaceKind::Documents),
        ("Downloads", PlaceKind::Downloads),
        ("Pictures", PlaceKind::Pictures),
        ("Music", PlaceKind::Music),
        ("Videos", PlaceKind::Videos),
        ("Movies", PlaceKind::Videos),
    ];
    let place = |name: &str, path: String, kind| Place {
        name: name.to_string(),
        path,
        kind,
    };
    let mut all = vec![place("Home", l.path.clone(), PlaceKind::Home)];
    for (name, kind) in USUAL {
        if l.entries.iter().any(|e| e.dir && e.name == name) {
            all.push(place(name, child(&l.path, name, rules), kind));
        }
    }
    if let Some(root) = crumbs(&l.path, rules).into_iter().next() {
        all.push(place(&root.label, root.path, PlaceKind::Drive));
    }
    all
}

pub struct FolderWindow {
    /// The linked computer's id in `machines.json`; `None` for this one.
    pub machine: Option<String>,
    /// Its name.
    pub name: String,
    kind: Option<Os>,
    /// The home folder; `None` when only the computer can name it.
    home: Option<String>,
    places: Vec<Place>,
    drives: Vec<Place>,
    /// What stands for the places of a linked computer that names none: read from the list of its home.
    guess: Vec<Place>,
    /// It named none.
    unnamed: bool,
    /// The drives are folded away under their computer.
    folded: bool,
    at: At,
    folders: Vec<String>,
    truncated: bool,
    loading: bool,
    fail: Option<Fail>,
    /// The folder the last step up came from: it is marked when the list is there.
    came: Option<String>,
    area: Area,
    marked: Option<usize>,
    letters: String,
    letters_at: u64,
    pub sessions: Sessions,
}

impl FolderWindow {
    /// The window on a linked computer, at its home.
    pub fn far(machine: &str, name: &str, kind: Option<Os>) -> FolderWindow {
        FolderWindow::new(Some(machine.to_string()), name, kind, At::Home, None)
    }

    /// The window on this computer.
    pub fn here(name: &str, start: &str, home: &str) -> FolderWindow {
        let start = At::Folder(start.to_string());
        FolderWindow::new(None, name, None, start, Some(home.to_string()))
    }

    fn new(
        machine: Option<String>,
        name: &str,
        kind: Option<Os>,
        at: At,
        home: Option<String>,
    ) -> FolderWindow {
        FolderWindow {
            machine,
            name: name.to_string(),
            kind,
            home,
            places: Vec::new(),
            drives: Vec::new(),
            guess: Vec::new(),
            unnamed: false,
            folded: false,
            at,
            folders: Vec::new(),
            truncated: false,
            loading: true,
            fail: None,
            came: None,
            area: Area::Folders,
            marked: None,
            letters: String::new(),
            letters_at: 0,
            sessions: Sessions::default(),
        }
    }

    /// The rules of the computer's paths: its system when it is known, else the path's own shape.
    pub fn rules_of(&self, path: &str) -> PathRules {
        match self.machine {
            None => PathRules::HERE,
            Some(_) => PathRules::of_host(self.kind, path),
        }
    }

    // ---- where it is ----

    /// Goes to a folder: what was shown goes at once. True when its names are to be asked for.
    pub fn go(&mut self, to: At) -> bool {
        self.came = None;
        self.at = to;
        self.ask()
    }

    /// The names of where the window is are asked for (again).
    fn ask(&mut self) -> bool {
        self.folders.clear();
        self.truncated = false;
        self.fail = None;
        self.area = Area::Folders;
        self.marked = None;
        self.letters.clear();
        self.sessions = Sessions::default();
        self.loading = self.at != At::Drives;
        if !self.loading {
            self.folders = self.drives.iter().map(|d| d.name.clone()).collect();
            self.mark_came();
        }
        self.loading
    }

    /// Try again: the folder that did not list once more. False when nothing failed.
    pub fn retry(&mut self) -> bool {
        self.fail.is_some() && self.ask()
    }

    /// The folder's names came.
    pub fn listed(&mut self, l: Listing) {
        let rules = self.rules_of(&l.path);
        if self.at == At::Home {
            self.guess = places_of_home(&l, rules);
            if self.unnamed {
                self.put_places(self.guess.clone());
            }
        }
        let at_root = crumbs(&l.path, rules).len() < 2;
        let system = |n: &str| n.starts_with('$') || n == "System Volume Information";
        self.folders = (l.entries.into_iter())
            .filter(|e| e.dir)
            .map(|e| e.name)
            // Windows' own folders at the root of a drive are no place for a tab.
            .filter(|n| !(rules == PathRules::Windows && at_root && system(n)))
            .collect();
        self.truncated = l.truncated;
        self.at = At::Folder(l.path);
        self.loading = false;
        self.fail = None;
        self.mark_came();
    }

    fn mark_came(&mut self) {
        let Some(came) = self.came.take() else { return };
        // Windows writes one folder in more than one way: a path that was typed or pinned can have other capitals.
        let any_case = (self.path()).is_some_and(|p| self.rules_of(p) == PathRules::Windows);
        let same = |f: &String| *f == came;
        let alike = |f: &String| any_case && f.to_lowercase() == came.to_lowercase();
        let folders = &self.folders;
        self.marked = (folders.iter().position(same)).or_else(|| folders.iter().position(alike));
    }

    /// The folder does not list. `line` is why, in the computer's words.
    pub fn failed(&mut self, line: &str) {
        self.loading = false;
        self.fail = Some(match self.machine {
            Some(_) if line == unreachable_line(&self.name) => Fail {
                title: format!("{} does not answer", self.name),
                line: "Check that it is on and connected to your network.".into(),
            },
            Some(_) => Fail {
                title: "Flare cannot open this folder".into(),
                line: line.to_string(),
            },
            None => Fail {
                title: "Flare cannot open this folder".into(),
                line: "The drive may be unplugged or you may not have access.".into(),
            },
        });
    }

    /// The Flare on that computer does not know the question, or has too much to do.
    pub fn failed_with(&mut self, title: String, line: &str) {
        self.loading = false;
        self.fail = Some(Fail {
            title,
            line: line.to_string(),
        });
    }

    /// The folder shown, once it has a name.
    pub fn path(&self) -> Option<&str> {
        match &self.at {
            At::Folder(p) => Some(p),
            _ => None,
        }
    }

    pub fn at_drives(&self) -> bool {
        self.at == At::Drives
    }

    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn fail(&self) -> Option<&Fail> {
        self.fail.as_ref()
    }

    /// What stands in place of the folders when there are none.
    pub fn no_folders(&self) -> &'static str {
        if self.at == At::Drives {
            "No drives"
        } else {
            "No folders inside"
        }
    }

    /// The folder "New tab here" opens: the one shown or asked for, never the one before it. A linked computer opens its
    /// home before it has named it; a folder of this one is there first.
    pub fn target(&self) -> Option<String> {
        if self.fail.is_some() || (self.machine.is_none() && self.loading) {
            return None;
        }
        match &self.at {
            At::Folder(p) => Some(p.clone()),
            At::Home => Some(crate::machines::HOST_HOME.to_string()),
            At::Drives => None,
        }
    }

    /// Where folder `i` of the list leads.
    pub fn enter(&self, i: usize) -> Option<At> {
        let name = self.folders.get(i)?;
        match &self.at {
            At::Folder(p) => Some(At::Folder(child(p, name, self.rules_of(p)))),
            At::Drives => Some(At::Folder(self.drives.get(i)?.path.clone())),
            At::Home => None,
        }
    }

    fn above(&self) -> Option<(At, String)> {
        let path = self.path()?;
        let mut all = crumbs(path, self.rules_of(path));
        let last = all.pop()?;
        if let Some(up) = all.pop() {
            return Some((At::Folder(up.path), last.label));
        }
        let drive = self.drives.iter().find(|d| self.is(path, &d.path));
        (!self.drives.is_empty())
            .then(|| (At::Drives, drive.map_or(last.label, |d| d.name.clone())))
    }

    pub fn can_up(&self) -> bool {
        self.above().is_some()
    }

    /// One folder up; from a drive to the computer. `None` at the top. True: its names are to be asked for.
    pub fn up(&mut self) -> Option<bool> {
        let (to, came) = self.above()?;
        self.came = Some(came);
        self.at = to;
        Some(self.ask())
    }

    fn is(&self, a: &str, b: &str) -> bool {
        below(a, b, self.rules_of(a)) == Some("")
    }

    // ---- the places ----

    pub fn set_places(&mut self, all: Vec<Place>) {
        self.unnamed = false;
        self.put_places(all);
    }

    /// The places stand in for those the computer did not name.
    pub fn places_are_a_guess(&self) -> bool {
        self.unnamed
    }

    fn put_places(&mut self, all: Vec<Place>) {
        let marked = self.marked_side().map(|s| (self.side_path(&s), s));
        let drive = (self.at == At::Drives && self.area == Area::Folders)
            .then(|| Some(self.drives.get(self.marked?)?.path.clone()))
            .flatten();
        (self.drives, self.places) = all.into_iter().partition(Place::is_drive);
        // The rows changed under the mark.
        if self.area == Area::Places {
            self.marked = marked.and_then(|(path, m)| {
                (self.side().iter()).position(|s| match &path {
                    Some(_) => self.side_path(s) == path,
                    None => *s == m,
                })
            });
        }
        // The drives stand where the folders do: the list is made again.
        if self.at == At::Drives {
            self.folders = self.drives.iter().map(|d| d.name.clone()).collect();
            if self.area == Area::Folders {
                self.marked = drive.and_then(|p| self.drives.iter().position(|d| d.path == p));
            }
        }
    }

    /// The folder a row at the left names; none for the computer itself and for a home without a name.
    fn side_path(&self, s: &Side) -> Option<String> {
        match s {
            Side::Place(i) => Some(self.places[*i].path.clone()),
            Side::Drive(i) => Some(self.drives[*i].path.clone()),
            Side::Home | Side::Computer => None,
        }
    }

    /// The computer names no places: an older Flare, or no answer. Its usual folders and its drive stand for them, as
    /// soon as the list of its home is there.
    pub fn no_places(&mut self) {
        self.unnamed = true;
        if !self.guess.is_empty() {
            self.put_places(self.guess.clone());
        }
    }

    fn marked_side(&self) -> Option<Side> {
        (self.area == Area::Places)
            .then(|| self.side().get(self.marked?).cloned())
            .flatten()
    }

    /// The rows at the left, from the top.
    pub fn side(&self) -> Vec<Side> {
        let mut rows: Vec<Side> = (0..self.places.len()).map(Side::Place).collect();
        if rows.is_empty() {
            rows.push(Side::Home);
        }
        // A linked computer whose drives are not known would lead to the home, as the row above it does.
        if self.machine.is_none() || self.has_drives() {
            rows.push(Side::Computer);
        }
        if !self.folded {
            rows.extend((0..self.drives.len()).map(Side::Drive));
        }
        rows
    }

    pub fn side_name(&self, s: &Side) -> &str {
        match s {
            Side::Home => "Home",
            Side::Place(i) => &self.places[*i].name,
            Side::Computer => &self.name,
            Side::Drive(i) => &self.drives[*i].name,
        }
    }

    pub fn side_kind(&self, s: &Side) -> PlaceKind {
        match s {
            Side::Home => PlaceKind::Home,
            Side::Place(i) => self.places[*i].kind,
            Side::Computer | Side::Drive(_) => PlaceKind::Drive,
        }
    }

    pub fn has_drives(&self) -> bool {
        !self.drives.is_empty()
    }

    pub fn folded(&self) -> bool {
        self.folded
    }

    /// The arrow before the computer.
    pub fn fold(&mut self) {
        let marked = self.marked_side();
        self.folded = !self.folded;
        if self.area == Area::Places {
            let rows = self.side();
            let at = marked.and_then(|m| rows.iter().position(|s| *s == m));
            self.marked = at.or_else(|| rows.iter().position(|s| *s == Side::Computer));
        }
    }

    /// Where a row at the left leads. The computer with no drives to show leads to the home.
    pub fn place(&self, i: usize) -> Option<At> {
        Some(match self.side().get(i)? {
            Side::Place(i) => At::Folder(self.places[*i].path.clone()),
            Side::Drive(i) => At::Folder(self.drives[*i].path.clone()),
            Side::Computer if self.has_drives() => At::Drives,
            Side::Home | Side::Computer => self.home(),
        })
    }

    fn home(&self) -> At {
        self.home.clone().map_or(At::Home, At::Folder)
    }

    /// The row at the left the folder shown is in: the deepest place, else its drive, else the computer.
    pub fn side_on(&self) -> Option<Side> {
        let path = match &self.at {
            At::Drives => return Some(Side::Computer),
            At::Home => return self.places.is_empty().then_some(Side::Home),
            At::Folder(p) => p,
        };
        let deepest = |list: &[Place]| {
            (list.iter().enumerate())
                .filter(|(_, p)| below(path, &p.path, self.rules_of(path)).is_some())
                .max_by_key(|(_, p)| p.path.len())
                .map(|(i, _)| i)
        };
        if let Some(i) = deepest(&self.places) {
            return Some(Side::Place(i));
        }
        match deepest(&self.drives) {
            Some(_) if self.folded => Some(Side::Computer),
            d => d.map(Side::Drive),
        }
    }

    /// The way to the folder shown: from the place it is in, else from the computer. The middle ones give way to one `…`.
    pub fn crumbs(&self) -> Vec<CrumbView> {
        let computer = |go: Option<At>| CrumbView {
            label: self.name.clone(),
            go,
        };
        let Some(path) = self.path() else {
            return vec![computer(None)];
        };
        let start = match self.side_on() {
            Some(Side::Place(i)) => Some(&self.places[i]),
            _ => None,
        };
        let drive = (self.drives.iter())
            .filter(|d| below(path, &d.path, self.rules_of(path)).is_some())
            .max_by_key(|d| d.path.len());
        let mut out = Vec::new();
        if start.is_none() {
            let top = if self.has_drives() {
                At::Drives
            } else {
                self.home()
            };
            out.push(computer(Some(top)));
        }
        let base = start.or(drive);
        if let Some(p) = base {
            out.push(CrumbView {
                label: p.name.clone(),
                go: Some(At::Folder(p.path.clone())),
            });
        }
        let rules = self.rules_of(path);
        let inside = crumbs(path, rules).into_iter().filter(|c| {
            base.is_none_or(|b| below(&c.path, &b.path, rules).is_some_and(|r| !r.is_empty()))
        });
        out.extend(inside.map(|c| CrumbView {
            label: c.label,
            go: Some(At::Folder(c.path)),
        }));
        if out.len() > CRUMBS_SHOWN + 1 {
            let last = out.len() - (CRUMBS_SHOWN - 1);
            let gap = CrumbView {
                label: "\u{2026}".into(),
                go: None,
            };
            out.splice(1..last, [gap]);
        }
        if let Some(l) = out.last_mut() {
            l.go = None;
        }
        out
    }

    // ---- the keys ----

    pub fn area(&self) -> Area {
        self.area
    }

    /// The row the keys are on.
    pub fn marked(&self) -> Option<usize> {
        self.marked
    }

    fn rows_in(&self, area: Area) -> usize {
        match area {
            Area::Places => self.side().len(),
            Area::Folders => self.folders.len(),
            Area::Sessions => self.sessions.len(),
        }
    }

    /// Up or Down in the part the keys are in; the first press marks its first or last row.
    pub fn step(&mut self, down: bool) {
        let n = self.rows_in(self.area);
        if n == 0 {
            return;
        }
        self.marked = Some(match (self.marked, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(at), true) => (at + 1).min(n - 1),
            (Some(at), false) => at.saturating_sub(1),
        });
    }

    /// Tab or Shift+Tab: the next part that has rows, at the row that stands for where the window is.
    pub fn next_area(&mut self, on: bool) {
        const ALL: [Area; 3] = [Area::Places, Area::Folders, Area::Sessions];
        let now = ALL.iter().position(|a| *a == self.area).unwrap_or(1);
        let step = if on { 1 } else { 2 };
        let next = (1..3)
            .map(|n| ALL[(now + n * step) % 3])
            .find(|a| self.rows_in(*a) > 0);
        let Some(next) = next else { return };
        self.area = next;
        let place = self.side_on().filter(|_| next == Area::Places);
        let at = place.and_then(|on| self.side().iter().position(|s| *s == on));
        self.marked = Some(at.unwrap_or(0));
    }

    /// A typed letter: the next folder whose name starts with what was typed. The same letter again goes on to the next.
    pub fn letter(&mut self, text: &str, now: u64) {
        let plain = |c: char| !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c);
        if text.is_empty() || !text.chars().all(plain) {
            return;
        }
        if now.saturating_sub(self.letters_at) > LETTERS_MS {
            self.letters.clear();
        }
        self.letters_at = now;
        let text = text.to_lowercase();
        // A space goes on with a name and starts none.
        if self.letters.is_empty() && text.trim().is_empty() {
            return;
        }
        let same = self.letters == text;
        if !same {
            self.letters.push_str(&text);
        }
        let here = self.marked.filter(|_| self.area == Area::Folders);
        let from = match here {
            Some(at) if self.letters == text => at + 1,
            Some(at) => at,
            None => 0,
        };
        let n = self.folders.len();
        let hit = (0..n)
            .map(|i| (from + i) % n)
            .find(|&i| self.folders[i].to_lowercase().starts_with(&self.letters));
        if let Some(i) = hit {
            (self.area, self.marked) = (Area::Folders, Some(i));
        }
    }

    // ---- the sessions ----

    /// The words under which a session of the folders inside stands: the folder it is in, from the one shown.
    pub fn place_of(&self, s: &PastSession) -> String {
        let (Some(at), Some(f)) = (self.path(), &s.folder) else {
            return String::new();
        };
        below(f, at, self.rules_of(at))
            .filter(|rest| !rest.is_empty())
            .map(|rest| flare_ctl::text::clean_text(rest, 300))
            .unwrap_or_default()
    }

    /// Puts a session at its place ([`Sessions::add`]). The mark stays on the session it is on: a row that comes in over
    /// it never puts another one under Enter.
    pub fn add_session(&mut self, s: PastSession) -> Option<Added> {
        let marked = self.marked.filter(|_| self.area == Area::Sessions);
        let on = marked.and_then(|i| self.sessions.get(i)).map(key_of);
        let added = self.sessions.add(s)?;
        if let Some(on) = on {
            let at = self.sessions.iter().position(|s| key_of(s) == on);
            // It fell off the end: the last row is the nearest.
            self.marked = at.or(self.sessions.len().checked_sub(1));
        }
        Some(added)
    }

    /// What stands in place of the sessions: a heading, a line, and whether "Try again" is under them.
    pub fn session_note(&self) -> (String, &'static str, bool) {
        if self.loading || self.sessions.loading() || self.sessions.len() > 0 {
            return Default::default();
        }
        match self.sessions.end {
            _ if self.at == At::Drives => ("Open a drive to see its sessions".into(), "", false),
            End::Older => (
                format!("{} has an older Flare", self.name),
                "Update Flare there to see its sessions.",
                false,
            ),
            End::Silent => (format!("{} did not send its sessions", self.name), "", true),
            End::Well => (
                "No sessions here yet".into(),
                "New tab here starts the first one.",
                false,
            ),
        }
    }
}

/// How the look at the sessions ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    #[default]
    Well,
    /// The Flare on that computer does not know the question.
    Older,
    /// No answer.
    Silent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Idle,
    /// Those of the folder itself.
    Own,
    /// Those of the folders inside it.
    Inside,
}

/// The sessions of the folder shown: its own, then those of the folders inside it, each newest first.
#[derive(Default)]
pub struct Sessions {
    own: Vec<PastSession>,
    inside: Vec<PastSession>,
    look: Look,
    end: End,
    /// The part that was looked for when the computer did not answer: its answer can still come.
    unanswered: Look,
    /// The session a worker looks at before it opens.
    opening: Option<Key>,
}

impl Sessions {
    /// Starts with those of `folder` itself.
    pub fn begin(&mut self, folder: &str) -> Want {
        *self = Sessions {
            look: Look::Own,
            ..Sessions::default()
        };
        Want::in_folder(folder, OWN_MAX)
    }

    /// One part is over. What to ask next.
    pub fn next(&mut self, folder: &str) -> Option<Want> {
        if self.look == Look::Own {
            self.look = Look::Inside;
            return Some(Want::inside(folder, INSIDE_MAX));
        }
        self.look = Look::Idle;
        None
    }

    /// There is nothing more to come.
    pub fn over(&mut self, end: End) {
        self.unanswered = if end == End::Silent {
            self.look
        } else {
            Look::Idle
        };
        self.look = Look::Idle;
        self.end = end;
    }

    /// An answer comes: also one after [`End::Silent`] has its place.
    pub fn late(&mut self) {
        if self.look == Look::Idle {
            self.look = std::mem::take(&mut self.unanswered);
            self.end = End::Well;
        }
    }

    /// How many rows are the folder's own.
    pub fn own(&self) -> usize {
        self.own.len()
    }

    pub fn len(&self) -> usize {
        self.own.len() + self.inside.len()
    }

    /// Those of the folder itself are still to come, or there are none and the others are.
    pub fn loading(&self) -> bool {
        self.look != Look::Idle
    }

    pub fn get(&self, i: usize) -> Option<&PastSession> {
        self.own
            .get(i)
            .or_else(|| self.inside.get(i.checked_sub(self.own.len())?))
    }

    pub fn iter(&self) -> impl Iterator<Item = &PastSession> {
        self.own.iter().chain(&self.inside)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut PastSession> {
        self.own.iter_mut().chain(&mut self.inside)
    }

    /// Puts a session at its place in the part that is looked for now: how the rows change (`past_sessions::Added`, with
    /// the places counted over both parts), and whether the last row of that part went.
    fn add(&mut self, s: PastSession) -> Option<Added> {
        let (list, from, max) = match self.look {
            Look::Idle => return None,
            Look::Own => (&mut self.own, 0, OWN_MAX),
            Look::Inside => (&mut self.inside, self.own.len(), INSIDE_MAX),
        };
        // Nothing stands under the part that is looked for, so its last row is the last of all.
        let mut added = add_newest(list, s, max)?;
        added.removed = added.removed.map(|i| i + from);
        added.at += from;
        Some(added)
    }

    /// The session of row `i`, for a worker that looks at it. `None` while one looks at it already.
    pub fn begin_open(&mut self, i: usize) -> Option<PastSession> {
        let s = self.get(i)?.clone();
        let key = key_of(&s);
        if self.opening.as_ref() == Some(&key) {
            return None;
        }
        self.opening = Some(key);
        Some(s)
    }

    /// The worker looked. The session, when it is still the one to open.
    pub fn checked(&mut self, key: &Key) -> Option<PastSession> {
        if self.opening.as_ref() != Some(key) {
            return None;
        }
        self.opening = None;
        self.iter().find(|s| key_of(s) == *key).cloned()
    }

    /// The row of a session says why it cannot open. Its place.
    pub fn refuse(&mut self, key: &Key, why: Why) -> Option<usize> {
        let at = self.iter().position(|s| key_of(s) == *key)?;
        if let Some(s) = self.iter_mut().nth(at) {
            s.why = Some(why);
        }
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_folder::Entry;
    use std::time::{Duration, SystemTime};

    fn listing(path: &str, names: &[&str]) -> Listing {
        Listing {
            path: path.into(),
            entries: names
                .iter()
                .map(|n| Entry {
                    name: n.trim_end_matches('*').into(),
                    dir: !n.ends_with('*'),
                })
                .collect(),
            truncated: false,
        }
    }

    fn place(name: &str, path: &str, kind: PlaceKind) -> Place {
        Place {
            name: name.into(),
            path: path.into(),
            kind,
        }
    }

    /// A linked PC with two pinned folders and two drives, so its rules are the same on every computer that runs this.
    fn pc() -> FolderWindow {
        let mut w = FolderWindow::far("pc", "Office PC", Some(Os::Pc));
        w.set_places(vec![
            place("Projects", r"C:\Projects", PlaceKind::Folder),
            place("Flare", r"C:\Projects\Flare", PlaceKind::Folder),
            place("Local Disk (C:)", r"C:\", PlaceKind::Drive),
            place("USB (D:)", r"D:\", PlaceKind::Drive),
        ]);
        w
    }

    fn at(w: &mut FolderWindow, path: &str, names: &[&str]) {
        assert!(w.go(At::Folder(path.into())), "its names are asked for");
        w.listed(listing(path, names));
    }

    fn labels(w: &FolderWindow) -> Vec<String> {
        w.crumbs().into_iter().map(|c| c.label).collect()
    }

    fn session(n: usize, age: u64, folder: &str) -> PastSession {
        PastSession {
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age),
            ..PastSession::named(
                &format!("{n:08x}-0000-4000-8000-000000000000"),
                folder,
                None,
            )
        }
    }

    /// A computer that names no places (an older Flare) still has a side: from the list of its home, whichever of the two
    /// answers comes first, and never two rows that lead to one folder.
    #[test]
    fn a_computer_that_names_no_places_gets_them_from_its_home() {
        let side = |w: &FolderWindow| -> Vec<(String, Option<At>)> {
            let rows = w.side();
            (rows.iter().enumerate())
                .map(|(i, s)| (w.side_name(s).to_string(), w.place(i)))
                .collect()
        };
        let to = |name: &str, p: &str| (name.to_string(), Some(At::Folder(p.into())));
        for first in [true, false] {
            let mut w = FolderWindow::far("pc", "Office PC", Some(Os::Pc));
            assert_eq!(side(&w), [("Home".to_string(), Some(At::Home))]);
            if first {
                w.no_places();
            }
            w.listed(listing(
                r"C:\Users\me",
                &[".cargo", "Documents", "Downloads*", "Videos"],
            ));
            if !first {
                w.no_places();
            }
            let want = [
                to("Home", r"C:\Users\me"),
                to("Documents", r"C:\Users\me\Documents"),
                to("Videos", r"C:\Users\me\Videos"),
                ("Office PC".to_string(), Some(At::Drives)),
                to("C:", r"C:\"),
            ];
            assert_eq!(side(&w), want);
            assert_eq!(w.side_on(), Some(Side::Place(0)));
            // Its own places, when they come after all: the mark stays on its folder, and the drives shown are the new ones.
            assert!(w.places_are_a_guess());
            w.next_area(false);
            w.step(true);
            assert_eq!(w.marked(), Some(1), "Documents");
            w.set_places(vec![
                place("Work", r"D:\work", PlaceKind::Folder),
                place("Papers", r"C:\Users\me\Documents", PlaceKind::Documents),
                place("Data (D:)", r"D:\", PlaceKind::Drive),
            ]);
            assert!(!w.places_are_a_guess());
            assert_eq!((w.side().len(), w.marked()), (4, Some(1)));
            w.no_places();
            w.go(At::Drives);
            assert_eq!(w.folders(), ["C:"]);
            w.set_places(vec![
                place("Data (D:)", r"D:\", PlaceKind::Drive),
                place("Windows (C:)", r"C:\", PlaceKind::Drive),
            ]);
            assert_eq!(w.folders(), ["Data (D:)", "Windows (C:)"]);
            assert_eq!(w.enter(1), Some(At::Folder(r"C:\".into())));
        }
        let mut mac = FolderWindow::far("mac", "Mac mini", Some(Os::Mac));
        mac.no_places();
        mac.listed(listing("/Users/me", &["Desktop", "Movies", "Library"]));
        let want = [
            to("Home", "/Users/me"),
            to("Desktop", "/Users/me/Desktop"),
            to("Movies", "/Users/me/Movies"),
            ("Mac mini".to_string(), Some(At::Drives)),
            to("/", "/"),
        ];
        assert_eq!(side(&mac), want);
    }

    #[test]
    fn the_folder_asked_for_is_the_one_a_new_tab_opens() {
        let mut w = pc();
        assert_eq!(w.target().as_deref(), Some(crate::machines::HOST_HOME));
        at(&mut w, r"C:\Projects", &["Atlas", "notes.txt*", "Flare"]);
        assert_eq!(w.folders(), ["Atlas", "Flare"], "a file is no folder");
        let to = w.enter(1).expect("a folder");
        assert_eq!(to, At::Folder(r"C:\Projects\Flare".into()));
        assert!(w.go(to));
        assert!(w.loading() && w.folders().is_empty(), "the old names go");
        assert_eq!(w.target().as_deref(), Some(r"C:\Projects\Flare"));
        assert_eq!(w.enter(0), None);
        w.failed("Office PC said: that folder cannot be read on the host");
        assert_eq!(
            w.target(),
            None,
            "nothing opens in a folder that does not list"
        );
        assert!(w.retry() && w.loading());
        assert!(!w.retry(), "only after a failure");
    }

    #[test]
    fn this_computer_opens_a_folder_only_when_it_is_there() {
        let mut w = FolderWindow::here("This PC", "/work", "/home");
        assert_eq!(w.target(), None, "not before it is listed");
        w.listed(listing("/work", &["a"]));
        assert_eq!(w.target().as_deref(), Some("/work"));
        w.go(At::Folder("/gone".into()));
        w.failed("C:\\secret words of the system");
        let fail = w.fail().expect("it says why");
        assert_eq!(fail.title, "Flare cannot open this folder");
        assert!(!fail.line.contains("secret") && !fail.line.contains(','));
    }

    #[test]
    fn a_computer_that_does_not_answer_is_named() {
        let mut w = pc();
        w.failed(&unreachable_line("Office PC"));
        assert_eq!(w.fail().expect("a line").title, "Office PC does not answer");
        w.failed("Its identity changed. Pair again");
        let fail = w.fail().expect("a line");
        assert_eq!(fail.title, "Flare cannot open this folder");
        assert_eq!(fail.line, "Its identity changed. Pair again");
        // The names come late: they count.
        w.listed(listing(r"C:\Users\me", &["a"]));
        assert!(w.fail().is_none() && w.folders() == ["a"]);
    }

    #[test]
    fn up_marks_the_folder_it_came_from_and_ends_at_the_drives() {
        let mut w = pc();
        at(&mut w, r"D:\work\Atlas", &[]);
        assert_eq!(w.up(), Some(true));
        w.listed(listing(r"D:\work", &["Aa", "Atlas", "Zz"]));
        assert_eq!((w.area(), w.marked()), (Area::Folders, Some(1)));
        assert_eq!(w.up(), Some(true));
        w.listed(listing(
            r"D:\",
            &["$RECYCLE.BIN", "System Volume Information", "work"],
        ));
        assert_eq!(w.folders(), ["work"], "Windows' own folders are left out");
        assert_eq!(w.marked(), Some(0));
        // The drives need no answer.
        assert_eq!(w.up(), Some(false));
        assert_eq!(w.folders(), ["Local Disk (C:)", "USB (D:)"]);
        assert_eq!(w.marked(), Some(1));
        assert_eq!((w.can_up(), w.target()), (false, None));
        assert_eq!(w.enter(1), Some(At::Folder(r"D:\".into())));
    }

    #[test]
    fn a_folder_with_no_drives_known_ends_at_its_root() {
        let mut w = FolderWindow::far("mac", "Mac mini", Some(Os::Mac));
        w.listed(listing("/Users/me", &["Atlas"]));
        assert_eq!(w.side(), [Side::Home]);
        assert_eq!(w.place(0), Some(At::Home));
        assert_eq!(w.place(1), None, "no second way to the home");
        assert_eq!(labels(&w), ["Mac mini", "/", "Users", "me"]);
        w.up();
        w.up();
        assert_eq!(w.path(), Some("/"));
        assert_eq!(w.up(), None);
    }

    #[test]
    fn the_path_starts_at_the_deepest_place_or_at_the_computer() {
        let mut w = pc();
        at(&mut w, r"c:\projects\flare\crates", &[]);
        assert_eq!(labels(&w), ["Flare", "crates"]);
        assert_eq!(w.side_on(), Some(Side::Place(1)));
        at(&mut w, r"C:\Projects\Atlas", &[]);
        assert_eq!(labels(&w), ["Projects", "Atlas"]);
        at(&mut w, r"C:\Projects2", &[]);
        assert_eq!(labels(&w), ["Office PC", "Local Disk (C:)", "Projects2"]);
        assert_eq!(w.side_on(), Some(Side::Drive(0)));
        let all = w.crumbs();
        assert_eq!(all[0].go, Some(At::Drives));
        assert_eq!(all[1].go, Some(At::Folder(r"C:\".into())));
        assert_eq!(all[2].go, None, "the folder shown goes nowhere");
        w.fold();
        assert_eq!(
            w.side_on(),
            Some(Side::Computer),
            "its drive is folded away"
        );
        at(&mut w, r"D:\a\b\c\d\e", &[]);
        assert_eq!(labels(&w), ["Office PC", "\u{2026}", "c", "d", "e"]);
        assert_eq!(w.crumbs()[1].go, None);
        assert_eq!(w.crumbs()[2].go, Some(At::Folder(r"D:\a\b\c".into())));
    }

    #[test]
    fn tab_goes_through_the_parts_that_have_rows() {
        let mut w = pc();
        at(&mut w, r"C:\Projects\Flare", &["a", "b"]);
        assert_eq!((w.area(), w.marked()), (Area::Folders, None));
        w.next_area(true);
        assert_eq!(
            (w.area(), w.marked()),
            (Area::Places, Some(1)),
            "no sessions: on to the place it is in"
        );
        w.next_area(true);
        assert_eq!((w.area(), w.marked()), (Area::Folders, Some(0)));
        w.sessions.begin(r"C:\Projects\Flare");
        w.sessions.add(session(1, 5, r"C:\Projects\Flare"));
        w.next_area(true);
        assert_eq!((w.area(), w.marked()), (Area::Sessions, Some(0)));
        w.next_area(false);
        w.next_area(false);
        assert_eq!(w.area(), Area::Places);
        // The places are read again: a mark whose row went is gone too.
        assert_eq!(w.marked(), Some(1));
        w.set_places(vec![place("Games", r"C:\Games", PlaceKind::Folder)]);
        assert_eq!(w.marked(), None, "no other row takes it");
    }

    #[test]
    fn the_arrows_stop_at_the_ends() {
        let mut w = pc();
        w.step(true);
        assert_eq!(w.marked(), None, "nothing to mark yet");
        at(&mut w, r"C:\Projects", &["a", "b"]);
        w.step(false);
        assert_eq!(w.marked(), Some(1));
        w.step(true);
        assert_eq!(w.marked(), Some(1));
        w.step(false);
        w.step(false);
        assert_eq!(w.marked(), Some(0));
    }

    #[test]
    fn folding_the_drives_keeps_the_mark_on_a_row() {
        let mut w = pc();
        at(&mut w, r"D:\", &[]);
        w.next_area(false);
        assert_eq!(w.marked(), Some(4), "the drive it is on");
        w.fold();
        assert_eq!(w.side().len(), 3);
        assert_eq!(w.marked(), Some(2), "the computer");
        w.fold();
        assert_eq!(w.marked(), Some(2));
    }

    #[test]
    fn letters_jump_to_a_name() {
        let mut w = pc();
        at(
            &mut w,
            r"C:\Projects",
            &["Atlas", "docs", "Dog house", "dogma"],
        );
        w.letter("d", 1000);
        assert_eq!(w.marked(), Some(1));
        w.letter("d", 1100);
        assert_eq!(w.marked(), Some(2), "the same letter goes on");
        w.letter("a", 3000);
        assert_eq!(w.marked(), Some(0), "after a rest a new name starts");
        for (i, c) in ["d", "o", "g", " ", "h"].iter().enumerate() {
            w.letter(c, 5000 + i as u64 * 100);
        }
        assert_eq!(w.marked(), Some(2));
        w.letter("x", 9000);
        w.letter("\u{f700}", 9100);
        w.letter(" ", 12000);
        assert_eq!(w.marked(), Some(2), "nothing has these");
    }

    #[test]
    fn the_folders_own_sessions_come_first_then_those_inside() {
        const HERE: &str = r"C:\Projects\Flare";
        let mut w = pc();
        at(&mut w, HERE, &[]);
        let want = w.sessions.begin(HERE);
        assert!(!want.inside && want.folder.as_deref() == Some(HERE));
        assert!(w.sessions.loading());
        w.sessions.add(session(1, 50, HERE));
        let added = w.sessions.add(session(2, 5, HERE)).expect("a new one");
        assert_eq!(added.at, 0, "newest first");
        assert!(w.sessions.next(HERE).expect("those inside").inside);
        let inside = session(3, 1, r"C:\Projects\Flare\docs\mockups");
        assert_eq!(w.place_of(&inside), r"docs\mockups");
        let added = w.sessions.add(inside).expect("a new one");
        assert_eq!((added.at, w.sessions.own()), (2, 2), "under the others");
        assert!(w.sessions.next(HERE).is_none());
        w.sessions.over(End::Well);
        assert!(!w.sessions.loading() && w.sessions.len() == 3);
        assert!(w.sessions.add(session(4, 1, HERE)).is_none(), "it is over");
        assert_eq!(w.session_note().0, "");
        w.go(At::Drives);
        assert_eq!(w.sessions.len(), 0, "another place has its own");
        assert_eq!(w.session_note().0, "Open a drive to see its sessions");
    }

    #[test]
    fn the_mark_stays_on_its_session_when_a_newer_one_comes_in() {
        const HERE: &str = r"C:\a";
        let mut w = pc();
        at(&mut w, HERE, &["b"]);
        w.sessions.begin(HERE);
        w.add_session(session(1, 50, HERE));
        w.add_session(session(2, 40, HERE));
        w.next_area(true);
        w.step(true);
        assert_eq!((w.area(), w.marked()), (Area::Sessions, Some(1)));
        w.add_session(session(3, 5, HERE));
        assert_eq!(w.marked(), Some(2));
        let on = w.sessions.get(2).map(|s| s.id.clone());
        assert_eq!(on, Some(session(1, 50, HERE).id));
        // A mark in another part has nothing to do with it.
        w.next_area(true);
        let was = w.marked();
        w.add_session(session(4, 1, HERE));
        assert_eq!(w.marked(), was);
    }

    #[test]
    fn up_finds_the_folder_when_its_path_has_other_capitals() {
        let mut w = pc();
        at(&mut w, r"d:\WORK\atlas", &[]);
        w.up();
        w.listed(listing(r"d:\WORK", &["Aa", "Atlas"]));
        assert_eq!(w.marked(), Some(1));
        let mut mac = FolderWindow::far("mac", "Mac mini", Some(Os::Mac));
        at(&mut mac, "/work/atlas", &[]);
        mac.up();
        mac.listed(listing("/work", &["Atlas", "atlas"]));
        assert_eq!(mac.marked(), Some(1), "two folders there");
    }

    #[test]
    fn no_answer_with_sessions_is_a_quiet_line_and_a_late_one_counts() {
        let mut w = pc();
        at(&mut w, r"C:\a", &[]);
        w.sessions.begin(r"C:\a");
        w.sessions.over(End::Silent);
        let (title, _, again) = w.session_note();
        assert_eq!(
            (title.as_str(), again),
            ("Office PC did not send its sessions", true)
        );
        w.sessions.late();
        assert!(w.sessions.loading());
        assert!(w.sessions.add(session(1, 1, r"C:\a")).is_some());
        w.sessions.begin(r"C:\a");
        w.sessions.over(End::Older);
        let (title, line, again) = w.session_note();
        assert_eq!(
            (title.as_str(), again),
            ("Office PC has an older Flare", false)
        );
        assert_eq!(line, "Update Flare there to see its sessions.");
        w.sessions.begin(r"C:\a");
        w.sessions.over(End::Well);
        assert_eq!(w.session_note().0, "No sessions here yet");
    }

    #[test]
    fn a_session_opens_once_and_a_refused_one_says_why() {
        let mut s = Sessions::default();
        s.begin("/a");
        s.add(session(1, 1, "/a"));
        let hit = s.begin_open(0).expect("the first");
        assert!(s.begin_open(0).is_none(), "a worker looks at it already");
        assert!(s.checked(&(None, "another".into())).is_none());
        let key = key_of(&hit);
        assert!(s.checked(&key).is_some());
        assert!(s.checked(&key).is_none(), "one answer");
        assert_eq!(s.refuse(&key, Why::FolderGone), Some(0));
        assert_eq!(s.get(0).and_then(|s| s.why.clone()), Some(Why::FolderGone));
        assert!(s.begin_open(0).is_some(), "it can be back");
    }
}
