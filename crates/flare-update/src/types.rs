//! M9 Task 4: the offer and check types. Since issue #502 an update is two steps: the download, and the restart that
//! installs it.

/// An update on offer. `notes` is the raw release body (the parser in `notes.rs` reads it).
/// A preview offer is a mock: it has token 0 and names no download.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Offer {
    pub version: String,
    pub notes: String,
    /// The bytes the download takes; 0 when the feed does not say.
    pub size: u64,
    pub mock: bool,
    pub token: u64,
}

/// What the update is doing with the offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    /// On offer: nothing was started.
    #[default]
    Idle,
    Downloading,
    /// Every byte is here; the file is held against the size and the checksum of the release.
    Checking,
    /// Downloaded and checked. Nothing restarts before the user says so.
    Ready,
    /// The updater has the file and waits for this process to end.
    Restarting,
    Failed(Fail),
}

/// Why an update did not go on. The window says it in words (`copy::fail_line`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The release page did not answer, or the connection broke.
    Offline,
    /// The file is not the one that was published (its size or its checksum).
    Damaged,
    /// A cancelled download has not let go of its files yet.
    Busy,
    /// Anything else while downloading: a full disk, an offer that is gone.
    Download,
    /// The updater could not be started.
    Install,
    /// The preview came to its end: there is nothing to install.
    Preview,
}

/// How a download ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    Cancelled,
    Failed(Fail),
}
