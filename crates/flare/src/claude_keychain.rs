//! Claude Code's logins in the macOS login keychain (rules 1921 to 1929). Claude Code keeps an account's OAuth login as
//! a generic password: service `Claude Code-credentials` for the default account, and `Claude Code-credentials-<hex8>`
//! when `CLAUDE_CONFIG_DIR` is set, `<hex8>` being the first 8 hex digits of the SHA-256 of that variable's text as
//! given (a trailing slash makes another item). Measured on a Mac with Claude Code 2.1.356 on 2026-12-22: the services
//! its `security find-generic-password` calls name, with `CLAUDE_CONFIG_DIR` unset, set, and set with a slash.
//!
//! Flare reads an item's attributes only (whether it is there, when it changed): no secret and no prompt. The one
//! secret read (the quick view's token, an account's plan) and the delete go through `/usr/bin/security`, the program
//! Claude Code itself writes and reads the item with, so the item's access list already trusts it; no secret is ever put
//! in a command line, a log or an error. Everything goes through [`Keychain`], so the tests use a fake and never touch
//! the real keychain. Off macOS [`system`] has no item at all.

use std::ffi::OsStr;

use sha2::{Digest, Sha256};

#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
mod macos;

/// The default account's item.
pub const SERVICE: &str = "Claude Code-credentials";

/// Whether Claude Code keeps its logins in the keychain here (macOS); elsewhere they are `.credentials.json` files.
pub const USED: bool = cfg!(target_os = "macos");

/// The item Claude Code uses for a `CLAUDE_CONFIG_DIR` (`None` or empty: the default account's).
pub fn service_for(config_dir: Option<&OsStr>) -> String {
    match config_dir.filter(|d| !d.is_empty()) {
        None => SERVICE.to_string(),
        Some(d) => {
            let h = Sha256::digest(d.to_string_lossy().as_bytes());
            let hex: String = h.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("{SERVICE}-{hex}")
        }
    }
}

/// An extra account's item (a suffixed one), never the default account's.
pub fn is_extra(service: &str) -> bool {
    service
        .strip_prefix(SERVICE)
        .and_then(|r| r.strip_prefix('-'))
        .is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The keychain as the accounts and the quick view see it.
pub trait Keychain: Send + Sync {
    /// The item's mark: its attributes (account, creation and change times) hashed, so a renewed login reads as a new
    /// mark. `Ok(None)`: there is no item; `Err`: the keychain could not be asked. Never reads the secret, never
    /// prompts. BLOCKING (a keychain query).
    fn mark(&self, service: &str) -> Result<Option<u64>, String>;
    /// The item's secret (Claude Code's credentials JSON), held by the caller only as long as it needs it. BLOCKING (a
    /// program run).
    fn secret(&self, service: &str) -> Option<String>;
    /// Deletes every item of `service`: how many went. BLOCKING (a program run).
    fn delete(&self, service: &str) -> Result<usize, String>;
}

/// Whether the item is there; a keychain that cannot be asked reads as no.
pub fn present(kc: &dyn Keychain, service: &str) -> bool {
    matches!(kc.mark(service), Ok(Some(_)))
}

/// Deletes an extra account's item (rule 1923). The default account's is never deleted here.
pub fn delete_extra(kc: &dyn Keychain, service: &str) -> Result<usize, String> {
    if !is_extra(service) {
        return Err("the default account's login is never deleted".into());
    }
    kc.delete(service)
}

/// No keychain (Windows, Linux): nothing is there, nothing is deleted.
#[cfg(any(not(target_os = "macos"), test))]
pub struct NoKeychain;

#[cfg(any(not(target_os = "macos"), test))]
impl Keychain for NoKeychain {
    fn mark(&self, _service: &str) -> Result<Option<u64>, String> {
        Ok(None)
    }
    fn secret(&self, _service: &str) -> Option<String> {
        None
    }
    fn delete(&self, _service: &str) -> Result<usize, String> {
        Ok(0)
    }
}

/// This system's keychain. A test build has none, so no test that reaches the real door (`accounts::RealIo`, the quick
/// view's reads) ever queries or deletes a real item; the tests pass a [`FakeKeychain`] where it counts.
pub fn system() -> &'static dyn Keychain {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        &macos::MacKeychain
    }
    #[cfg(any(not(target_os = "macos"), test))]
    {
        &NoKeychain
    }
}

/// A keychain in memory for the tests: service, mark and secret per item.
#[cfg(test)]
#[derive(Default)]
pub struct FakeKeychain {
    pub items: std::sync::Mutex<Vec<(String, u64, String)>>,
    pub deleted: std::sync::Mutex<Vec<String>>,
    pub secret_reads: std::sync::Mutex<Vec<String>>,
    /// Every delete fails, as a locked or unreachable keychain would.
    pub fail_delete: bool,
}

#[cfg(test)]
impl FakeKeychain {
    pub fn with(items: &[(&str, u64, &str)]) -> Self {
        Self {
            items: std::sync::Mutex::new(
                items
                    .iter()
                    .map(|(s, m, t)| ((*s).to_string(), *m, (*t).to_string()))
                    .collect(),
            ),
            ..Self::default()
        }
    }
}

#[cfg(test)]
impl Keychain for FakeKeychain {
    fn mark(&self, service: &str) -> Result<Option<u64>, String> {
        Ok(self
            .items
            .lock()
            .unwrap()
            .iter()
            .find(|(s, _, _)| s == service)
            .map(|(_, m, _)| *m))
    }
    fn secret(&self, service: &str) -> Option<String> {
        self.secret_reads.lock().unwrap().push(service.to_string());
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|(s, _, _)| s == service)
            .map(|(_, _, t)| t.clone())
    }
    fn delete(&self, service: &str) -> Result<usize, String> {
        self.deleted.lock().unwrap().push(service.to_string());
        if self.fail_delete {
            return Err("the keychain could not be reached".into());
        }
        let mut items = self.items.lock().unwrap();
        let before = items.len();
        items.retain(|(s, _, _)| s != service);
        Ok(before - items.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 1921: the services Claude Code 2.1.356 asked for on a Mac (2026-12-22), with the hash of the text as given.
    #[test]
    fn the_service_is_claude_codes_own() {
        assert_eq!(service_for(None), "Claude Code-credentials");
        assert_eq!(service_for(Some(OsStr::new(""))), "Claude Code-credentials");
        let dir = "/private/tmp/claude-501/s/108806827308/scratchpad/kc/cfg";
        assert_eq!(
            service_for(Some(OsStr::new(dir))),
            "Claude Code-credentials-d2658428"
        );
        assert_eq!(
            service_for(Some(OsStr::new(&format!("{dir}/")))),
            "Claude Code-credentials-21d09600",
            "a trailing slash is another item"
        );
    }

    /// Rule 1923: only a suffixed item is ever deleted.
    #[test]
    fn the_default_item_is_never_deleted() {
        let kc = FakeKeychain::with(&[
            (SERVICE, 1, "{}"),
            ("Claude Code-credentials-d2658428", 2, "{}"),
        ]);
        assert!(delete_extra(&kc, SERVICE).is_err());
        for bad in [
            "Claude Code-credentials-",
            "Claude Code-credentials-xyz",
            "Claude Code-credentials-d2658428-",
            "Claude Code",
        ] {
            assert!(delete_extra(&kc, bad).is_err(), "{bad}");
        }
        assert_eq!(delete_extra(&kc, "Claude Code-credentials-d2658428"), Ok(1));
        assert!(present(&kc, SERVICE));
        assert_eq!(
            *kc.deleted.lock().unwrap(),
            ["Claude Code-credentials-d2658428"]
        );
    }

    #[test]
    fn no_keychain_has_nothing() {
        assert!(!present(&NoKeychain, SERVICE));
        assert_eq!(NoKeychain.secret(SERVICE), None);
    }

    /// The real login keychain, attributes only (run by hand on a Mac: `--run-ignored only`): a service nobody uses has
    /// no item, and the mark of one that is there stays the same between two looks.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "asks the real login keychain (attributes only)"]
    fn the_real_keychain_answers_with_attributes_only() {
        let kc = macos::MacKeychain;
        assert_eq!(kc.mark("Claude Code-credentials-flare0test"), Ok(None));
        let a = kc.mark(SERVICE);
        assert!(a.is_ok(), "{a:?}");
        assert_eq!(kc.mark(SERVICE), a);
    }
}
