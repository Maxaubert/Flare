//! A chat's folder, in the words that a tool takes.
//!
//! Codex takes any text as its folder and says nothing: it opens the chat, answers, and only the first command that it runs
//! fails ("the current directory name was invalid", os error 267). That was seen on 2026-12-27 with a folder that had a line
//! end behind it. A folder that is gone or too long gives the same error. So it is looked at before the start.

use std::path::{Component, Path, PathBuf, Prefix};

/// Windows starts no program in a folder with a longer path, also where long paths are switched on.
#[cfg(windows)]
const LONGEST: usize = 258;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// Not there, not a folder, or not a whole path.
    Missing,
    TooLong,
}

/// `folder` as a tool gets it: with the system's own slashes, none at the end, and without the `\\?\` before a drive (a
/// `.cmd` program would start in the Windows folder with that). BLOCKING: it reads the disk, so for a worker.
pub fn start_folder(folder: &Path) -> Result<PathBuf, Bad> {
    let plain = plain(folder);
    // sync-ok: a chat's own worker
    if !plain.is_absolute() || !plain.is_dir() {
        return Err(Bad::Missing);
    }
    // Without that prefix Windows drops a dot or a space at a name's end: that is another folder, and nobody said yes to it.
    #[cfg(windows)]
    {
        let real = |p: &Path| std::fs::canonicalize(p).ok(); // sync-ok: a chat's own worker
        if plain != folder && real(&plain) != real(folder) {
            return Err(Bad::Missing);
        }
    }
    #[cfg(windows)]
    if std::os::windows::ffi::OsStrExt::encode_wide(plain.as_os_str()).count() > LONGEST {
        return Err(Bad::TooLong);
    }
    Ok(plain)
}

fn plain(folder: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in folder.components() {
        match part {
            Component::Prefix(p) => match p.kind() {
                Prefix::VerbatimDisk(d) => out.push(format!("{}:", char::from(d))),
                _ => out.push(p.as_os_str()),
            },
            part => out.push(part),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_not_there_is_no_folder() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").expect("a file");
        for bad in ["", "not/whole"].map(PathBuf::from) {
            assert_eq!(start_folder(&bad), Err(Bad::Missing), "{bad:?}");
        }
        // The line end is what broke Codex's first command.
        let mut line_end = dir.path().as_os_str().to_owned();
        line_end.push("\r");
        for bad in [file, dir.path().join("gone"), line_end.into()] {
            assert_eq!(start_folder(&bad), Err(Bad::Missing), "{bad:?}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn a_slash_at_the_end_goes() {
        assert_eq!(start_folder(Path::new("/tmp/")), Ok("/tmp".into()));
        assert_eq!(start_folder(Path::new("/")), Ok("/".into()));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_is_said_in_plain_words() {
        for (said, is) in [
            ("C:\\", "C:\\"),
            ("C:/Windows/", "C:\\Windows"),
            ("C:\\Windows\\", "C:\\Windows"),
            ("\\\\?\\C:\\Windows", "C:\\Windows"),
            ("\\\\?\\C:\\", "C:\\"),
        ] {
            let got = start_folder(Path::new(said));
            // As text: two paths that are written differently can be equal.
            let got = got.map(|p| p.to_string_lossy().into_owned());
            assert_eq!(got.as_deref(), Ok(is), "{said}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_never_turns_into_another_one() {
        let dir = tempfile::tempdir().expect("a folder");
        let long = dir.path().to_string_lossy();
        let own = |name: &str| PathBuf::from(format!(r"\\?\{long}\{name}"));
        for name in ["a", "a ", "a."] {
            std::fs::create_dir(own(name)).expect("a folder");
        }
        assert_eq!(start_folder(&own("a")), Ok(dir.path().join("a")));
        for name in ["a ", "a."] {
            assert_eq!(start_folder(&own(name)), Err(Bad::Missing), "{name:?}");
            std::fs::remove_dir(own(name)).expect("it goes");
        }
    }

    /// The error itself: no program starts there.
    #[cfg(windows)]
    #[test]
    fn windows_starts_nothing_in_a_folder_that_this_refuses() {
        let starts = |dir: &Path| {
            let mut c = std::process::Command::new("cmd.exe");
            c.args(["/c", "exit"]).current_dir(dir).status()
        };
        let dir = tempfile::tempdir().expect("a folder");
        let mut long = plain(dir.path());
        while long.as_os_str().len() < LONGEST - 60 {
            long.push("a".repeat(50));
        }
        let left = LONGEST - long.as_os_str().len() - 1;
        let (fits, over) = (long.join("b".repeat(left)), long.join("b".repeat(left + 1)));
        std::fs::create_dir_all(&fits).expect("a long folder");
        std::fs::create_dir_all(&over).expect("a longer folder");
        assert!(starts(&fits).is_ok_and(|s| s.success()));
        assert_eq!(start_folder(&fits), Ok(fits));
        assert_eq!(start_folder(&over), Err(Bad::TooLong));
        for bad in [over, dir.path().join("gone")] {
            let error = starts(&bad).expect_err("it cannot start there");
            assert_eq!(error.raw_os_error(), Some(267));
        }
    }
}
