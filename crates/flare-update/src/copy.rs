//! The words of the update button and its window, one function per string. The words are those of the picked mockup
//! (issue #502, "Like Wind"). Pure: the controller builds its view from these and nothing else says a word in the
//! update UI.

use crate::types::{Fail, Phase};

/// The button over New tab (the title bar while the sidebar is away).
pub fn button_label(v: &str, phase: Phase, pct: u8) -> String {
    match phase {
        Phase::Idle => format!("Update to {v}"),
        Phase::Downloading => format!("Downloading {pct}%"),
        Phase::Checking => "Checking".to_string(),
        Phase::Ready => "Restart to update".to_string(),
        Phase::Restarting => "Restarting".to_string(),
        Phase::Failed(Fail::Preview) => format!("Update to {v}"),
        Phase::Failed(_) => "Update failed".to_string(),
    }
}

/// The window's title.
pub fn title(v: &str, phase: Phase, aborting: bool) -> String {
    match phase {
        _ if aborting => "Stopping the download".to_string(),
        Phase::Idle => format!("Flare {v}"),
        Phase::Downloading => format!("Downloading Flare {v}"),
        Phase::Checking => "Checking the download".to_string(),
        Phase::Ready => format!("Flare {v} is ready"),
        Phase::Restarting => format!("Installing Flare {v}"),
        Phase::Failed(Fail::Preview) => "This was a preview".to_string(),
        Phase::Failed(Fail::Install) => "The update did not start".to_string(),
        Phase::Failed(_) => "The download failed".to_string(),
    }
}

/// The line under the title. While the update is only on offer the header has the release's own line instead.
pub fn sub(current: &str, phase: Phase) -> String {
    match phase {
        Phase::Idle => String::new(),
        Phase::Downloading => "Your tabs keep running.".to_string(),
        Phase::Checking => "Making sure that it is the file we published.".to_string(),
        Phase::Ready => "Flare closes, installs it and opens again with your tabs.".to_string(),
        Phase::Restarting => "Flare closes now and opens again with your tabs.".to_string(),
        Phase::Failed(f) => fail_line(f, current),
    }
}

/// What went wrong, and that the version you have is still there.
pub fn fail_line(f: Fail, current: &str) -> String {
    let what = match f {
        Fail::Offline => "GitHub did not answer.",
        Fail::Damaged => "The file was not the one we published, so it was removed.",
        Fail::Busy => "The last download is still stopping. Try again in a moment.",
        Fail::Download => "The file could not be saved.",
        Fail::Install => "The installer could not start.",
        Fail::Preview => return "Nothing was downloaded or installed.".to_string(),
    };
    format!("{what} You still have {current}.")
}

/// A size as a person reads it: whole megabytes, one decimal under ten.
pub fn mb(bytes: u64) -> String {
    let v = bytes as f64 / 1_000_000.0;
    if v < 9.95 {
        format!("{v:.1} MB")
    } else {
        format!("{v:.0} MB")
    }
}

/// "From 0.2.0, 38 MB" under the list.
pub fn from_line(current: &str, size: u64) -> String {
    if size == 0 {
        format!("From {current}")
    } else {
        format!("From {current}, {}", mb(size))
    }
}

/// How far the download is: "16.0 of 38 MB", or the percentage when the size is unknown.
pub fn amount(pct: u8, size: u64) -> String {
    if size == 0 {
        return format!("{pct}%");
    }
    let got = size as f64 * f64::from(pct) / 100.0 / 1_000_000.0;
    format!("{got:.1} of {}", mb(size))
}

/// After an update.
pub fn now_line(v: &str) -> String {
    format!("Flare is now {v}")
}
/// The restart did not bring the new version.
pub fn not_installed_line(v: &str) -> String {
    format!("Flare {v} was not installed")
}
pub const WHATS_NEW: &str = "What's new";
pub const LATER: &str = "Later";
pub const DOWNLOAD: &str = "Download";
pub const CANCEL: &str = "Cancel";
pub const RESTART: &str = "Restart to update";
pub const CLOSE: &str = "Close";
pub const TRY_AGAIN: &str = "Try again";
pub const OK: &str = "OK";

// ---- Build ready (2026-10-29, one click since 2026-11-10): a build the agent staged --------------

/// The staged build's chip; a click installs it.
pub const STAGED_CHIP: &str = "Build ready";
/// The chip's accessible name.
pub const STAGED_CHIP_ARIA: &str = "Build ready, click to install and restart";
/// The toast before the install, and its button.
pub const STAGED_COUNTDOWN: &str = "Installing the new build and restarting";
pub const STAGED_CANCEL: &str = "Cancel";
/// A swap that failed and put everything back.
pub const STAGED_FAILED: &str = "The build could not be installed; nothing changed";
/// The chip's accessible name while an agent's install waits for every agent to be idle (2026-11-20).
pub const STAGED_CHIP_ARMED_ARIA: &str =
    "Build ready, installs when every agent is idle; click to install now";

/// Said once when an agent asks for the install (`install.staged`): it waits for every agent to be idle.
pub fn staged_armed(commit: &str) -> String {
    format!("Build {commit} installs when every agent is idle")
}

/// Said once by the first start of a new build.
pub fn staged_installed(commit: &str) -> String {
    format!("Installed {commit}")
}

/// Said once by the old build after the last-good guard put it back.
pub fn staged_rolled_back(commit: &str) -> String {
    format!("Build {commit} did not start, so the last build is back")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_megabytes_and_an_unknown_size_is_left_out() {
        assert_eq!(mb(38_200_000), "38 MB");
        assert_eq!(mb(4_260_000), "4.3 MB");
        assert_eq!(from_line("0.2.0", 38_200_000), "From 0.2.0, 38 MB");
        assert_eq!(from_line("0.2.0", 0), "From 0.2.0");
        assert_eq!(amount(42, 38_000_000), "16.0 of 38 MB");
        assert_eq!(amount(42, 0), "42%");
    }

    /// Every failure says that the version you have is still there.
    #[test]
    fn a_failure_names_the_version_that_is_still_there() {
        for f in [
            Fail::Offline,
            Fail::Damaged,
            Fail::Busy,
            Fail::Download,
            Fail::Install,
        ] {
            assert!(fail_line(f, "0.2.0").ends_with("You still have 0.2.0."));
        }
    }

    #[test]
    fn the_staged_build_words() {
        assert_eq!(staged_installed("abc1234"), "Installed abc1234");
        assert_eq!(
            staged_armed("abc1234"),
            "Build abc1234 installs when every agent is idle"
        );
        assert_eq!(
            staged_rolled_back("abc1234"),
            "Build abc1234 did not start, so the last build is back"
        );
        for s in [
            STAGED_CHIP,
            STAGED_CHIP_ARIA,
            STAGED_COUNTDOWN,
            STAGED_FAILED,
            STAGED_CHIP_ARMED_ARIA,
            staged_armed("abc1234").as_str(),
        ] {
            assert!(!s.contains('\u{2014}'), "no em-dash: {s}");
        }
    }

    /// The words of the picked mockup (issue #502), stage by stage.
    #[test]
    fn every_stage_has_its_button_title_and_line() {
        let v = "0.3.0";
        for (phase, button, head, line) in [
            (Phase::Idle, "Update to 0.3.0", "Flare 0.3.0", ""),
            (
                Phase::Downloading,
                "Downloading 42%",
                "Downloading Flare 0.3.0",
                "Your tabs keep running.",
            ),
            (
                Phase::Checking,
                "Checking",
                "Checking the download",
                "Making sure that it is the file we published.",
            ),
            (
                Phase::Ready,
                "Restart to update",
                "Flare 0.3.0 is ready",
                "Flare closes, installs it and opens again with your tabs.",
            ),
            (
                Phase::Failed(Fail::Offline),
                "Update failed",
                "The download failed",
                "GitHub did not answer. You still have 0.2.0.",
            ),
        ] {
            assert_eq!(button_label(v, phase, 42), button);
            assert_eq!(title(v, phase, false), head);
            assert_eq!(sub("0.2.0", phase), line);
        }
        assert_eq!(title(v, Phase::Downloading, true), "Stopping the download");
    }
}
