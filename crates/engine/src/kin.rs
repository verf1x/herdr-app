//! What runs because of an agent. A shell it starts is in a process group of
//! its own, so a signal to the agent's group passes it by: the tree is looked
//! at while the agent lives. What an agent put outside of its tree on purpose
//! (`nohup … &`) isn't its own any more and stays. From herdr-kit.

pub mod memory;
pub(crate) mod orphan;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub fn spawn(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    command.spawn()
}

/// One process and no other: a pid alone is soon given to somebody else.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Who {
    pid: i32,
    start: u64,
}

impl Who {
    pub fn of(pid: i32) -> Option<Self> {
        look(pid).map(|x| x.0)
    }

    pub fn alive(&self) -> bool {
        Self::of(self.pid) == Some(*self)
    }

    pub(crate) fn signal(self, signal: i32) {
        memory::signal(self, unsafe { libc::getsid(0) }, signal);
    }
}

#[cfg(target_os = "macos")]
fn look(pid: i32) -> Option<(Who, i32)> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    let start = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
    (got == size && info.pbi_status != libc::SZOMB)
        .then_some((Who { pid, start }, info.pbi_ppid as i32))
}

#[cfg(target_os = "macos")]
fn children(pid: i32) -> Vec<i32> {
    let mut pids = vec![0i32; 256];
    loop {
        let size = (pids.len() * size_of::<i32>()) as i32;
        let count = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), size) };
        let count = count.max(0) as usize;
        if count < pids.len() {
            pids.truncate(count);
            return pids;
        }
        pids.resize(pids.len() * 4, 0);
    }
}

#[cfg(target_os = "linux")]
fn look(pid: i32) -> Option<(Who, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name comes in brackets and may hold anything, also brackets: what
    // follows the last one is the state, the parent, and 18th after it the start.
    let words: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    let start = words.get(19)?.parse().ok()?;
    (!["Z", "X"].contains(&words[0])).then_some((Who { pid, start }, words[1].parse().ok()?))
}

#[cfg(target_os = "linux")]
fn children(pid: i32) -> Vec<i32> {
    let threads = std::fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten();
    threads
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .flat_map(|l| {
            l.split_whitespace()
                .filter_map(|p| p.parse().ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A shell may manage a process group of its own. A new login session
/// (including a replacement engine started by the client) is independent.
fn same_session(pid: i32, session: i32) -> bool {
    session > 0 && unsafe { libc::getsid(pid) } == session
}

pub fn interval(active: bool) -> Duration {
    Duration::from_secs(if active { 1 } else { 10 })
}

pub fn under(pid: i32) -> BTreeSet<Who> {
    below(pid, usize::MAX)
}

fn below(pid: i32, limit: usize) -> BTreeSet<Who> {
    let session = unsafe { libc::getsid(pid) };
    let (mut all, mut next) = (BTreeSet::new(), vec![pid]);
    while let Some(parent) = next.pop() {
        for (who, up) in children(parent).into_iter().filter_map(look) {
            if all.len() == limit {
                return all;
            }
            if up == parent && same_session(who.pid, session) && all.insert(who) {
                next.push(who.pid);
            }
        }
    }
    all
}

/// Asks them to end, then makes them, with what they started meanwhile.
pub fn end(all: &BTreeSet<Who>, wait: Duration) {
    // A daemon may have detached since the last scan. This runs inside
    // the host, in the same session in which it spawned the agent.
    let session = unsafe { libc::getsid(0) };
    let all = orphan::attached(all, session);
    all.iter().for_each(|w| w.signal(libc::SIGTERM));
    let till = Instant::now() + wait;
    while all.iter().any(Who::alive) {
        if Instant::now() > till {
            let left = all.iter().filter(|w| w.alive());
            let mut more = all.clone();
            more.extend(left.flat_map(|w| under(w.pid)));
            orphan::attached(&more, session)
                .iter()
                .for_each(|w| w.signal(libc::SIGKILL));
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[test]
    fn the_host_reaps_another_group_but_spares_a_new_session_even_after_a_stale_scan() {
        let mut detached = Command::new("/bin/sleep");
        unsafe {
            detached.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut daemon = detached.arg("20").spawn().unwrap();
        let mut job = Command::new("/bin/sleep")
            .arg("20")
            .process_group(0)
            .spawn()
            .unwrap();
        let daemon_id = Who::of(daemon.id() as i32).unwrap();
        let job_id = Who::of(job.id() as i32).unwrap();
        let scanned = under(std::process::id() as i32);
        // A stale trace must also spare a live command even in our session.
        let stale = Who {
            start: job_id.start.wrapping_add(1),
            ..job_id
        };
        end(&BTreeSet::from([stale]), Duration::ZERO);
        let unaffected = job.try_wait().unwrap().is_none();
        // Only the two children of this test can receive a signal.
        end(&BTreeSet::from([daemon_id, job_id]), Duration::from_secs(1));
        let survived = daemon.try_wait().unwrap().is_none();
        let stopped = !job_id.alive();
        for child in [&mut daemon, &mut job] {
            let _ = child.kill();
            child.wait().unwrap();
        }
        assert!(scanned.contains(&job_id) && !scanned.contains(&daemon_id));
        assert!(unaffected && survived && stopped);
    }
}
