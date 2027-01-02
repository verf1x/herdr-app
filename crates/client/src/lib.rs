//! The way to the engine for the window and every other program: where it is,
//! how it is started, and a connection that outlives it.

pub mod agent_profile;
mod endpoint;
pub use endpoint::{Opening, connect, opening};
mod home;
#[cfg(windows)]
pub mod job;
mod keeper;
mod storage;
pub use storage::{create_private, prepare_private, replace_private};
pub mod peer;
pub mod place;
#[cfg(windows)]
pub mod private;
pub mod wsl;

/// The same local sockets carry client requests and numbered host replay.
pub mod local {
    #[cfg(unix)]
    pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
    #[cfg(windows)]
    pub use uds_windows::{UnixListener as Listener, UnixStream as Stream};
}

/// Tools started by the app should never open a console of their own.
pub fn background(command: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command
}

/// A fresh trial waits for the person to open history or limits before
/// running provider helpers. The launcher sets this only in the private home.
pub fn defer_probes() -> bool {
    std::env::var_os("HERDR_NATIVE_DEFER_PROBES").is_some_and(|s| s == "1")
}

pub use home::Home;
pub use keeper::{Client, Word, start_engine};
