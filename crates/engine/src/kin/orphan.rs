//! The agent may disappear between the launch of a command and the first tree
//! scan. Only the host owns a login session. Nobody else can join that session.
use super::{Who, children, look, same_session, under};
use std::collections::BTreeSet;

pub(crate) fn begin() -> std::io::Result<()> {
    // Refuse to run in the session of a terminal or the calling engine.
    if unsafe { libc::setsid() } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    // Reparent only to this short-lived host. A scan of init would miss
    // orphans adopted by another subreaper (e.g. a user service manager).
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn reap(agent: i32) {
    // Never consume a direct Child's exit status behind its back.
    for pid in children(std::process::id() as i32) {
        if pid > 1 && pid != agent {
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        }
    }
}

/// Called after the agent has been reaped. Any remaining command is
/// either below another command or adopted by init (the host on Linux).
pub(crate) fn remaining(all: &mut BTreeSet<Who>) {
    let host = std::process::id() as i32;
    if host <= 1 || !same_session(host, host) {
        return;
    }
    let Some(me) = Who::of(host) else {
        return;
    };
    #[cfg(target_os = "macos")]
    let parent = 1;
    #[cfg(target_os = "linux")]
    let parent = host;
    for pid in children(parent) {
        if pid > 1
            && pid != host
            && same_session(pid, host)
            && let Some((who, up)) = look(pid)
            && up == parent
            && who.start >= me.start
        {
            all.insert(who);
            all.extend(under(pid));
        }
    }
}

/// A plain command may redirect its output. An attached child may
/// ignore hangups. Only both together are evidence of intentional
/// detachment. Spare the whole branch on incomplete information.
pub(super) fn attached(all: &BTreeSet<Who>, session: i32) -> BTreeSet<Who> {
    let mut attached = BTreeSet::new();
    let mut spared = BTreeSet::new();
    for &who in all {
        if who.pid <= 1 || !same_session(who.pid, session) || !who.alive() || spared.contains(&who)
        {
            continue;
        }
        if detached(who.pid) == Some(false) {
            attached.insert(who);
        } else {
            spared.insert(who);
            spared.extend(under(who.pid));
        }
    }
    attached.retain(|w| !spared.contains(w));
    attached
}

#[cfg(target_os = "linux")]
fn detached(pid: i32) -> Option<bool> {
    use std::fs;
    use std::io::ErrorKind;
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let ignored = status.lines().find_map(|s| s.strip_prefix("SigIgn:"))?;
    if u64::from_str_radix(ignored.trim(), 16).ok()? & (1 << (libc::SIGHUP - 1)) == 0 {
        return Some(false);
    }
    for fd in 0..=2 {
        match fs::read_link(format!("/proc/{pid}/fd/{fd}")) {
            Ok(path) if path.is_absolute() => (),
            Ok(_) => return Some(false),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return None,
        }
    }
    Some(true)
}

#[cfg(target_os = "macos")]
fn detached(pid: i32) -> Option<bool> {
    unsafe extern "C" {
        fn native_detached(pid: i32) -> i32;
    }
    match unsafe { native_detached(pid) } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
