//! ClaudeSessionLookup: the Claude session lookup of the restore (M6, Task 30).
//!
//! The restore's worker asks it for the session ids of a folder, newest first. It keeps ONLY ids
//! that pass `valid_resume`, BEFORE the plan hands them out by position, so a transcript named
//! `notes & calc.jsonl` is skipped and never takes a tab's slot. This is the first of the three
//! places a resume id is validated (the lookup, `TabHost::spawn`, `SessionManager::spawn`).

use flare_agent::resume::{claude_session_used, claude_sessions_in, store_root, valid_resume};
use flare_tabs::restore::SessionLookup;
use std::path::PathBuf;

/// The reader of Claude's transcript store under a home folder.
pub struct ClaudeSessionLookup {
    pub home: Option<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`: where Claude keeps its store when the user moved it.
    pub config_dir: Option<std::ffi::OsString>,
    /// Flare's profile folder: an extra Claude account's store is `<profile>/accounts/claude/<id>` (rule 1542).
    pub profile: Option<PathBuf>,
}

impl ClaudeSessionLookup {
    pub fn new(home: Option<PathBuf>) -> Self {
        Self {
            home,
            config_dir: None,
            profile: None,
        }
    }

    /// The same lookup, reading an extra Claude account's store in this profile (rule 1542).
    pub fn with_profile(mut self, profile: Option<PathBuf>) -> Self {
        self.profile = profile;
        self
    }

    /// The same lookup, reading the store Claude was told to use.
    pub fn with_config_dir(mut self, config_dir: Option<std::ffi::OsString>) -> Self {
        self.config_dir = config_dir;
        self
    }
}

impl SessionLookup for ClaudeSessionLookup {
    /// BLOCKING (the restore worker).
    fn sessions(&self, cwd: &str) -> Vec<String> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        claude_sessions_in(&store_root(home, self.config_dir.as_deref()), cwd)
            .into_iter()
            .filter(|id| valid_resume(Some(id)).is_some())
            .collect()
    }

    /// BLOCKING (the restore worker): the session's transcript is in the folder's store and holds a message the user
    /// sent (rule 1286); the read is bounded (`claude_session_used`).
    fn used(&self, cwd: &str, id: &str) -> bool {
        let Some(home) = &self.home else {
            return false;
        };
        claude_session_used(&store_root(home, self.config_dir.as_deref()), cwd, id)
    }

    /// BLOCKING (the restore worker): an extra account's tab is looked up in that account's folder (rule 1542), whose
    /// `projects` is a junction to the user's own store (rule 1543), then in the user's own store itself (a folder not
    /// linked yet, or an id that is no account: the shared store).
    fn used_in(&self, cwd: &str, id: &str, account: Option<&str>) -> bool {
        let Some(account) = account else {
            return self.used(cwd, id);
        };
        self.profile
            .as_deref()
            .and_then(|p| crate::accounts::account_dir(p, "claude", account))
            .is_some_and(|dir| claude_session_used(&dir, cwd, id))
            || self.used(cwd, id)
    }
}

/// A lookup that answers with a fixed list for every folder and counts the questions.
#[cfg(test)]
pub struct FixedSessions {
    pub ids: Vec<String>,
    pub asked: std::sync::Mutex<Vec<String>>,
}

#[cfg(test)]
impl FixedSessions {
    pub fn new(ids: &[&str]) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            ids: ids.iter().map(|s| (*s).to_string()).collect(),
            asked: std::sync::Mutex::new(Vec::new()),
        })
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
impl SessionLookup for FixedSessions {
    fn sessions(&self, cwd: &str) -> Vec<String> {
        if let Ok(mut g) = self.asked.lock() {
            g.push(cwd.to_string());
        }
        self.ids.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CLI_HEAD: &str = "{\"type\":\"last-prompt\",\"lastPrompt\":\"hello\"}\n{\"parentUuid\":null,\"isSidechain\":false,\"userType\":\"external\",\"entrypoint\":\"cli\",\"type\":\"user\"}\n";
    const GOOD: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";

    #[test]
    fn the_claude_lookup_skips_ids_that_are_not_session_ids() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = tmp.path().join(".claude").join("projects").join("C--w");
        fs::create_dir_all(&dir).expect("dir");
        let good = dir.join(format!("{GOOD}.jsonl"));
        fs::write(&good, CLI_HEAD).expect("good");
        let bad = dir.join("a & calc.jsonl");
        fs::write(&bad, CLI_HEAD).expect("bad");
        // The bad one is the newest.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&bad)
            .expect("open")
            .set_modified(later)
            .expect("mtime");
        let lookup = ClaudeSessionLookup::new(Some(tmp.path().to_path_buf()));
        assert_eq!(lookup.sessions("C:\\w"), vec![GOOD.to_string()]);
        // A moved store (CLAUDE_CONFIG_DIR) is the one read.
        let cfg = tmp.path().join("moved");
        let moved = cfg.join("projects").join("C--w");
        fs::create_dir_all(&moved).expect("moved");
        fs::write(
            moved.join("0f0e0d0c-2222-4333-8444-955566667777.jsonl"),
            CLI_HEAD,
        )
        .expect("m");
        let lookup = ClaudeSessionLookup::new(Some(tmp.path().to_path_buf()))
            .with_config_dir(Some(cfg.into_os_string()));
        assert_eq!(
            lookup.sessions("C:\\w"),
            vec!["0f0e0d0c-2222-4333-8444-955566667777".to_string()]
        );
        let none = ClaudeSessionLookup::new(None);
        assert!(none.sessions("C:\\w").is_empty());
    }

    /// Rule 1286: the restore's question "was this session used" reads the folder's store: a transcript with a user
    /// message is, an empty one or a missing one is not.
    #[test]
    fn the_claude_lookup_says_a_session_is_used_only_with_a_user_message() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = tmp.path().join(".claude").join("projects").join("C--w");
        fs::create_dir_all(&dir).expect("dir");
        fs::write(dir.join(format!("{GOOD}.jsonl")), CLI_HEAD).expect("good");
        let empty = "0f0e0d0c-2222-4333-8444-955566667777";
        fs::write(dir.join(format!("{empty}.jsonl")), "").expect("empty");
        let lookup = ClaudeSessionLookup::new(Some(tmp.path().to_path_buf()));
        assert!(lookup.used("C:\\w", GOOD));
        assert!(!lookup.used("C:\\w", empty));
        assert!(!lookup.used("C:\\w", "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e50"));
        assert!(!ClaudeSessionLookup::new(None).used("C:\\w", GOOD));
    }

    /// Rules 1542 and 1543: an extra account's tab is looked up in that account's folder in the profile, then in the
    /// user's own store, which every account shares.
    #[test]
    fn an_extra_accounts_session_is_looked_up_in_its_folder_then_the_shared_store() {
        let tmp = tempfile::tempdir().expect("tmp");
        let profile = tmp.path().join("profile");
        let acct = profile
            .join("accounts")
            .join("claude")
            .join("3fa9c2d1")
            .join("projects")
            .join("C--w");
        fs::create_dir_all(&acct).expect("acct");
        fs::write(acct.join(format!("{GOOD}.jsonl")), CLI_HEAD).expect("good");
        let lookup = ClaudeSessionLookup::new(Some(tmp.path().to_path_buf()))
            .with_profile(Some(profile.clone()));
        assert!(lookup.used_in("C:\\w", GOOD, Some("3fa9c2d1")));
        assert!(
            !lookup.used_in("C:\\w", GOOD, None),
            "not in the user's own store"
        );
        assert!(!lookup.used_in("C:\\w", GOOD, Some("0badf00d")));
        assert!(!lookup.used_in("C:\\w", GOOD, Some("../..")));
        assert!(
            !ClaudeSessionLookup::new(Some(tmp.path().to_path_buf())).used_in(
                "C:\\w",
                GOOD,
                Some("3fa9c2d1")
            )
        );
        // A session in the user's own store is found for any account.
        let own = tmp.path().join(".claude").join("projects").join("C--w");
        fs::create_dir_all(&own).expect("own");
        let shared = "0f0e0d0c-2222-4333-8444-955566667777";
        fs::write(own.join(format!("{shared}.jsonl")), CLI_HEAD).expect("shared");
        assert!(lookup.used_in("C:\\w", shared, Some("3fa9c2d1")));
        assert!(lookup.used_in("C:\\w", shared, Some("0badf00d")));
    }
}
