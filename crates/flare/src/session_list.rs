//! The session list for the person's own tools (`flare sessions`, issue #61): the rows `sessions.list` answers with,
//! their JSON, and the key that opens the method.
//!
//! The list names every tab with its folder and its agent's session, so no permission opens it: only a caller that
//! shows this run's key gets it (`Grant::Lister`). The key is new at every start and is kept in the profile, readable
//! by this user only. The answer never holds a question, a prompt, a panel, a tab's id or its secret. Its shape is the
//! contract in `docs/surfaces/protocol.md` (`sessions.list`).

use std::path::Path;

use flare_agent::signal::is_session_id;
use serde_json::{Value, json};

/// The JSON's version: raised when a field goes or changes its meaning, not when one is added.
pub const VERSION: u32 = 1;

/// The file the list key is kept in, in the profile folder.
pub const KEY_FILE: &str = "session-list.key";

/// One tab of the list.
pub struct Row {
    pub name: String,
    /// The tab's folder; for a remote tab a folder of its machine.
    pub folder: String,
    /// The id in `machines.json` of the machine a remote tab runs on.
    pub machine: Option<String>,
    /// `claude`, `codex` or `agy`; None with no agent, and for one Flare cannot name.
    pub agent: Option<&'static str>,
    pub session: Option<String>,
    /// `AgentHub::listed_state`'s word.
    pub state: &'static str,
    /// When the state last changed, in milliseconds since the Unix epoch.
    pub changed_ms: u64,
}

/// The answer of `sessions.list`. `own` says that the list is the caller's own tab only.
pub fn to_json(rows: &[Row], own: bool) -> Value {
    let tabs: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "folder": r.folder,
                "machine": r.machine,
                "agent": r.agent,
                "session": r.session.as_deref().filter(|s| is_session_id(s)),
                "state": r.state,
                "changed_at": flare_diag::writer::format_iso(r.changed_ms),
            })
        })
        .collect();
    json!({
        "version": VERSION,
        "scope": if own { "own" } else { "all" },
        "tabs": tabs,
    })
}

/// Writes this run's list key into the profile, as the bridge key is written. Startup only.
pub fn write_key(profile: &Path, key: &str) -> std::io::Result<()> {
    crate::remote_host::write_key_file(&profile.join(KEY_FILE), key)
}

/// Reads the profile's list key (`flare sessions`). None when no Flare wrote one.
pub fn read_key(profile: &Path) -> Option<String> {
    crate::remote_host::read_key_file(&profile.join(KEY_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9";

    fn plain() -> Row {
        Row {
            name: "notes".into(),
            folder: "C:\\notes".into(),
            machine: None,
            agent: None,
            session: None,
            state: "none",
            changed_ms: 1_700_000_002_000,
        }
    }

    /// The example answer in the contract, `docs/surfaces/protocol.md`.
    fn documented() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/surfaces/protocol.md");
        let doc = std::fs::read_to_string(path).unwrap();
        let (_, section) = doc.split_once("### sessions.list").unwrap();
        let (_, block) = section.split_once("```json").unwrap();
        let (block, _) = block.split_once("```").unwrap();
        serde_json::from_str(block).unwrap()
    }

    #[test]
    fn the_list_has_the_documented_shape() {
        let rows = [
            Row {
                name: "work".into(),
                folder: "C:\\work".into(),
                agent: Some("claude"),
                session: Some(SID.into()),
                state: "working",
                changed_ms: 1_700_000_000_123,
                ..plain()
            },
            Row {
                name: "p".into(),
                folder: "/Users/me/p".into(),
                machine: Some("mac".into()),
                agent: Some("codex"),
                state: "question",
                changed_ms: 1_700_000_001_000,
                ..plain()
            },
            plain(),
        ];
        assert_eq!(
            to_json(&rows, false),
            json!({
                "version": 1,
                "scope": "all",
                "tabs": [
                    {
                        "name": "work",
                        "folder": "C:\\work",
                        "machine": null,
                        "agent": "claude",
                        "session": SID,
                        "state": "working",
                        "changed_at": "2023-11-14T22:13:20.123Z",
                    },
                    {
                        "name": "p",
                        "folder": "/Users/me/p",
                        "machine": "mac",
                        "agent": "codex",
                        "session": null,
                        "state": "question",
                        "changed_at": "2023-11-14T22:13:21.000Z",
                    },
                    {
                        "name": "notes",
                        "folder": "C:\\notes",
                        "machine": null,
                        "agent": null,
                        "session": null,
                        "state": "none",
                        "changed_at": "2023-11-14T22:13:22.000Z",
                    },
                ],
            })
        );
        assert_eq!(to_json(&rows, false), documented());
        assert_eq!(
            to_json(&[], true),
            json!({"version": 1, "scope": "own", "tabs": []})
        );
    }

    #[test]
    fn a_session_that_is_no_session_id_is_null() {
        for bad in ["new", "", "../../x", "B44E954E-A9CF-4BA9-A3C0-99EC6795D1D9"] {
            let row = Row {
                session: Some(bad.into()),
                ..plain()
            };
            let v = to_json(&[row], false);
            assert_eq!(v["tabs"][0]["session"], Value::Null, "{bad:?}");
        }
    }

    #[test]
    fn the_list_key_is_written_whole_beside_the_bridge_key() {
        use crate::remote_host::{BRIDGE_KEY_FILE, read_bridge_key};
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_key(dir.path()), None);
        write_key(dir.path(), "secret-1").unwrap();
        write_key(dir.path(), "secret-2").unwrap();
        assert_eq!(read_key(dir.path()).as_deref(), Some("secret-2"));
        assert!(!dir.path().join("session-list.key.tmp").exists());
        assert_ne!(KEY_FILE, BRIDGE_KEY_FILE);
        assert_eq!(read_bridge_key(dir.path()), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
