//! The places a folder window shows at its side (`flare_win::side_places`): this computer's own, and a linked
//! computer's as its `remote.places` names them. Nothing of them is logged.

use std::sync::Arc;

use flare_ctl::remote::{PLACE_NAME_MAX, PLACES_MAX};
use flare_ctl::text::clean_text;
use flare_win::side_places::{self, LIMIT};
use serde_json::{Value, json};

pub use flare_win::side_places::{Place, PlaceKind};

use crate::remote_status::host_folder;

/// Reads this computer's places on a worker (rule 34); `post` is called once, within [`LIMIT`].
#[allow(dead_code)] // the history search and the folder window call it
pub fn start(post: Arc<dyn Fn(Vec<Place>) + Send + Sync>) {
    let answer = Arc::clone(&post);
    let spawned = std::thread::Builder::new()
        .name("flare-places-ask".into())
        .spawn(move || answer(side_places::here(LIMIT)));
    if let Err(e) = spawned {
        log::warn!("places: no worker: {:?}", e.kind());
        post(Vec::new());
    }
}

/// The answer of `remote.places`. A pinned folder on a server is left out: the other computer never opens one.
pub fn to_json(places: &[Place]) -> Value {
    let list: Vec<Value> = places
        .iter()
        .filter(|p| host_folder(&p.path))
        .take(PLACES_MAX)
        .map(|p| {
            json!({
                "name": clean_text(&p.name, PLACE_NAME_MAX),
                "path": p.path,
                "kind": p.kind.word(),
            })
        })
        .collect();
    json!({ "places": list })
}

/// Another computer's places, read and never trusted: at most [`PLACES_MAX`], each a safe path with a name. `None` for
/// an answer that is no list.
pub fn parse(v: &Value) -> Option<Vec<Place>> {
    let all = v["places"].as_array()?;
    Some(
        all.iter()
            .take(PLACES_MAX)
            .filter_map(|p| {
                let path = p["path"].as_str().filter(|p| host_folder(p))?;
                let name = clean_text(p["name"].as_str()?, PLACE_NAME_MAX);
                (!name.is_empty()).then(|| Place {
                    name,
                    path: path.to_string(),
                    kind: PlaceKind::parse(p["kind"].as_str().unwrap_or_default()),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str, path: &str, kind: PlaceKind) -> Place {
        Place {
            name: name.into(),
            path: path.into(),
            kind,
        }
    }

    #[test]
    fn places_cross_the_link_and_a_server_folder_does_not() {
        let own = [
            place("Work", "C:\\work", PlaceKind::Folder),
            place("Share", "\\\\server\\share", PlaceKind::Folder),
            place("Local Disk (C:)", "C:\\", PlaceKind::Drive),
        ];
        let there = parse(&to_json(&own)).expect("a list");
        assert_eq!(there, [own[0].clone(), own[2].clone()]);
    }

    #[test]
    fn an_answer_is_read_and_never_trusted() {
        let v = json!({"places": [
            {"name": "ok\u{202e}\n x", "path": "/work", "kind": "hologram"},
            {"name": "server", "path": "//server/share"},
            {"name": "bad", "path": "/a\nb"},
            {"name": "", "path": "/a"},
            {"path": "/a"},
            7,
        ]});
        let got = parse(&v).expect("a list");
        assert_eq!(got, [place("ok x", "/work", PlaceKind::Folder)]);
        assert!(parse(&json!({"places": "x"})).is_none());
        let many: Vec<Value> = (0..PLACES_MAX + 9)
            .map(|n| json!({"name": "n", "path": format!("/{n}")}))
            .collect();
        assert_eq!(
            parse(&json!({ "places": many })).map(|p| p.len()),
            Some(PLACES_MAX)
        );
    }
}
