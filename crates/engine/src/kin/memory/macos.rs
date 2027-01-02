use std::ffi::OsStr;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub(super) fn peer(stream: &UnixStream) -> Option<i32> {
    let mut pid: libc::pid_t = 0;
    let mut size = size_of::<libc::pid_t>() as libc::socklen_t;
    let err = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut size,
        )
    };
    (err == 0 && size as usize == size_of::<libc::pid_t>()).then_some(pid)
}

pub(super) fn executable(pid: i32) -> Option<PathBuf> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if got != size || info.pbi_uid != unsafe { libc::geteuid() } {
        return None;
    }
    let mut path = [0; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    (len > 0).then(|| OsStr::from_bytes(&path[..len as usize]).into())
}

pub(super) fn bytes(pid: i32) -> Option<u64> {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_taskinfo>() as i32;
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then_some(info.pti_resident_size)
}

unsafe extern "C" {
    #[link_name = "mach_task_self_"]
    static MACH_TASK_SELF: u32;
    fn task_name_for_pid(me: u32, pid: i32, port: *mut u32) -> i32;
    fn mach_port_deallocate(me: u32, port: u32) -> i32;
    fn proc_signal_with_audittoken(token: *mut Target, signal: i32) -> i32;
}

/// TASK_AUDIT_TOKEN includes the process version. Never fall back to kill(pid).
#[derive(Debug)]
#[repr(C)]
pub(super) struct Target([u32; 8]);

impl Target {
    pub(super) fn open(pid: i32) -> Option<Self> {
        const TASK_AUDIT_TOKEN: u32 = 15;
        let mut token = Self([0; 8]);
        let mut count = token.0.len() as u32;
        let mut port = 0;
        unsafe {
            let me = MACH_TASK_SELF;
            if task_name_for_pid(me, pid, &mut port) != 0 {
                return None;
            }
            let err = libc::task_info(
                port,
                TASK_AUDIT_TOKEN,
                token.0.as_mut_ptr().cast(),
                &mut count,
            );
            mach_port_deallocate(me, port);
            (err == 0 && count == 8).then_some(token)
        }
    }

    pub(super) fn signal(mut self, signal: i32) -> bool {
        unsafe { proc_signal_with_audittoken(&raw mut self, signal) == 0 }
    }
}
