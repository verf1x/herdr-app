use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::{fs, ptr};

pub(super) fn peer(stream: &UnixStream) -> Option<i32> {
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    let err = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        )
    };
    (err == 0
        && size as usize == size_of::<libc::ucred>()
        && peer.uid == unsafe { libc::geteuid() })
    .then_some(peer.pid)
}

pub(super) fn executable(pid: i32) -> Option<PathBuf> {
    let dir = PathBuf::from(format!("/proc/{pid}"));
    if fs::metadata(&dir).ok()?.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    fs::read_link(dir.join("exe")).ok()
}

pub(super) fn bytes(pid: i32) -> Option<u64> {
    let line = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    pages.checked_mul(u64::try_from(page).ok()?)
}

/// Holding a pidfd from the scan through confirmation rules out PID reuse.
#[derive(Debug)]
pub(super) struct Target(OwnedFd);

impl Target {
    pub(super) fn open(pid: i32) -> Option<Self> {
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        (fd >= 0).then(|| Self(unsafe { OwnedFd::from_raw_fd(fd as i32) }))
    }

    pub(super) fn signal(self, signal: i32) -> bool {
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                ptr::null::<libc::siginfo_t>(),
                0,
            ) == 0
        }
    }
}
