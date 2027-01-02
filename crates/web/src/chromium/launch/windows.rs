//! Chromium accepts two inherited pipe handles on Windows. The standard
//! library's Command does not expose a handle list on stable Rust.
use super::{Path, PipeReader, PipeWriter, args, io};
use client::job::Job;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
    ResumeThread, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

pub(in crate::chromium) struct Process(OwnedHandle, Job);

impl Process {
    #[cfg(test)]
    pub fn status(&self) -> u32 {
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;
        let mut status = 0;
        // SAFETY: this is our browser handle. The code fits one DWORD.
        unsafe {
            WaitForSingleObject(self.0.as_raw_handle(), 1000);
            GetExitCodeProcess(self.0.as_raw_handle(), &mut status);
        }
        status
    }

    pub fn ended(&mut self) -> bool {
        // SAFETY: this is our live process handle. A zero timeout only polls.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    pub fn stop(&mut self) {
        // A renderer or crash handler may outlive the browser and keep the
        // profile open. Wait for those processes before deleting the profile.
        let _ = self.1.terminate();
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Only paths and switches assembled here enter the command line.
fn command(bin: &Path, profile: &Path) -> io::Result<Vec<u16>> {
    // Keep a blank headless window open until the first preview is attached.
    // With no initial window Windows can exit before the pipe answers.
    let words = std::iter::once(bin.as_os_str().to_owned())
        .chain(args(&profile.join("data")))
        .chain(["about:blank".into()]);
    let mut line = Vec::new();
    for word in words {
        if word.encode_wide().any(|c| matches!(c, 0 | 34)) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if !line.is_empty() {
            line.push(32);
        }
        let quote = word.encode_wide().any(|c| matches!(c, 9 | 32));
        if quote {
            line.push(34);
        }
        line.extend(word.encode_wide());
        if quote {
            line.push(34);
        }
    }
    line.push(0);
    Ok(line)
}

/// Pass the same descriptors as on Unix. The Windows C runtime reads a
/// packed count, one flag byte per descriptor and then native-sized handles
/// from STARTUPINFO. Descriptors 0–2 are deliberately absent. Keep the
/// actual inheritance restricted to the two listed handles at launch.
fn descriptors(pipes: [usize; 2]) -> Vec<u8> {
    const OPEN_PIPE: u8 = 0x01 | 0x08;
    let mut table = 5u32.to_ne_bytes().to_vec();
    table.extend([0, 0, 0, OPEN_PIPE, OPEN_PIPE]);
    for handle in [usize::MAX, usize::MAX, usize::MAX, pipes[0], pipes[1]] {
        table.extend(handle.to_ne_bytes());
    }
    table
}

fn environment(profile: &Path) -> Vec<u16> {
    let mut env = Vec::new();
    for name in [
        "APPDATA",
        "COMSPEC",
        "LOCALAPPDATA",
        "NUMBER_OF_PROCESSORS",
        "OS",
        "PATH",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "SystemDrive",
        "SystemRoot",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "WINDIR",
    ] {
        let value = match name {
            "LOCALAPPDATA" => Some(profile.join(r"AppData\Local").into_os_string()),
            "APPDATA" => Some(profile.join(r"AppData\Roaming").into_os_string()),
            "TEMP" | "TMP" | "USERPROFILE" => Some(profile.as_os_str().to_owned()),
            _ => std::env::var_os(name),
        };
        if let Some(value) = value {
            env.extend(name.encode_utf16());
            env.push(u16::from(b'='));
            env.extend(wide(&value));
        }
    }
    env.push(0);
    env
}

pub(in crate::chromium) fn spawn(
    bin: &Path,
    profile: &Path,
) -> io::Result<(Process, PipeReader, PipeWriter)> {
    let (read, send) = io::pipe()?;
    let (hear, write) = io::pipe()?;
    // Keep user data separate from the process's temporary and home
    // directories. Chromium needs its own subdirectory for the profile.
    // Chrome checks the Windows known folder for the default user data
    // directory even with an explicit --user-data-dir. SHGetFolderPath
    // can fail if a new USERPROFILE has no AppData tree yet.
    for subdir in ["data", "AppData", r"AppData\Local", r"AppData\Roaming"] {
        client::private::directory(&profile.join(subdir))?;
    }
    let handles = [read.as_raw_handle(), write.as_raw_handle()];
    let mut line = command(bin, profile)?;
    let mut table = descriptors(handles.map(|h| h as usize));
    let (app, dir) = (wide(bin.as_os_str()), wide(profile.as_os_str()));
    let env = environment(profile);
    let mut process = PROCESS_INFORMATION::default();
    let mut bytes = 0;
    // SAFETY: the documented first call only returns the size for one entry.
    unsafe {
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
    }
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let attributes: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
    // SAFETY: the aligned buffer outlives the list, both pipe handles remain
    // owned until launch completes, and STARTUPINFOEXW points at that list.
    unsafe {
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut bytes) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut info = STARTUPINFOEXW::default();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.cbReserved2 = table.len() as u16;
        info.StartupInfo.lpReserved2 = table.as_mut_ptr();
        info.lpAttributeList = attributes;
        let ok = handles
            .iter()
            .all(|&h| SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) != 0)
            && UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(&handles),
                null_mut(),
                null(),
            ) != 0
            && CreateProcessW(
                app.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_NO_WINDOW
                    | CREATE_SUSPENDED
                    | EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_UNICODE_ENVIRONMENT,
                env.as_ptr().cast(),
                dir.as_ptr(),
                &info.StartupInfo,
                &mut process,
            ) != 0;
        let error = (!ok).then(io::Error::last_os_error);
        DeleteProcThreadAttributeList(attributes);
        if let Some(error) = error {
            return Err(error);
        }
        let thread = OwnedHandle::from_raw_handle(process.hThread);
        let child = OwnedHandle::from_raw_handle(process.hProcess);
        let job = Job::attach(&child).and_then(|job| match ResumeThread(thread.as_raw_handle()) {
            1 => Ok(job),
            u32::MAX => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("unexpected browser thread state")),
        });
        match job {
            Ok(job) => Ok((Process(child, job), hear, send)),
            Err(error) => {
                TerminateProcess(child.as_raw_handle(), 1);
                WaitForSingleObject(child.as_raw_handle(), 2000);
                Err(error)
            }
        }
    }
}
