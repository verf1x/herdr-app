//! An agent, converter or offscreen browser owns a separate Windows job.
//! The program that started it owns the last handle. Even a crash of that
//! program releases any descendants and inherited pipe writers.
use std::io;
use std::ops::{Deref, DerefMut};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{self, Command};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread,
    OpenProcess, OpenThread, PROCESS_SYNCHRONIZE, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME, WaitForSingleObject,
};

mod commands;
pub use commands::{Monitor, Observed, Started};

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: every caller passes a newly acquired, non-pseudo handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn alive(pid: u32) -> bool {
    // SAFETY: do not acquire any right to write or terminate the process.
    unsafe {
        owned(OpenProcess(PROCESS_SYNCHRONIZE, 0, pid))
            .is_ok_and(|process| WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT)
    }
}

pub struct Child {
    inner: process::Child,
    job: Job,
}

impl Deref for Child {
    type Target = process::Child;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Child {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Child {
    pub fn kill(&mut self) -> io::Result<()> {
        self.job.terminate()
    }

    pub fn into_parts(self) -> (process::Child, Job) {
        (self.inner, self.job)
    }
}

pub struct Job(OwnedHandle);

impl Job {
    /// Attach a newly created suspended process before resuming it.
    pub fn attach(child: &impl AsRawHandle) -> io::Result<Self> {
        // SAFETY: an anonymous non-inheritable job with a single limit. The
        // input record remains live and the API takes a copy of it.
        let job = unsafe {
            let job = owned(CreateJobObjectW(null(), null()))?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            check(SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            ))?;
            job
        };

        // SAFETY: both owned handles are live during the call.
        unsafe {
            check(AssignProcessToJobObject(
                job.as_raw_handle(),
                child.as_raw_handle(),
            ))?
        };
        Ok(Self(job))
    }

    /// This also works when the launcher has already exited.
    pub fn terminate(&self) -> io::Result<()> {
        let until = Instant::now() + Duration::from_secs(1);
        let handle = self.0.as_raw_handle();
        // SAFETY: our live job owns exactly the process tree we launched.
        // QueryInformationJobObject fills one matching accounting record.
        unsafe {
            check(TerminateJobObject(handle, 1))?;
            loop {
                let mut status = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                check(QueryInformationJobObject(
                    handle,
                    JobObjectBasicAccountingInformation,
                    (&raw mut status).cast(),
                    size_of_val(&status) as u32,
                    null_mut(),
                ))?;
                if status.ActiveProcesses == 0 {
                    return Ok(());
                }
                if Instant::now() >= until {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let mut inner = command
        .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn()?;
    // Never let a child run outside the job if its assignment failed.
    match Job::attach(&inner).and_then(|job| resume(&inner).map(|()| job)) {
        Ok(job) => Ok(Child { inner, job }),
        Err(error) => {
            let _ = inner.kill();
            let _ = inner.wait();
            Err(error)
        }
    }
}

/// Stable Rust exposes the child process handle but not its main thread.
/// Only the new suspended process can supply the thread that we resume.
fn resume(child: &process::Child) -> io::Result<()> {
    // SAFETY: snapshot and thread are owned handles, entry starts with
    // its actual size. Verify ownership again after opening a thread ID.
    unsafe {
        let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))?;
        let mut entry = THREADENTRY32::default();
        entry.dwSize = size_of_val(&entry) as u32;
        check(Thread32First(snapshot.as_raw_handle(), &mut entry))?;
        loop {
            if entry.th32OwnerProcessID == child.id() {
                let thread = owned(OpenThread(
                    THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                    0,
                    entry.th32ThreadID,
                ))?;
                if GetProcessIdOfThread(thread.as_raw_handle()) != child.id() {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return match ResumeThread(thread.as_raw_handle()) {
                    1 => Ok(()),
                    u32::MAX => Err(io::Error::last_os_error()),
                    _ => Err(io::Error::other("unexpected thread state at launch")),
                };
            }
            entry.dwSize = size_of_val(&entry) as u32;
            check(Thread32Next(snapshot.as_raw_handle(), &mut entry))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, path::PathBuf};

    #[test]
    fn windows_background_commands_and_agent_jobs_have_no_visible_console() -> io::Result<()> {
        use windows_sys::Win32::{
            System::Console::GetConsoleWindow, UI::WindowsAndMessaging::IsWindowVisible,
        };
        const PROBE: &str = "HERDR_TEST_CONSOLE";
        if let Some(marker) = env::var_os(PROBE) {
            // SAFETY: the OS owns our console handle. A pseudoconsole can
            // have a message-only window, but it must never be visible.
            unsafe {
                let window = GetConsoleWindow();
                assert!(window.is_null() || IsWindowVisible(window) == 0);
            }
            if std::path::Path::new(&marker).ends_with("agent") {
                use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
                // SAFETY: this test child can query its own pseudo-handle.
                let priority = unsafe { GetPriorityClass(GetCurrentProcess()) };
                assert_eq!(priority, BELOW_NORMAL_PRIORITY_CLASS);
            }
            return fs::write(marker, "hidden");
        }
        let root = tempfile::tempdir()?;
        let exe = env::current_exe()?;
        let probe = |name| {
            let mut command = Command::new(&exe);
            command.env(PROBE, root.path().join(name)).args([
                "--exact",
                "job::tests::windows_background_commands_and_agent_jobs_have_no_visible_console",
            ]);
            command
        };
        assert!(crate::background(&mut probe("git")).status()?.success());
        assert!(spawn(&mut probe("agent"))?.wait()?.success());
        for marker in ["git", "agent"] {
            assert_eq!(fs::read_to_string(root.path().join(marker))?, "hidden");
        }
        Ok(())
    }

    #[test]
    fn closing_a_job_retires_both_the_command_and_its_helper() -> io::Result<()> {
        let current = env::current_exe()?;
        let mut next = Command::new(current);
        next.args([
            "--exact",
            "job::tests::closing_a_job_retires_both_the_command_and_its_helper",
        ]);
        if let Some(dir) = env::var_os("NATIVE_TEST_JOB_DIR") {
            if env::var_os("NATIVE_TEST_JOB_HELPER").is_some() {
                fs::write(PathBuf::from(dir).join("ready"), process::id().to_string())?;
                std::thread::sleep(Duration::from_secs(30));
                return Ok(());
            }
            crate::background(&mut next)
                .env("NATIVE_TEST_JOB_HELPER", "1")
                .status()?;
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let child = spawn(next.env("NATIVE_TEST_JOB_DIR", temp.path()))?;
        let until = Instant::now() + Duration::from_secs(10);
        let helper = loop {
            if let Some(pid) = fs::read_to_string(temp.path().join("ready"))
                .ok()
                .and_then(|v| v.parse().ok())
            {
                break pid;
            }
            assert!(Instant::now() < until, "helper failed to start");
            std::thread::sleep(Duration::from_millis(10));
        };
        let parent = child.id();
        assert!(alive(parent) && alive(helper));
        drop(child);
        let until = Instant::now() + Duration::from_secs(5);
        while alive(parent) || alive(helper) {
            assert!(Instant::now() < until, "a process outlived its job");
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}
