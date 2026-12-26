//! This computer's folders and places for the folder window, read off the UI thread (rule 34). The ports are fakes in a
//! test and in a scene, so neither lists the folders of the PC it runs on.

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use flare_win::side_places::{self, LIMIT};

use crate::past_sessions::{Found, Why};
use crate::places::Place;
use crate::remote_folder::{LIST_LIMIT, Listing, listing_here};
use crate::session_search::Key;

/// Reads the names in a folder.
type List = Arc<dyn Fn(&str) -> Result<Listing, String> + Send + Sync>;

/// What reads this computer's disk for the window. Both BLOCK and run on workers only.
#[derive(Clone)]
pub struct HerePorts {
    pub list: List,
    pub places: Arc<dyn Fn() -> Vec<Place> + Send + Sync>,
    /// How long the window waits for the names of a folder before it says that the folder does not open.
    pub limit: Duration,
}

impl HerePorts {
    pub fn real() -> HerePorts {
        HerePorts {
            list: Arc::new(listing_here),
            places: Arc::new(|| side_places::here(LIMIT)),
            limit: LIST_LIMIT,
        }
    }

    /// Reads nothing: what a window has until it is given the real ones.
    pub fn none() -> HerePorts {
        HerePorts {
            list: Arc::new(|_| Err("nothing is read".into())),
            places: Arc::new(Vec::new),
            limit: LIST_LIMIT,
        }
    }
}

/// What the workers of this computer answer, each with the number of its ask.
pub enum HereMsg {
    Places {
        seq: u64,
        places: Vec<Place>,
    },
    Listed {
        seq: u64,
        answer: Result<Listing, String>,
    },
    Found {
        seq: u64,
        found: Found,
    },
    /// Whether the picked session opens: `why` when it does not.
    Checked {
        seq: u64,
        key: Key,
        why: Option<Why>,
    },
}

/// It prints its kind only: a message holds folders, titles and what was said.
impl std::fmt::Debug for HereMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HereMsg::Places { .. } => "HereMsg::Places",
            HereMsg::Listed { .. } => "HereMsg::Listed",
            HereMsg::Found { .. } => "HereMsg::Found",
            HereMsg::Checked { .. } => "HereMsg::Checked",
        })
    }
}

type Post = Arc<dyn Fn(HereMsg) + Send + Sync>;

/// Lists `dir` on a worker. A folder that does not answer in time is a failure, and its late list is still sent.
pub fn list(ports: &HerePorts, seq: u64, dir: String, post: Post) {
    let (read, limit) = (Arc::clone(&ports.list), ports.limit);
    let failed = Arc::clone(&post);
    let spawned = std::thread::Builder::new()
        .name("flare-folder-wait".into())
        .spawn(move || {
            let say = |answer| post(HereMsg::Listed { seq, answer });
            let (tx, rx) = channel();
            // A second thread reads: a drive that is gone can hold it for a long time.
            let reader = std::thread::Builder::new()
                .name("flare-folder-list".into())
                .spawn(move || {
                    let _ = tx.send(read(&dir));
                });
            if reader.is_err() {
                return say(Err("no worker".into()));
            }
            // sync-ok: the ask's own thread waits for its reader, at most `limit`
            if let Ok(answer) = rx.recv_timeout(limit) {
                return say(answer);
            }
            say(Err("no answer".into()));
            // sync-ok: the ask's own thread waits for the late list; a late failure says nothing new
            if let Ok(late @ Ok(_)) = rx.recv() {
                say(late);
            }
        });
    if let Err(e) = spawned {
        log::warn!("folder window: no worker: {:?}", e.kind());
        let answer = Err("no worker".into());
        failed(HereMsg::Listed { seq, answer });
    }
}

/// Reads the places on a worker.
pub fn places(ports: &HerePorts, seq: u64, post: Post) {
    let read = Arc::clone(&ports.places);
    let spawned = std::thread::Builder::new()
        .name("flare-places-ask".into())
        .spawn(move || {
            let places = read();
            post(HereMsg::Places { seq, places });
        });
    // The window goes on without them: it has the home and the computer.
    if let Err(e) = spawned {
        log::warn!("places: no worker: {:?}", e.kind());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc::Receiver;

    const LONG: Duration = Duration::from_secs(30);

    fn posted() -> (Post, Receiver<HereMsg>) {
        let (tx, rx) = channel();
        let post: Post = Arc::new(move |m| {
            let _ = tx.send(m);
        });
        (post, rx)
    }

    fn listed(rx: &Receiver<HereMsg>) -> (u64, Result<Listing, String>) {
        match rx.recv_timeout(LONG).expect("an answer") {
            HereMsg::Listed { seq, answer } => (seq, answer),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_folder_with_no_answer_fails_in_time_and_its_late_list_still_comes() {
        let (go, held) = channel::<()>();
        let held = Mutex::new(held);
        let ports = HerePorts {
            list: Arc::new(move |dir| {
                let _ = held.lock().unwrap().recv();
                Ok(Listing {
                    path: dir.to_string(),
                    entries: Vec::new(),
                    truncated: false,
                })
            }),
            limit: Duration::from_millis(30),
            ..HerePorts::none()
        };
        let (post, rx) = posted();
        list(&ports, 7, "D:\\gone".into(), post);
        assert!(matches!(listed(&rx), (7, Err(_))));
        go.send(()).unwrap();
        let (seq, late) = listed(&rx);
        assert_eq!((seq, late.unwrap().path.as_str()), (7, "D:\\gone"));
    }

    #[test]
    fn a_message_prints_no_folder_and_no_reason() {
        let answer = Err("a secret folder".into());
        let shown = format!("{:?}", HereMsg::Listed { seq: 1, answer });
        assert_eq!(shown, "HereMsg::Listed");
    }
}
