//! The process that holds the chats, and the one that holds an agent.
//!
//! [`engine`] is one loop on one thread: what clients ask, what agents say and
//! what time has come go through it one after another, so nothing in it is
//! locked. Whatever may take long waits on a thread of its own and comes back
//! as an input of the loop.

mod aside;
mod chat;
mod clients;
mod codex_reads;
pub mod engine;
mod files;
pub mod host;
pub mod journal;
#[cfg(unix)]
mod kin;
#[cfg(windows)]
use client::job as kin;
#[cfg(unix)]
use kin::memory;
pub mod kit;
pub mod language;
mod link;
#[cfg(windows)]
#[path = "kin/memory/windows.rs"]
mod memory;
mod offers;
mod past;
pub mod phone;
mod pictures;
mod plans;
mod programs;
pub mod protocol;
mod repo;
mod review;
mod shrink;
pub mod terminal;
#[cfg(all(test, unix))]
mod test_script;
mod tokens;
pub mod upgrade;
mod watch;
pub mod wsl;

pub use client::Home;

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since 1970.
fn now() -> talk::Time {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_millis() as u64
}

/// Tells macOS's allocator to give back the pages of what was freed. It reads
/// this only at the start of a process, and it halves what the engine takes and
/// what a host keeps after a long answer.
pub const THRIFT: &str = "MallocSpaceEfficient";
