//! The PawnIO driver's wire format (namazso/PawnIO `PawnIO/include/pawnio_um.h` and LHM's `PawnIo.cs`, read
//! 2026-12-05) and the one module the helper loads.
//!
//! - The device is `\\?\GLOBALROOT\Device\PawnIO`; its ACL admits only SYSTEM and Administrators, on purpose.
//! - `CTL_CODE(41394, fn, METHOD_BUFFERED, FILE_ANY_ACCESS)`: LOAD_BINARY is fn 0x821, EXECUTE_FN fn 0x841.
//! - EXECUTE's input is a 32-byte ASCII function name (NUL-padded, 31 characters at most) and then little-endian i64
//!   arguments; its output is i64 values.
//! - One handle holds one loaded module; closing the handle unloads the module (not the driver).
//!
//! Rule 1482: the only function this crate can name is [`FN_READ_SMN`]; the request is built only by
//! [`read_smn_request`], with an offset from `cpu::Plan::offsets`.

/// The driver's device type.
pub const DEVICE_TYPE: u32 = 41394;

/// `CTL_CODE(DEVICE_TYPE, function, METHOD_BUFFERED (0), FILE_ANY_ACCESS (0))`.
pub const fn ctl_code(function: u32) -> u32 {
    (DEVICE_TYPE << 16) | (function << 2)
}

/// Loads a signed module into the handle.
pub const IOCTL_LOAD_BINARY: u32 = ctl_code(0x821);
/// Calls one of the loaded module's `ioctl_*` functions.
pub const IOCTL_EXECUTE_FN: u32 = ctl_code(0x841);

/// The device path.
pub const DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";

/// The one function the helper calls.
pub const FN_READ_SMN: &str = "ioctl_read_smn";

/// The function name's field.
const NAME_LEN: usize = 32;

/// An EXECUTE input: the NUL-padded name, then each argument as a little-endian i64. A name of 32 characters or more
/// (no room for its NUL) is refused.
fn execute_input(name: &str, args: &[i64]) -> Option<Vec<u8>> {
    if name.len() >= NAME_LEN || !name.is_ascii() {
        return None;
    }
    let mut b = vec![0u8; NAME_LEN];
    b[..name.len()].copy_from_slice(name.as_bytes());
    for a in args {
        b.extend_from_slice(&a.to_le_bytes());
    }
    Some(b)
}

/// The EXECUTE input of `ioctl_read_smn` at `offset`: 40 bytes. Its output is one i64 whose low 32 bits are the
/// register.
pub fn read_smn_request(offset: u32) -> [u8; 40] {
    let v = execute_input(FN_READ_SMN, &[i64::from(offset)]).expect("the name fits");
    let mut b = [0u8; 40];
    b.copy_from_slice(&v);
    b
}

/// The register from EXECUTE's 8-byte output.
pub fn smn_value(out: [u8; 8]) -> u32 {
    (u64::from_le_bytes(out) & 0xFFFF_FFFF) as u32
}

/// `AMDFamily17.bin` from namazso/PawnIO.Modules release 0.2.12 (2026-11-17, `release_0_2_12.zip`, whose GitHub digest
/// sha256:09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d matched the download, 2026-12-05). Signed by
/// namazso; the official driver checks that signature at load. LGPL-2.1-or-later (`module/COPYING-LGPL-2.1.txt`,
/// source https://github.com/namazso/PawnIO.Modules).
pub static MODULE: &[u8] = include_bytes!("../module/AMDFamily17.bin");

/// The module's SHA-256, pinned (rule 1482).
pub const MODULE_SHA256: &str = "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91";

/// Whether the built-in module is the pinned one (the service refuses to load anything else).
pub fn module_ok() -> bool {
    crate::pins::sha256_hex(MODULE) == MODULE_SHA256
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codes as literals (LHM's `PawnIo.cs`: `41394u << 16`, `0x821 << 2`, `0x841 << 2`).
    #[test]
    fn the_ioctl_codes_are_the_drivers() {
        assert_eq!(IOCTL_LOAD_BINARY, 0xA1B2_2084);
        assert_eq!(IOCTL_EXECUTE_FN, 0xA1B2_2104);
        assert_eq!(DEVICE_PATH, "\\\\?\\GLOBALROOT\\Device\\PawnIO");
    }

    #[test]
    fn the_execute_input_is_the_padded_name_then_le_i64s() {
        let b = read_smn_request(0x0005_9800);
        assert_eq!(&b[..14], b"ioctl_read_smn");
        assert!(b[14..32].iter().all(|x| *x == 0), "NUL padding");
        assert_eq!(&b[32..], &[0x00, 0x98, 0x05, 0, 0, 0, 0, 0]);
        // A name of 32 or more characters has no room for its NUL.
        assert!(execute_input(&"a".repeat(31), &[]).is_some());
        assert_eq!(execute_input(&"a".repeat(32), &[]), None);
        assert_eq!(execute_input("smn_é", &[]), None, "ASCII only");
        assert_eq!(execute_input("f", &[-1, 2]).unwrap().len(), 48);
    }

    #[test]
    fn the_value_is_the_low_32_bits() {
        assert_eq!(
            smn_value(0xFFFF_FFFF_1234_5678u64.to_le_bytes()),
            0x1234_5678
        );
    }

    /// The module's bytes match the pin, so a changed file fails here and in the service.
    #[test]
    fn the_module_matches_its_pin() {
        assert_eq!(MODULE.len(), 10_652);
        assert!(module_ok());
    }

    /// Rule 1482: no code in this crate names an MSR write or another module function than `ioctl_read_smn`.
    #[test]
    fn no_source_names_another_driver_function() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let forbidden = [
            concat!("write", "_msr"),
            concat!("read", "_msr"),
            concat!("write", "_smn"),
        ];
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for f in forbidden {
                    assert!(!text.contains(f), "{} names {f}", p.display());
                }
                let calls = text.matches(concat!("\"ioctl", "_")).count();
                let allowed = text.matches(concat!("\"ioctl", "_read_smn\"")).count();
                assert_eq!(
                    calls,
                    allowed,
                    "{} names another ioctl_ function",
                    p.display()
                );
            }
        }
    }
}
