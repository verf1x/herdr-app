//! Local listeners of an authenticated agent's child commands. No probes,
//! argv, command output, process names or addresses cross the boundary.
use super::{Owner, Who, os};
use crate::kin::below;
use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

const COMMANDS: usize = 64;
const PORTS: usize = 64;

struct Scan {
    deadline: Instant,
    found: BTreeSet<(Who, u16)>,
    partial: bool,
}

impl Scan {
    fn expired(&mut self) -> bool {
        let out = Instant::now() >= self.deadline;
        self.partial |= out;
        out
    }

    fn add(&mut self, who: Who, port: u16) {
        if self.found.len() >= PORTS {
            self.partial = true;
        } else {
            self.found.insert((who, port));
        }
    }
}

pub(crate) struct Snapshot {
    owner: Owner,
    ports: Vec<u16>,
    partial: bool,
}

impl Snapshot {
    /// Verify the actual host socket again on the engine loop. Process tree
    /// and descriptor walks happen solely on the worker.
    pub fn finish(self, stream: &UnixStream) -> Option<(Vec<u16>, bool)> {
        (os::peer(stream)? == self.owner.host.pid
            && self.owner.host.alive()
            && self.owner.agent.alive())
        .then_some((self.ports, self.partial))
    }
}

pub(crate) fn read(stream: &UnixStream) -> Option<Snapshot> {
    let owner = Owner::connected(stream)?;
    let mut scan = Scan {
        deadline: Instant::now() + Duration::from_millis(500),
        found: BTreeSet::new(),
        partial: false,
    };
    let children = below(owner.agent.pid, COMMANDS + 1);
    scan.partial = children.len() > COMMANDS;
    let allowed = |who: &Who| owner.owns(*who) && os::executable(who.pid).is_some();
    // Keep this iterator lazy. Check ownership immediately before each
    // descriptor walk, then check it again before returning any result.
    let commands = children.into_iter().take(COMMANDS).filter(allowed);
    #[cfg(target_os = "linux")]
    linux::read(&mut scan, commands);
    #[cfg(target_os = "macos")]
    macos::read(&mut scan, commands);
    let ports = scan
        .found
        .into_iter()
        .filter(|(who, _)| allowed(who))
        .map(|(_, p)| p)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    (Owner::connected(stream)? == owner).then_some(Snapshot {
        owner,
        ports,
        partial: scan.partial,
    })
}
