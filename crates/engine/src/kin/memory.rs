//! Inspect only commands below an authenticated, connected Native agent.
//! The confirmation is for one command in one chat. There is no PID in the
//! protocol, no group signal and no fallback when an OS handle is unavailable.
use super::{Who, children, look, same_session, under};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub(crate) mod ports;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as os;

const MIB: u64 = 1024 * 1024;

/// Recheck ownership, login session and start time after obtaining an
/// OS reference. PID reuse during a scan can never redirect this signal.
pub(super) fn signal(who: Who, session: i32, signal: i32) -> bool {
    if who.pid <= 1 || who.pid == session || who.pid == std::process::id() as i32 {
        return false;
    }
    let Some(target) = os::Target::open(who.pid) else {
        return false;
    };
    os::executable(who.pid).is_some()
        && who.alive()
        && same_session(who.pid, session)
        && target.signal(signal)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    host: Who,
    agent: Who,
}

impl Owner {
    fn connected(stream: &UnixStream) -> Option<Self> {
        let pid = os::peer(stream)?;
        if pid <= 1 || !same_session(pid, pid) {
            return None;
        }
        let host = Who::of(pid)?;
        // Ask the same kernel API for both names. The launcher can use
        // an alias such as /tmp on macOS, where current_exe keeps it.
        if os::executable(pid)? != os::executable(std::process::id() as i32)? {
            return None;
        }
        // A host has exactly one direct child, the agent itself. In case
        // of any ambiguity skip the whole tree.
        let mut direct = children(pid)
            .into_iter()
            .filter_map(look)
            .filter(|(who, parent)| *parent == pid && same_session(who.pid, pid));
        let agent = direct.next()?.0;
        if direct.next().is_some() || !host.alive() || os::executable(agent.pid).is_none() {
            return None;
        }
        Some(Self { host, agent })
    }

    fn owns(self, mut who: Who) -> bool {
        if who == self.host || who == self.agent {
            return false;
        }
        for _ in 0..64 {
            let Some((now, parent)) = look(who.pid) else {
                return false;
            };
            if now != who || !same_session(who.pid, self.host.pid) {
                return false;
            }
            if parent == self.agent.pid {
                return self.agent.alive() && self.host.alive();
            }
            if parent <= 1 || parent == self.host.pid {
                return false;
            }
            let Some(up) = Who::of(parent) else {
                return false;
            };
            who = up;
        }
        false
    }
}

/// Validate the server at the other end of a shared Codex connection.
/// A custom socket name can be a symlink managed by Codex. The listener
/// must be our supervised executable or a descendant of its launcher.
pub(crate) fn supervised_server(control: &UnixStream, socket: &UnixStream) -> bool {
    let Some(owner) = Owner::connected(control) else {
        return false;
    };
    let Some(peer) = os::peer(socket).and_then(Who::of) else {
        return false;
    };
    peer == owner.agent || owner.owns(peer)
}

pub struct Command {
    owner: Owner,
    who: Who,
    path: PathBuf,
    target: os::Target,
    pub chat: String,
    pub run: String,
    pub bytes: u64,
}

impl Command {
    pub fn same(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.who == other.who
            && self.run == other.run
            && self.chat == other.chat
            && self.path == other.path
    }

    /// The UI sees only a short executable name, never its path or argv.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(48)
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_' | '+' | '.') {
                    c
                } else {
                    ' '
                }
            })
            .collect()
    }

    pub fn stop(self, stream: &UnixStream, above_mib: u32) -> bool {
        Owner::connected(stream) == Some(self.owner)
            && os::executable(self.who.pid).as_ref() == Some(&self.path)
            && os::bytes(self.who.pid).is_some_and(|size| size >= u64::from(above_mib) * MIB)
            && self.owner.owns(self.who)
            && self.target.signal(libc::SIGTERM)
    }
}

/// Runs off the engine loop. Keep just one handle regardless of tree size.
pub fn largest(roots: Vec<(String, String, UnixStream)>, above_mib: u32) -> Option<Command> {
    let mut largest = None;
    let mut floor = u64::from(above_mib) * MIB;
    for (chat, run, stream) in roots {
        let Some(owner) = Owner::connected(&stream) else {
            continue;
        };
        for who in under(owner.agent.pid) {
            if let Some(bytes) = os::bytes(who.pid)
                && bytes >= floor
                && let Some(path) = os::executable(who.pid)
                && let Some(target) = os::Target::open(who.pid)
                && owner.owns(who)
            {
                largest = Some(Command {
                    owner,
                    who,
                    path,
                    target,
                    chat: chat.clone(),
                    run: run.clone(),
                    bytes,
                });
                floor = bytes.saturating_add(1);
            }
        }
    }
    largest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn memory_confirmation_binds_to_one_live_process_and_never_its_replacement() {
        let mut first = Command::new("/bin/sleep").arg("3").spawn().unwrap();
        let mut other = Command::new("/bin/sleep").arg("3").spawn().unwrap();
        let pid = first.id() as i32;
        let old = os::Target::open(pid).unwrap();
        let target = os::Target::open(pid).unwrap();
        // A new process is this program for a moment more, until its exec is over.
        let by = Instant::now() + Duration::from_secs(2);
        while os::executable(pid).is_none_or(|path| path.file_name() != Some("sleep".as_ref())) {
            assert!(Instant::now() < by, "the program did not start");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(os::bytes(pid).is_some());
        assert!(target.signal(libc::SIGTERM));
        assert!(!first.wait().unwrap().success());
        assert!(!old.signal(libc::SIGTERM));
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
