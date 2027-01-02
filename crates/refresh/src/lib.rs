//! Updates for a stand-alone Native installation. A trial never checks for updates.
mod channel;
mod install;
mod layout;
mod network;
mod package;
pub use layout::Layout;
mod apply;
#[cfg(all(test, unix))]
mod cases;
mod service;
mod state;
mod updates;
#[cfg(windows)]
mod windows;
pub use updates::{Action, Download, Notice, Phase, Report};

pub use channel::{Build, Channel, Offer, REPOSITORY, Target};
pub use state::{Change, Entry, Settings, State};

pub type Result<T> = std::result::Result<T, Problem>;

/// Error classes travel to the UI without paths, command output or credentials.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("use owner/repository and a plain branch name")]
    Source,
    #[error("choose an interval of 1, 6, 12 or 24 hours")]
    Interval,
    #[error("no published build for this channel")]
    NoBuild,
    #[error("no package for this system and CPU")]
    Platform,
    #[error("download failed, check the connection and the version")]
    Download,
    #[error("the package is missing its GitHub SHA-256 or its contents have changed")]
    Checksum,
    #[error("install the GitHub CLI (gh) to verify the release")]
    MissingGh,
    #[error("could not verify the package's release workflow and source with gh")]
    Proof,
    #[error("the available build changed, check again before confirming")]
    Changed,
    #[error("the package is incomplete or invalid")]
    Package,
    #[error("the update could not start, the previous version is still in place")]
    Startup,
    #[error("another update is in progress")]
    Locked,
    #[error("no earlier installation to restore")]
    NoBackup,
    #[error("wait for these agents to finish: {0}")]
    Busy(String),
    #[error("a transfer or work tree is still being prepared, try again shortly")]
    Preparing,
    #[error("could not check the engine, close the window and try again")]
    Engine,
    #[error("close every Herdr Desktop window and repeat the command")]
    Window,
    #[error("use the launcher of a separate, installed copy of Herdr Desktop")]
    Installation,
    #[error("could not read or write the private update folder")]
    Storage,
}
impl From<std::io::Error> for Problem {
    fn from(_: std::io::Error) -> Self {
        Self::Storage
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod candidate;
