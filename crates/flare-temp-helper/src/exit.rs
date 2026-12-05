//! How `--install` and `--uninstall` report: through the exit code only (they write no report file), which Flare reads
//! after the UAC prompt, as `sharing.rs` reads its elevated scripts'.
//!
//! - 0: done.
//! - 3010 (`ERROR_SUCCESS_REBOOT_REQUIRED`): done, Windows must restart to finish (PawnIO said so).
//! - [`NOT_ELEVATED`]: the process had no admin rights and could not get them.
//! - [`BAD_ARGS`]: unknown arguments.
//! - [`NO_PAWNIO_FILE`] and [`PAWNIO_HASH`]: PawnIO was needed but no installer was given, or it was not the pinned one.
//! - [`NEWER_INSTALLED`]: a newer helper is installed; nothing was changed (no downgrade).
//! - [`STEP_BASE`] + n: step n failed (the install's steps 1 to 6, the uninstall's 1 to 5).

/// Done, restart Windows to finish.
pub const RESTART: u32 = 3010;
pub const NOT_ELEVATED: u32 = 90;
pub const BAD_ARGS: u32 = 91;
/// PawnIO is needed, and no installer file was handed over.
pub const NO_PAWNIO_FILE: u32 = 92;
/// The installer handed over is not the pinned one (size or SHA-256): nothing was run.
pub const PAWNIO_HASH: u32 = 93;
/// A newer helper than this one is installed (another, older Flare copy ran Install): nothing was changed.
pub const NEWER_INSTALLED: u32 = 94;
/// Step n failed: `STEP_BASE + n`.
pub const STEP_BASE: u32 = 100;

/// The install's steps, in order (the spec's "Install" list).
pub const INSTALL_STEPS: [&str; 6] = [
    "copy the helper to Program Files",
    "install PawnIO",
    "create the service",
    "write the record",
    "add the Apps entry",
    "start the service",
];

/// The uninstall's steps, in order. The Apps entry goes last, so a run that stops half way can be run again from it.
pub const UNINSTALL_STEPS: [&str; 5] = [
    "stop and delete the service",
    "remove PawnIO",
    "remove the record",
    "remove the files",
    "remove the Apps entry",
];

/// What an exit code says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Restart,
    /// PawnIO could not be had (no file, or the wrong file).
    NoPawnIo,
    /// A step failed (its words), or the code is not one of the helper's.
    Failed(String),
}

/// An exit code read strictly. `steps` is [`INSTALL_STEPS`] or [`UNINSTALL_STEPS`].
pub fn read(code: u32, steps: &[&str]) -> Outcome {
    match code {
        0 => Outcome::Done,
        RESTART => Outcome::Restart,
        NO_PAWNIO_FILE | PAWNIO_HASH => Outcome::NoPawnIo,
        NOT_ELEVATED => Outcome::Failed("Windows did not give the helper admin rights".into()),
        NEWER_INSTALLED => {
            Outcome::Failed("found a newer helper already installed; nothing was changed".into())
        }
        c if c > STEP_BASE && c <= STEP_BASE + steps.len() as u32 => {
            Outcome::Failed(format!("could not {}", steps[(c - STEP_BASE - 1) as usize]))
        }
        c => Outcome::Failed(format!("the helper stopped with code {c}")),
    }
}

/// The code for a failed step (1-based).
pub const fn step(n: u32) -> u32 {
    STEP_BASE + n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_pack_and_read_back() {
        assert_eq!(read(0, &INSTALL_STEPS), Outcome::Done);
        assert_eq!(read(3010, &INSTALL_STEPS), Outcome::Restart);
        assert_eq!(read(92, &INSTALL_STEPS), Outcome::NoPawnIo);
        assert_eq!(read(93, &INSTALL_STEPS), Outcome::NoPawnIo);
        assert_eq!(step(3), 103);
        assert_eq!(
            read(step(3), &INSTALL_STEPS),
            Outcome::Failed("could not create the service".into())
        );
        assert_eq!(
            read(step(4), &UNINSTALL_STEPS),
            Outcome::Failed("could not remove the files".into())
        );
        // Step 0, a step past the list and a crash code are not the helper's steps.
        assert!(matches!(read(100, &INSTALL_STEPS), Outcome::Failed(s) if s.contains("code 100")));
        assert!(matches!(read(107, &INSTALL_STEPS), Outcome::Failed(s) if s.contains("code 107")));
        assert!(matches!(
            read(0xC000_0005, &INSTALL_STEPS),
            Outcome::Failed(_)
        ));
        assert!(matches!(read(90, &INSTALL_STEPS), Outcome::Failed(s) if s.contains("admin")));
        assert!(matches!(read(94, &INSTALL_STEPS), Outcome::Failed(s) if s.contains("newer")));
        assert_eq!(
            read(step(5), &UNINSTALL_STEPS),
            Outcome::Failed("could not remove the Apps entry".into())
        );
    }
}
