use super::{Scan, Who};

unsafe extern "C" {
    fn herdr_listener_port(pid: libc::c_int, fd: libc::c_int) -> libc::c_int;
}

pub(super) fn read(scan: &mut Scan, commands: impl Iterator<Item = Who>) {
    const CAP: usize = 1024;
    let mut list = [libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    }; CAP];
    for who in commands {
        if scan.expired() {
            return;
        }
        let limit = size_of_val(&list) as i32;
        // SAFETY: proc_pidinfo writes at most limit bytes into an initialized
        // array of the SDK's proc_fdinfo layout. No pointer is retained.
        let bytes = unsafe {
            libc::proc_pidinfo(
                who.pid,
                libc::PROC_PIDLISTFDS,
                0,
                list.as_mut_ptr().cast(),
                limit,
            )
        };
        if bytes <= 0 || bytes > limit || bytes % libc::PROC_PIDLISTFD_SIZE != 0 {
            scan.partial = true;
            continue;
        }
        scan.partial |= bytes == limit;
        for entry in &list[..(bytes / libc::PROC_PIDLISTFD_SIZE) as usize] {
            if entry.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 || entry.proc_fd < 0 {
                continue;
            }
            if scan.expired() {
                return;
            }
            // SAFETY: the C function accepts only integer values and owns
            // the entire buffer, including on error or a disappearing fd.
            match unsafe { herdr_listener_port(who.pid, entry.proc_fd) } {
                0 => {}
                port @ 1..=65535 => scan.add(who, port as u16),
                _ => scan.partial = true,
            }
        }
    }
}
