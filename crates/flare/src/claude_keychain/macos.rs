//! The login keychain (rules 1921 to 1929): attributes through the Security framework, the secret and the delete through
//! `/usr/bin/security` (see the parent module).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::process::{Command, Stdio};

use security_framework::item::{ItemClass, ItemSearchOptions, Limit};

use super::Keychain;

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;
/// `security`'s exit code for an item that is not there.
const CLI_NOT_FOUND: i32 = 44;
/// The most items of one service deleted in one go (Claude Code keeps one).
const DELETE_MAX: usize = 8;
const SECURITY: &str = "/usr/bin/security";

pub struct MacKeychain;

impl Keychain for MacKeychain {
    fn mark(&self, service: &str) -> Result<Option<u64>, String> {
        // Attributes only: no data asked for, and an item that would need the person's say is skipped, not prompted.
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .load_attributes(true)
            .load_data(false)
            .skip_authenticated_items(true)
            .limit(Limit::All)
            .search();
        let items = match found {
            Ok(items) => items,
            Err(e) if e.code() == NOT_FOUND => return Ok(None),
            Err(e) => return Err(format!("keychain status {}", e.code())),
        };
        let mut keys: Vec<String> = items
            .iter()
            .filter_map(|r| r.simplify_dict())
            .map(|d| {
                ["acct", "cdat", "mdat"]
                    .iter()
                    .map(|k| d.get(*k).map(String::as_str).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("\u{1f}")
            })
            .collect();
        if keys.is_empty() {
            return Ok(None);
        }
        keys.sort();
        let mut h = DefaultHasher::new();
        keys.hash(&mut h);
        Ok(Some(h.finish()))
    }

    fn secret(&self, service: &str) -> Option<String> {
        // sync-ok: the callers' workers, never the UI thread
        let out = Command::new(SECURITY)
            .args(["find-generic-password", "-s", service, "-w"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output() // sync-ok: the callers' workers, never the UI thread
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout)
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn delete(&self, service: &str) -> Result<usize, String> {
        let mut gone = 0;
        while gone < DELETE_MAX {
            // Only the service name goes in the command line; the item's output is dropped unread.
            // sync-ok: the accounts worker
            let st = Command::new(SECURITY)
                .args(["delete-generic-password", "-s", service])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status() // sync-ok: the accounts worker
                .map_err(|e| format!("security did not run: {e}"))?;
            match st.code() {
                Some(0) => gone += 1,
                Some(CLI_NOT_FOUND) => return Ok(gone),
                c => return Err(format!("security delete ended with {c:?}")),
            }
        }
        // Still items left after DELETE_MAX deletes: say so, so the account is not taken away with a login behind.
        Err(format!("{gone} items deleted and more are left"))
    }
}
