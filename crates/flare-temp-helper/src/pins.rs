//! What Flare and the helper trust, pinned in the build (spec "How PawnIO is obtained"; Max's decision 2026-12-05:
//! download the official installer during the helper install, pin its SHA-256, refuse on a mismatch).
//!
//! The PawnIO installer: namazso/PawnIO.Setup release 2.2.0 (2026-03-15), asset `PawnIO_setup.exe`, 3,410,960 bytes.
//! The hash below is GitHub's own digest for that asset (`gh api repos/namazso/PawnIO.Setup/releases`), and a download
//! on 2026-12-05 hashed to the same value; its Authenticode signature read Valid, signer "namazso.eu" (O=namazso).
//! The address names the version, never `latest`, so a new PawnIO release cannot change what is fetched. A new PawnIO
//! needs a Flare release to move the pin.

use sha2::{Digest, Sha256};

/// The installer's address (one GET, only after the person pressed Install in Flare's sheet).
pub const PAWNIO_SETUP_URL: &str =
    "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe";
/// Its SHA-256, lower-case hex.
pub const PAWNIO_SETUP_SHA256: &str =
    "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";
/// Its size in bytes; a download is cut at [`PAWNIO_SETUP_MAX`].
pub const PAWNIO_SETUP_LEN: u64 = 3_410_960;
/// A download or a copy larger than this is refused before it is hashed.
pub const PAWNIO_SETUP_MAX: u64 = 8 * 1024 * 1024;
/// The installer's silent switches (winget manifest `namazso.PawnIO` 2.2.0).
pub const PAWNIO_SETUP_ARGS: &str = "-install -silent";
/// The PawnIO this build brings; an installed one this new or newer is left alone (and never counted as Flare's).
pub const PAWNIO_VERSION: (u32, u32, u32) = (2, 2, 0);
/// PawnIO's own uninstaller (its Apps entry's QuietUninstallString), under Program Files.
pub const PAWNIO_UNINSTALL: &str = r"PawnIO\uninstall.exe";
pub const PAWNIO_UNINSTALL_ARGS: &str = "-uninstall -silent";

/// Lower-case hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether these bytes are the pinned installer.
pub fn setup_ok(bytes: &[u8]) -> bool {
    bytes.len() as u64 == PAWNIO_SETUP_LEN && sha256_hex(bytes) == PAWNIO_SETUP_SHA256
}

/// PawnIO's `DisplayVersion` ("2.2.0.0") as (major, minor, patch); none when it does not parse.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.trim().split('.').map(|p| p.parse::<u32>());
    let major = it.next()?.ok()?;
    let minor = it.next().unwrap_or(Ok(0)).ok()?;
    let patch = it.next().unwrap_or(Ok(0)).ok()?;
    Some((major, minor, patch))
}

/// Whether an installed PawnIO of this `DisplayVersion` is new enough to keep.
pub fn pawnio_current(display_version: &str) -> bool {
    parse_version(display_version).is_some_and(|v| v >= PAWNIO_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pin_names_the_versioned_release() {
        assert_eq!(
            PAWNIO_SETUP_URL,
            "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe"
        );
        assert!(!PAWNIO_SETUP_URL.contains("latest"));
        assert_eq!(PAWNIO_SETUP_SHA256.len(), 64);
        const { assert!(PAWNIO_SETUP_LEN < PAWNIO_SETUP_MAX) };
    }

    #[test]
    fn sha256_is_lower_hex() {
        // The SHA-256 of "abc" (FIPS 180-2, appendix B.1).
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(!setup_ok(b"abc"), "wrong size and hash");
        assert!(
            !setup_ok(&vec![0u8; PAWNIO_SETUP_LEN as usize]),
            "right size, wrong hash"
        );
    }

    #[test]
    fn pawnio_2_2_0_or_newer_is_kept() {
        assert_eq!(parse_version("2.2.0.0"), Some((2, 2, 0)));
        assert!(pawnio_current("2.2.0.0"), "Max's PC, 2026-12-05");
        assert!(pawnio_current("2.10"));
        assert!(pawnio_current("3"));
        assert!(!pawnio_current("2.1.0.0"));
        assert!(!pawnio_current("2.0.1"));
        assert!(!pawnio_current(""));
        assert!(!pawnio_current("x.y"));
    }
}
