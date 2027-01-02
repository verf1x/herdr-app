//! Observe only the descendants of a single, freshly started agent.
//! The private startup pipe identifies its anonymous job inside our direct
//! child host. Never discover a host by PID, job name, command line or path.
use super::{Child, check, owned};
use serde::{Deserialize, Serialize};
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{
    CompareObjectHandles, DuplicateHandle, FILETIME, HANDLE, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectBasicProcessIdList, QueryInformationJobObject,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemServices::JOB_OBJECT_QUERY;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessId, GetProcessTimes, OpenProcess, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

#[cfg(test)]
mod tests;

const QUERY: u32 = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;

#[derive(Serialize, Deserialize)]
pub struct Started {
    job: usize,
    agent: usize,
}

impl Child {
    /// For the one-shot handoff to the engine that owns our process handle.
    pub fn started(&self) -> Started {
        Started {
            job: self.job.0.as_raw_handle() as usize,
            agent: self.inner.as_raw_handle() as usize,
        }
    }
}

fn duplicate(source: HANDLE, value: usize, rights: u32) -> io::Result<OwnedHandle> {
    if value == 0 || value > isize::MAX as usize {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut result = null_mut();
    // SAFETY: the source is our process or our direct child. Windows checks
    // the handle in its own table. Request no inheritance or source close.
    unsafe {
        check(DuplicateHandle(
            source,
            value as HANDLE,
            GetCurrentProcess(),
            &mut result,
            rights,
            0,
            0,
        ))?;
        owned(result)
    }
}

fn alive(process: &OwnedHandle) -> bool {
    // SAFETY: owned process handle with SYNCHRONIZE. Never wait here.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn member(process: &OwnedHandle, job: &OwnedHandle) -> bool {
    let mut yes = 0;
    // SAFETY: the two handles are live and yes receives a BOOL.
    (unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut yes) != 0 })
        && yes != 0
        && alive(process)
}

fn created(process: &OwnedHandle) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    // SAFETY: all four output fields live through the call.
    unsafe {
        check(GetProcessTimes(
            process.as_raw_handle(),
            &mut times[0],
            &mut times[1],
            &mut times[2],
            &mut times[3],
        ))
        .ok()?;
    }
    Some((u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime))
}

#[derive(Debug)]
struct Source {
    host: OwnedHandle,
    agent: OwnedHandle,
    pid: u32,
    start: u64,
    job: usize,
}

#[derive(Clone, Debug)]
pub struct Monitor(Arc<Source>);

impl Started {
    pub fn monitor(self, host: &std::process::Child) -> Option<Monitor> {
        // SAFETY: Windows supplies a pseudo-handle for our own process.
        let host = duplicate(
            unsafe { GetCurrentProcess() },
            host.as_raw_handle() as usize,
            PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE,
        )
        .ok()?;
        self.bind(host)
    }

    fn bind(self, host: OwnedHandle) -> Option<Monitor> {
        let agent = duplicate(host.as_raw_handle(), self.agent, QUERY).ok()?;
        // SAFETY: the duplicate above refers to the host's agent process.
        let pid = unsafe { GetProcessId(agent.as_raw_handle()) };
        let start = created(&agent)?;
        let monitor = Monitor(Arc::new(Source {
            host,
            agent,
            pid,
            start,
            job: self.job,
        }));
        monitor.job()?;
        (pid != 0 && crate::private::same_account(&monitor.0.agent)).then_some(monitor)
    }
}

impl Monitor {
    /// Never retain a job handle in the window, in the engine's state or
    /// across WMI. Last-handle-close belongs to the host, even on a crash.
    fn job(&self) -> Option<OwnedHandle> {
        let source = &self.0;
        if !alive(&source.host) || !alive(&source.agent) {
            return None;
        }
        let job = duplicate(source.host.as_raw_handle(), source.job, JOB_OBJECT_QUERY).ok()?;
        member(&source.agent, &job).then_some(job)
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.job().is_some()
    }

    /// The OS supplies only members of this job. Reject an incomplete
    /// result rather than allocating according to an uncontrolled count.
    pub fn commands(&self) -> Option<Vec<Observed>> {
        #[repr(C)]
        struct List {
            assigned: u32,
            count: u32,
            ids: [usize; 256],
        }
        let job = self.job()?;
        let mut list = List {
            assigned: 0,
            count: 0,
            ids: [0; 256],
        };
        // SAFETY: List has the layout of JOBOBJECT_BASIC_PROCESS_ID_LIST
        // with room for exactly 256 ULONG_PTR values, including the agent.
        unsafe {
            check(QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_of_val(&list) as u32,
                null_mut(),
            ))
            .ok()?;
        }
        let ids = list.ids.get(..list.count as usize)?;
        if list.count != list.assigned || !ids.contains(&(self.0.pid as usize)) {
            return None;
        }
        let mut commands = Vec::new();
        for &id in ids {
            let pid = u32::try_from(id).ok()?;
            if pid == 0 || pid == self.0.pid {
                continue;
            }
            // SAFETY: no write, VM read or terminate rights. Test job
            // membership before reading anything else from this handle.
            let Ok(handle) = owned(unsafe { OpenProcess(QUERY, 0, pid) }) else {
                continue;
            };
            if member(&handle, &job)
                && crate::private::same_account(&handle)
                && let Some(start) = created(&handle)
                && start >= self.0.start
            {
                let entry = Observed {
                    owner: self.clone(),
                    handle,
                    pid,
                    start,
                };
                if entry.image().is_some() {
                    commands.push(entry);
                }
            }
        }
        Some(commands)
    }
}

pub struct Observed {
    owner: Monitor,
    handle: OwnedHandle,
    pid: u32,
    start: u64,
}

impl Observed {
    pub fn same(&self, other: &Self) -> bool {
        self.owner.same(&other.owner) && self.start == other.start && self.pid == other.pid
            // SAFETY: compare the two pinned kernel objects, never just IDs.
            && unsafe { CompareObjectHandles(self.handle.as_raw_handle(), other.handle.as_raw_handle()) != 0 }
    }

    pub fn pid(&self, monitor: &Monitor) -> Option<u32> {
        if !Arc::ptr_eq(&monitor.0, &self.owner.0) {
            return None;
        }
        (member(&self.handle, &monitor.job()?)
            && created(&self.handle)? == self.start
            && crate::private::same_account(&self.handle))
        .then_some(self.pid)
    }

    pub fn bytes(&self) -> Option<u64> {
        self.pid(&self.owner)?;
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        counters.cb = size_of_val(&counters) as u32;
        // SAFETY: the live process handle permits a query. This reads
        // counters only, never the contents of another address space.
        unsafe {
            check(K32GetProcessMemoryInfo(
                self.handle.as_raw_handle(),
                &mut counters,
                counters.cb,
            ))
            .ok()?;
        }
        Some(counters.WorkingSetSize as u64)
    }

    pub fn name(&self) -> Option<String> {
        self.pid(&self.owner)?;
        self.image()
    }

    /// Check only a previously validated job member. A hidden console
    /// can have a host process of its own for both the agent and a child.
    /// These helpers are never commands the person can choose to end.
    fn image(&self) -> Option<String> {
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        // SAFETY: length counts UTF-16 code units in the supplied buffer.
        unsafe {
            check(QueryFullProcessImageNameW(
                self.handle.as_raw_handle(),
                0,
                buffer.as_mut_ptr(),
                &mut length,
            ))
            .ok()?;
        }
        let path = String::from_utf16(buffer.get(..length as usize)?).ok()?;
        let name = std::path::Path::new(&path).file_name()?.to_str()?;
        if ["conhost.exe", "OpenConsole.exe", "csrss.exe"]
            .iter()
            .any(|system| name.eq_ignore_ascii_case(system))
        {
            return None;
        }
        Some(
            name.chars()
                .take(48)
                .map(|c| {
                    if c.is_alphanumeric() || matches!(c, '-' | '_' | '+' | '.') {
                        c
                    } else {
                        ' '
                    }
                })
                .collect(),
        )
    }

    /// Only after explicit confirmation. Acquire permission to end the
    /// command here and verify this second handle is for the pinned object.
    pub fn stop_confirmed(self, monitor: &Monitor, min_bytes: u64) -> bool {
        let Some(pid) = self.pid(monitor) else {
            return false;
        };
        // SAFETY: the child remains pinned. Both handles, its creation
        // time, job, owner, size and parent are rechecked before action.
        unsafe {
            let Ok(target) = owned(OpenProcess(QUERY | PROCESS_TERMINATE, 0, pid)) else {
                return false;
            };
            CompareObjectHandles(target.as_raw_handle(), self.handle.as_raw_handle()) != 0
                && created(&target) == Some(self.start)
                && crate::private::same_account(&target)
                && self.image().is_some()
                && self.bytes().is_some_and(|size| size >= min_bytes)
                && monitor.job().is_some_and(|job| member(&target, &job))
                && TerminateProcess(target.as_raw_handle(), 1) != 0
        }
    }
}
