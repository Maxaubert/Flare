//! Flare's CPU temperature helper (issue #354; spec `docs/superpowers/specs/2026-12-05-cpu-temp-helper.md`).
//!
//! One exe, `flare-temp-helper.exe`, in four modes: `--service` (run by Windows as LocalSystem), `--install` and
//! `--uninstall` (run elevated, once, after Windows' own UAC prompt) and `--self-test` (CI). The service reads the AMD
//! CPU's own temperature sensor through the PawnIO driver and hands out one fixed 32-byte frame on a read-only pipe.
//!
//! What it can do is fixed at build time (rules 1480 to 1484): it loads only the PawnIO module `AMDFamily17.bin` built
//! into it (its SHA-256 pinned), calls only `ioctl_read_smn`, only at the offsets in [`cpu::Plan::offsets`]; the pipe
//! reads nothing a client sends. No argument, environment variable or file changes the pipe name, its ACL, the module
//! or the offsets: the binary passes constants, the tests call the library with their own.
//!
//! The pure parts (sensor maths, the CPU check, the frame, the driver's wire format, the pins, the exit codes, the
//! sampler with its rate limit and idle close) build and are tested on every system; Flare uses them too.

pub mod cpu;
pub mod exit;
pub mod frame;
pub mod install_plan;
pub mod pawnio;
pub mod pins;
pub mod sampler;
pub mod sensor;

#[cfg(windows)]
pub mod win;

/// The helper's own version, in the frame and the registry record: major * 100 + minor (1.0 is 100).
pub const HELPER_VERSION: u16 = 100;

/// "1.0" for 100.
pub fn version_text(v: u16) -> String {
    format!("{}.{}", v / 100, v % 100)
}

/// The service's name in the Service Control Manager.
pub const SERVICE_NAME: &str = "FlareTempHelper";
/// Its display name in services.msc.
pub const SERVICE_DISPLAY: &str = "Flare CPU temperature helper";
/// The name in Windows' Apps list (Settings > Apps), whose uninstall runs `--uninstall`.
pub const APPS_NAME: &str = "Flare CPU temperature helper";
/// The pipe. Fixed: no argument changes it in the shipped exe.
pub const PIPE_NAME: &str = r"\\.\pipe\flare-temp-helper-v1";
/// The folder under Program Files (admin-only write, rule 1480).
pub const INSTALL_DIR: &str = "Flare Helper";
/// The exe's file name, beside Flare.exe and in the folder above.
pub const EXE_NAME: &str = "flare-temp-helper.exe";
/// The registry record, under HKLM (64-bit view).
pub const RECORD_KEY: &str = r"SOFTWARE\Flare\TempHelper";
/// The Apps entry, under HKLM's Uninstall key.
pub const APPS_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\FlareTempHelper";
/// PawnIO's own Apps entry (its installer writes it; read only).
pub const PAWNIO_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_reads_as_major_dot_minor() {
        assert_eq!(version_text(100), "1.0");
        assert_eq!(version_text(203), "2.3");
        assert_eq!(HELPER_VERSION, 100);
    }

    /// The names that cross into Windows are fixed literals (written here by hand, not from the constants' code).
    #[test]
    fn the_names_are_fixed() {
        assert_eq!(PIPE_NAME, "\\\\.\\pipe\\flare-temp-helper-v1");
        assert_eq!(SERVICE_NAME, "FlareTempHelper");
        assert_eq!(INSTALL_DIR, "Flare Helper");
        assert_eq!(EXE_NAME, "flare-temp-helper.exe");
    }
}
