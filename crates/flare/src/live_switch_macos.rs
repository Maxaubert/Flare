//! The live switch's logins on macOS (rule 1931): Claude Code keeps its login in the login keychain, as the
//! generic-password item "Claude Code-credentials" (account: the user's name), and an account run with
//! `CLAUDE_CONFIG_DIR` in the item named for that folder. Read and written here through the Security framework
//! (`SecItemCopyMatching`, `SecItemUpdate`, `SecItemAdd`, `SecItemDelete`): a login never goes through a program's
//! arguments, a file or a log.
//!
//! The live item is only ever changed, never made (rule 1932): an item Flare made would be Flare's alone, and
//! Claude Code's own reads of it could ask the person.

use std::path::Path;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::date::CFDate;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use security_framework::item::{
    ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, ItemUpdateOptions, ItemUpdateValue,
    Limit, SearchResult, update_item,
};

/// The live item's service, Claude Code's.
pub const SERVICE: &str = "Claude Code-credentials";

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;
/// `errSecDuplicateItem`.
const DUPLICATE: i32 = -25299;
/// Seconds from 1970 to 2001, the Core Foundation epoch.
const CF_EPOCH: f64 = 978_307_200.0;

/// The keychain items of the logins: `service` is the live one, a parked folder's is `service` and the folder's
/// suffix ([`parked_service`]). The real ones are [`Items::real`]; a test gives a scratch service of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Items {
    pub service: String,
    pub account: String,
}

impl Items {
    /// Claude Code's items for this user. None without a user name.
    pub fn real() -> Option<Items> {
        let account = user_name()?;
        Some(Items {
            service: SERVICE.to_string(),
            account,
        })
    }

    /// The live login's item: changed, never made.
    pub fn live(&self) -> Item {
        Item {
            service: self.service.clone(),
            account: self.account.clone(),
            create: false,
        }
    }

    /// The parked login of the account whose folder is `dir`: the item Claude Code makes when it runs with `dir` as
    /// its `CLAUDE_CONFIG_DIR` (an extra account's sign-in writes it), made by Flare when there is none.
    pub fn parked(&self, dir: &Path) -> Item {
        Item {
            service: parked_service(&self.service, dir),
            account: self.account.clone(),
            create: true,
        }
    }
}

/// The service of the item Claude Code keeps for the config folder `dir`: `<service>-<first 8 hex of the SHA-256 of
/// the folder's path>`.
pub fn parked_service(service: &str, dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(dir.to_string_lossy().as_bytes());
    let hex: String = h.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{service}-{hex}")
}

/// The user's login name: `$USER`, else the password database's.
fn user_name() -> Option<String> {
    if let Some(u) = std::env::var_os("USER").and_then(|u| u.into_string().ok())
        && !u.is_empty()
    {
        return Some(u);
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; the name is copied out at once.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_name.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr((*pw).pw_name)
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

/// One generic-password item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub service: String,
    pub account: String,
    /// Whether a write may make the item when there is none.
    pub create: bool,
}

fn io_err(e: security_framework::base::Error) -> std::io::Error {
    std::io::Error::other(format!("keychain: {}", e.code()))
}

impl Item {
    /// A test never touches Claude Code's real items: a scratch service only.
    fn guard(&self) {
        #[cfg(test)]
        assert!(
            !self.service.starts_with(SERVICE),
            "a test touched the real keychain item"
        );
    }

    fn query(&self) -> ItemSearchOptions {
        let mut q = ItemSearchOptions::new();
        q.class(ItemClass::generic_password())
            .service(&self.service)
            .account(&self.account);
        q
    }

    /// The item's bytes; None when there is no item.
    pub fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        self.guard();
        let mut q = self.query();
        q.load_data(true).limit(Limit::Max(1));
        // sync-ok: the accounts worker
        match q.search() {
            Ok(found) => Ok(found.into_iter().find_map(|r| match r {
                SearchResult::Data(b) => Some(b),
                _ => None,
            })),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(io_err(e)),
        }
    }

    /// Sets the item's bytes: changes the item, or makes it when it may ([`Item::create`]).
    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.guard();
        let mut to = ItemUpdateOptions::new();
        to.set_value(ItemUpdateValue::Data(CFData::from_buffer(bytes)));
        // sync-ok: the accounts worker
        match update_item(&self.query(), &to) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND && self.create => {
                let mut add = ItemAddOptions::new(ItemAddValue::Data {
                    class: ItemClass::generic_password(),
                    data: CFData::from_buffer(bytes),
                });
                add.set_service(&self.service)
                    .set_account_name(&self.account)
                    .set_label(&self.service);
                // sync-ok: the accounts worker
                match add.add() {
                    Ok(()) => Ok(()),
                    // Made meanwhile (a sign-in): changed instead.
                    Err(e) if e.code() == DUPLICATE => {
                        update_item(&self.query(), &to).map_err(io_err)
                    }
                    Err(e) => Err(io_err(e)),
                }
            }
            Err(e) if e.code() == NOT_FOUND => Err(std::io::Error::other(
                "keychain: no item to change, and this one is never made",
            )),
            Err(e) => Err(io_err(e)),
        }
    }

    /// Deletes the item; none there is fine. The live item ([`Item::create`] false) is never deleted (rule 1932): it is
    /// Claude Code's own, and a switch that found none wrote none, so a roll back has nothing to take away.
    pub fn remove(&self) -> std::io::Result<()> {
        self.guard();
        if !self.create {
            return Ok(());
        }
        // sync-ok: the accounts worker
        match self.query().delete() {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }

    /// The item's modification date in whole Unix seconds, read from its attributes only (no secret, no prompt).
    pub fn stamp(&self) -> Option<i64> {
        self.guard();
        let mut q = self.query();
        q.load_attributes(true).limit(Limit::Max(1));
        // sync-ok: the accounts worker
        let found = q.search().ok()?;
        found.into_iter().find_map(|r| match r {
            SearchResult::Dict(d) => modified(&d),
            _ => None,
        })
    }
}

/// `mdat` of an item's attributes.
fn modified(d: &CFDictionary) -> Option<i64> {
    // SAFETY: the dictionary is the search's own, with CFString keys and CFType values.
    let d: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_get_rule(d.as_concrete_TypeRef().cast()) };
    // `kSecAttrModificationDate`'s value.
    let v = d.find(CFString::from_static_string("mdat"))?;
    let date = v.downcast::<CFDate>()?;
    Some((date.abs_time() + CF_EPOCH).floor() as i64)
}

#[cfg(test)]
#[path = "live_switch_macos_tests.rs"]
mod tests;
