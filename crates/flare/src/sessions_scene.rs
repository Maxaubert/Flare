//! The history search and the folder window in fixed states for `--scene`: made-up sessions, folders and linked
//! computers. Nothing of this PC is read: the sessions are files that the scene writes in its own temporary folder, the
//! folders come from a list here, and no link is started. [`Told`] is also the linked computer of the tests.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use flare_agent::resume::encode_cwd;
use flare_ctl::Method;
use flare_tabs::tabs::Os;
use serde_json::{Value, json};

use crate::folder_here::HerePorts;
use crate::machines::Machine;
use crate::places::{Place, PlaceKind};
use crate::remote_folder::{Entry, Listing};
use crate::remote_link::{Connector, Link, LinkError};

/// The linked computer the folder window opens on, and the other one.
pub const MAC: &str = "mac";
const OFFICE: &str = "office";
/// The sessions the scene's first two tabs are in.
pub const OPEN: [&str; 2] = [
    "11111111-0000-4000-8000-000000000001",
    "11111111-0000-4000-8000-000000000002",
];

type Answer = dyn Fn(&str, Method, &Value) -> Result<Value, LinkError> + Send + Sync;

/// Linked computers that answer from a function: the computer's id, the method and its params.
pub struct Told(pub Arc<Answer>);

struct ToldLink {
    machine: String,
    answer: Arc<Answer>,
}

impl Connector for Told {
    fn connect(&self, machine: &str) -> Result<Box<dyn Link>, LinkError> {
        Ok(Box::new(ToldLink {
            machine: machine.to_string(),
            answer: Arc::clone(&self.0),
        }))
    }
}

impl Link for ToldLink {
    fn call(&mut self, m: Method, p: Value, _: Duration) -> Result<Value, LinkError> {
        (self.answer)(&self.machine, m, &p)
    }
}

pub fn is_sessions_scene(name: &str) -> bool {
    name.starts_with("history") || name.starts_with("folder-window")
}

pub fn machines() -> Vec<Machine> {
    [(MAC, "Mac mini", Os::Mac), (OFFICE, "Office PC", Os::Pc)]
        .into_iter()
        .map(|(id, name, os)| Machine {
            id: id.into(),
            name: name.into(),
            kind: Some(os),
            ssh: id.into(),
            flare: "flare".into(),
            ..Machine::default()
        })
        .collect()
}

// ---- this computer ----

const PROJECT: &str = r"C:\Projects\Flare";
const MANY: &str = r"C:\Projects\old projects";
const LONG: &str = r"C:\Projects\Customer research";
const NONE: &str = r"C:\Projects\New plan";
const GONE: &str = r"C:\Projects\Archive";
const LONG_INSIDE: &str =
    "Interviews and field notes from the second round of user visits in autumn";

/// Where the folder window of the scene opens.
pub fn start_folder(name: &str) -> &'static str {
    match name {
        "folder-window-long" => LONG,
        "folder-window-many" => MANY,
        "folder-window-none" => NONE,
        "folder-window-fail" => GONE,
        _ => PROJECT,
    }
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// The sessions of this computer: the folder, the age, what was asked and what was said last.
fn sessions() -> Vec<(String, u64, &'static str, &'static str)> {
    let at = |f: &str| f.to_string();
    vec![
        (
            at(PROJECT),
            MINUTE,
            "Make the folder window calmer",
            "The list has more room now. I am checking the long names.",
        ),
        (
            at(PROJECT),
            9 * MINUTE,
            "Run the tests without a window",
            "They run hidden now. Two tests still open a window.",
        ),
        (
            at(PROJECT),
            5 * HOUR,
            "Keep the window size after a restart",
            "The size and the place are saved when you close it.",
        ),
        (
            at(PROJECT),
            DAY,
            "Put the icons in one file",
            "All 48 icons are in one file. The old ones are gone.",
        ),
        (
            format!(r"{PROJECT}\crates\flare-theme"),
            2 * DAY,
            "Make the light theme easier to read",
            "The small text is darker now. Please look at the menus and at the test page.",
        ),
        (
            format!(r"{PROJECT}\docs\mockups"),
            4 * DAY,
            "Try three ways to show the tabs",
            "All three are on one page. I like the second one.",
        ),
        (
            at(r"C:\Projects\Atlas"),
            2 * HOUR,
            "Zoom the map with two fingers",
            "Both directions work. The test for it is new.",
        ),
        (
            at(LONG),
            5 * DAY,
            "Read all the notes from the user visits and write one page about what people asked for most often",
            "I read 31 notes. The same three problems come back in most of them and I put them at the top of the page.",
        ),
        (
            format!(r"{LONG}\{LONG_INSIDE}"),
            5 * DAY + HOUR,
            "Find every place where someone talks about the search",
            "There are 14 places in 9 notes.",
        ),
        (
            format!(r"{MANY}\weather-map"),
            14 * DAY,
            "Make the old map run again",
            "It runs. I had to change two lines for the new version of the map library.",
        ),
        (
            format!(r"{MANY}\recipe-box"),
            22 * DAY,
            "Save the recipes as text files",
            "There are 212 files now. One for each recipe.",
        ),
    ]
}

/// Writes them as Claude Code keeps its own, under `claude`.
pub fn write_sessions(claude: &Path) -> Result<(), String> {
    let now = SystemTime::now();
    for (i, (cwd, age, asked, said)) in sessions().into_iter().enumerate() {
        let id = match OPEN.get(i) {
            Some(id) => id.to_string(),
            None => format!("22222222-0000-4000-8000-{i:012}"),
        };
        let dir = claude.join("projects").join(encode_cwd(&cwd));
        let line = |who: &str, text: &str| {
            json!({"type": who, "entrypoint": "cli", "cwd": cwd,
                "message": {"role": who, "content": [{"type": "text", "text": text}]}})
        };
        let text = format!("{}\n{}\n", line("user", asked), line("assistant", said));
        let path = dir.join(format!("{id}.jsonl"));
        // sync-ok: headless scene tooling, not the live window
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?; // sync-ok: headless scene tooling
            std::fs::write(&path, text)?; // sync-ok: headless scene tooling
            let file = std::fs::File::options().write(true).open(&path)?; // sync-ok: headless scene tooling
            file.set_modified(now - Duration::from_secs(age))
        };
        write().map_err(|e| format!("cannot write a scene session: {e}"))?;
    }
    Ok(())
}

fn folders_here(dir: &str) -> Option<Vec<&'static str>> {
    Some(match dir {
        PROJECT => vec![
            "assets",
            "crates",
            "design",
            "docs",
            "examples",
            "installer",
            "plugins",
            "scripts",
            "tools",
        ],
        MANY => vec![
            "alarm-clock",
            "audio-lab",
            "backup-tool",
            "bike-routes",
            "book-list",
            "budget-sheet",
            "camera-test",
            "chess-clock",
            "color-mixer",
            "file-sorter",
            "font-viewer",
            "game-timer",
            "garden-plan",
            "home-lights",
            "image-cutter",
            "keyboard-map",
            "music-shelf",
            "photo-frame",
            "recipe-box",
            "weather-map",
        ],
        LONG => vec![
            LONG_INSIDE,
            "Results that are ready to be shown to the whole team on Monday",
            "short",
        ],
        NONE => Vec::new(),
        _ => return None,
    })
}

/// This computer's folders and places.
pub fn here_ports() -> HerePorts {
    HerePorts {
        list: Arc::new(|dir: &str| {
            let names = folders_here(dir).ok_or("gone")?;
            let entries = names.into_iter().map(|n| Entry {
                name: n.into(),
                dir: true,
            });
            Ok(Listing {
                path: dir.to_string(),
                entries: entries.collect(),
                truncated: false,
            })
        }),
        places: Arc::new(|| {
            [
                ("Downloads", r"C:\Users\me\Downloads", PlaceKind::Downloads),
                ("Documents", r"C:\Users\me\Documents", PlaceKind::Documents),
                ("Projects", r"C:\Projects", PlaceKind::Folder),
                ("Games", r"C:\Games", PlaceKind::Folder),
                ("AppData", r"C:\Users\me\AppData", PlaceKind::Folder),
                ("Local Disk (C:)", r"C:\", PlaceKind::Drive),
                ("USB (D:)", r"D:\", PlaceKind::Drive),
                ("Local Disk (X:)", r"X:\", PlaceKind::Drive),
            ]
            .into_iter()
            .map(|(name, path, kind)| Place {
                name: name.into(),
                path: path.into(),
                kind,
            })
            .collect()
        }),
        ..HerePorts::none()
    }
}

// ---- the linked computers ----

/// The sessions of a linked computer: the folder, the age, the title, what was said last, and whether it works there.
fn sessions_there(machine: &str) -> Vec<(&'static str, u64, &'static str, &'static str, bool)> {
    if machine == MAC {
        vec![
            (
                "/Users/me/Flare",
                30,
                "Fix the crash when the lid closes",
                "The test for the lid is green. I am running all of them again.",
                true,
            ),
            (
                "/Users/me/Sonara",
                40 * MINUTE,
                "Make the voice list load faster",
                "The list is there at once now.",
                false,
            ),
            (
                "/Users/me/Atlas",
                2 * HOUR + MINUTE,
                "Why does the login test fail on macOS",
                "It waits for a window that never comes.",
                false,
            ),
            (
                "/Users/me/Flare",
                6 * HOUR,
                "Write the release notes",
                "The notes are ready to read.",
                false,
            ),
        ]
    } else {
        vec![
            (
                r"D:\work\Atlas",
                HOUR,
                "Speed up the import of large files",
                "Ten times faster in the test.",
                false,
            ),
            (
                r"D:\work\Flare",
                3 * HOUR,
                "Draw the settings page again",
                "The page has one column now.",
                false,
            ),
        ]
    }
}

/// The scene of the folder window while the computer is still asked.
pub const LOADING: &str = "folder-window-loading";

/// The two linked computers. In `history-silent` the office PC does not answer; in [`LOADING`] the Mac takes its time.
pub fn computers(name: &str) -> Told {
    let silent = name == "history-silent";
    let slow = name == LOADING;
    Told(Arc::new(move |machine, method, params| {
        if silent && machine == OFFICE {
            return Err(LinkError::Down("no route to host".into()));
        }
        if slow && method != Method::RemotePlaces {
            // sync-ok: a worker of the scene, which ends with its picture
            std::thread::sleep(Duration::from_secs(20));
        }
        Ok(match method {
            Method::RemoteSessions => far_sessions(machine, params),
            Method::RemotePlaces => json!({"places": [
                {"name": "Desktop", "path": "/Users/me/Desktop", "kind": "desktop"},
                {"name": "Documents", "path": "/Users/me/Documents", "kind": "documents"},
                {"name": "Downloads", "path": "/Users/me/Downloads", "kind": "downloads"},
                {"name": "me", "path": "/Users/me", "kind": "home"},
                {"name": "Macintosh HD", "path": "/", "kind": "drive"},
            ]}),
            _ => {
                let names = [
                    "Atlas",
                    "Desktop",
                    "Documents",
                    "Downloads",
                    "Flare",
                    "Sonara",
                ];
                let entries = names.map(|n| json!({"name": n, "dir": true}));
                json!({"path": "/Users/me", "truncated": false, "entries": entries})
            }
        })
    }))
}

fn far_sessions(machine: &str, params: &Value) -> Value {
    let words = params["words"].as_str().unwrap_or_default().to_lowercase();
    let folder = params["folder"].as_str();
    let inside = params["inside"].as_bool() == Some(true);
    let rows: Vec<Value> = sessions_there(machine)
        .into_iter()
        .enumerate()
        .filter(|(_, s)| {
            let text = format!("{} {}", s.2, s.3).to_lowercase();
            let here = folder.is_none_or(|f| match s.0.strip_prefix(f) {
                Some(rest) => rest.is_empty() != inside,
                None => false,
            });
            here && text.contains(&words)
        })
        .map(|(i, (folder, age, title, line, working))| {
            json!({"id": format!("{}-0000-4000-8000-{i:012}", if machine == MAC { "33333333" } else { "44444444" }),
                "agent": "claude", "title": title, "line": line, "folder": folder, "branch": "main", "age": age,
                "account": null, "why": null, "held": null, "working": working})
        })
        .collect();
    json!({"sessions": rows, "more": false, "cut": false, "late": false})
}
