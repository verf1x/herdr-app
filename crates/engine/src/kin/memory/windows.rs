//! Windows working set of an agent command, pinned until confirmation.
use client::job::{Monitor, Observed};

#[path = "ports/windows.rs"]
pub(crate) mod ports;

const MIB: u64 = 1024 * 1024;

pub(crate) struct Command {
    target: Observed,
    name: String,
    pub chat: String,
    pub run: String,
    pub bytes: u64,
}

impl Command {
    pub fn same(&self, other: &Self) -> bool {
        self.run == other.run
            && self.chat == other.chat
            && self.name == other.name
            && self.target.same(&other.target)
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    pub fn stop(self, monitor: &Monitor, above_mib: u32) -> bool {
        self.target
            .stop_confirmed(monitor, u64::from(above_mib) * MIB)
    }
}

pub(crate) fn largest(roots: Vec<(String, String, Monitor)>, above_mib: u32) -> Option<Command> {
    let mut largest = None;
    let mut floor = u64::from(above_mib) * MIB;
    for (chat, run, monitor) in roots {
        let Some(commands) = monitor.commands() else {
            continue;
        };
        for target in commands {
            if let Some(bytes) = target.bytes()
                && bytes >= floor
                && let Some(name) = target.name().filter(|s| !s.trim().is_empty())
            {
                largest = Some(Command {
                    target,
                    name,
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
