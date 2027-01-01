//! WI-8. Exercise the normal launch paths on a fresh non-input desktop.
//! The process that owns a Win32 console window may be the console host.
//! A process-specific event hook would miss those windows. The out-of-context
//! hook is restricted to this desktop and never installed on the caller's.
//! https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwineventhook
use std::cell::RefCell;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::GetConsoleWindow;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_OBJECT_SHOW, IsWindowVisible, MSG, OBJID_WINDOW, PM_NOREMOVE,
    PM_REMOVE, PeekMessageW, WINEVENT_OUTOFCONTEXT,
};

const CASE: &str =
    "chromium::pipe::a_new_windows_process_can_use_both_ends_of_the_browser_transport";
const HOSTED: [(&str, &str); 4] = [
    ("GITHUB_ACTIONS", "true"),
    ("RUNNER_ENVIRONMENT", "github-hosted"),
    ("RUNNER_OS", "Windows"),
    ("RUNNER_ARCH", "X64"),
];

pub(super) fn check() -> io::Result<()> {
    for (key, value) in HOSTED {
        assert_eq!(env::var(key).as_deref(), Ok(value));
    }
    let temp = PathBuf::from(env::var_os("RUNNER_TEMP").unwrap());
    assert!(temp.is_absolute());
    if let Ok(phase) = env::var("HERDR_DESKTOP_PHASE") {
        return child(&temp, &phase);
    }
    let dir = tempfile::Builder::new()
        .prefix("hn-console-")
        .rand_bytes(24)
        .tempdir_in(temp)?;
    client::private::directory(dir.path())?;
    super::compile_peer(dir.path())?;
    let root = dir.path().to_owned();
    thread::spawn(move || {
        let desktop = Desktop::new(&name(&root))?;
        let _events = Events::listen(&desktop)?;
        let visible = run(&root, "control", CREATE_NEW_CONSOLE)?;
        let console = fs::read_to_string(root.join("control"))?
            .parse::<usize>()
            .unwrap();
        assert!(
            visible.contains(&console),
            "missed the visible control console"
        );
        let unexpected = run(&root, "hidden", CREATE_NO_WINDOW)?;
        assert!(root.join("done").is_file(), "the hidden driver did not run");
        assert!(unexpected.is_empty(), "a hidden launch showed a window");
        io::Result::Ok(())
    })
    .join()
    .unwrap()?;
    dir.close()?;
    let mut report = OpenOptions::new()
        .append(true)
        .create(true)
        .open(env::var_os("GITHUB_STEP_SUMMARY").unwrap())?;
    writeln!(
        report,
        "WI-8 – private desktop detected the control console. No windows appeared during Git, stand-in agent, engine, preview pipe and installed browser launches."
    )
}

fn name(root: &Path) -> String {
    let name = root.file_name().unwrap().to_str().unwrap();
    let id = name.strip_prefix("hn-console-").unwrap();
    assert!(id.len() == 24 && id.bytes().all(|c| c.is_ascii_alphanumeric()));
    name.to_owned()
}

// The test harness itself runs twice on the private desktop. An explicit
// desktop in STARTUPINFO keeps even the visible control off the input desk.
fn child(root: &Path, phase: &str) -> io::Result<()> {
    assert_eq!(root.canonicalize()?, env::current_dir()?.canonicalize()?);
    verify(&name(root))?;
    // SAFETY: this is our own console. Windows retains the handle.
    let console = unsafe { GetConsoleWindow() };
    if phase == "control" {
        assert!(!console.is_null());
        let start = Instant::now();
        // SAFETY: this handle belongs to the calling console process.
        while unsafe { IsWindowVisible(console) } == 0 {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(10));
        }
        fs::write(root.join("control"), (console as usize).to_string())?;
        thread::sleep(Duration::from_millis(450));
        return Ok(());
    }
    assert_eq!(phase, "hidden");
    assert!(console.is_null());
    let peer = root.join(super::tests::PEER_NAME);
    let mark = |stage: &str| fs::write(root.join("stage"), stage);
    mark("Git")?;
    let git = PathBuf::from(env::var_os("ProgramFiles").unwrap()).join("Git/cmd/git.exe");
    let output = client::background(&mut Command::new(git))
        .arg("--version")
        .output()?;
    assert!(output.status.success() && output.stdout.starts_with(b"git version "));
    mark("agent")?;
    assert!(
        client::job::spawn(Command::new(&peer).arg("agent"))?
            .wait()?
            .success()
    );
    mark("engine")?;
    let home = client::Home::at(root.join("engine")).map_err(io::Error::other)?;
    client::start_engine(&peer, &home).map_err(io::Error::other)?;
    let start = Instant::now();
    while !home.path().join("ready").is_file() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    mark("browser pipe")?;
    super::check_pipe(&peer)?;
    mark("installed browser")?;
    super::tests::check_installed();
    fs::write(root.join("done"), [])
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn verify(expected: &str) -> io::Result<()> {
    let mut actual = [0u16; 64];
    let mut input = 1i32;
    let mut size = 0;
    // SAFETY: the OS owns the current desktop. Both buffers are valid for
    // the byte lengths supplied. UOI_IO answers whether this desktop gets input.
    unsafe {
        let current = GetThreadDesktop(GetCurrentThreadId());
        if current.is_null()
            || GetUserObjectInformationW(
                current,
                UOI_NAME,
                actual.as_mut_ptr().cast(),
                size_of_val(&actual) as _,
                &mut size,
            ) == 0
            || GetUserObjectInformationW(
                current,
                UOI_IO,
                (&raw mut input).cast(),
                size_of_val(&input) as _,
                &mut size,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    assert!(
        actual.starts_with(&wide(expected)) && input == 0,
        "private desktop required"
    );
    Ok(())
}

struct Desktop {
    old: HDESK,
    owned: HDESK,
    name: String,
}

impl Desktop {
    fn new(name: &str) -> io::Result<Self> {
        let id = wide(name);
        let access =
            DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_HOOKCONTROL;
        // SAFETY: this new thread has no windows. The name is unique and
        // NUL-terminated. No desktop switch or inheritable handles.
        unsafe {
            let old = GetThreadDesktop(GetCurrentThreadId());
            if old.is_null() {
                return Err(io::Error::last_os_error());
            }
            let prior = OpenDesktopW(id.as_ptr(), 0, 0, DESKTOP_READOBJECTS);
            if !prior.is_null() {
                CloseDesktop(prior);
                return Err(io::Error::other("desktop already exists"));
            }
            let owned = CreateDesktopW(id.as_ptr(), null(), null(), 0, access, null());
            if owned.is_null() {
                return Err(io::Error::last_os_error());
            }
            let desktop = Self {
                old,
                owned,
                name: name.into(),
            };
            if SetThreadDesktop(owned) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(desktop)
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: this same thread has removed its event hook first.
        unsafe {
            SetThreadDesktop(self.old);
            CloseDesktop(self.owned);
        }
    }
}

thread_local! {
    static SHOWN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

// Keep only the HWND number. Never query, enumerate or interact with windows.
// Even a window that has closed before the event is delivered must count.
unsafe extern "system" fn shown(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if !hwnd.is_null() && object == OBJID_WINDOW && child == 0 {
        SHOWN.with_borrow_mut(|v| v.push(hwnd as usize));
    }
}

struct Events(HWINEVENTHOOK);

impl Events {
    fn listen(desktop: &Desktop) -> io::Result<Self> {
        verify(&desktop.name)?;
        // SAFETY: create the private thread's message queue before the
        // first event can be queued. No messages from other threads.
        unsafe {
            PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
        }
        // SAFETY: both zero filters cover only the verified private desktop.
        // The callback runs on this thread while it pumps messages.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                null_mut(),
                Some(shown),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(hook))
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: unhook on the installing thread, before leaving its desktop.
        unsafe {
            UnhookWinEvent(self.0);
        }
    }
}

// Keep the driver independent of the runner's credentials, home and PATH.
fn environment(root: &Path, phase: &str) -> Vec<u16> {
    let system = PathBuf::from(env::var_os("SystemRoot").unwrap());
    let mut vars = std::collections::BTreeMap::<_, std::ffi::OsString>::new();
    for (key, value) in HOSTED {
        vars.insert(key, value.into());
    }
    for key in [
        "APPDATA",
        "HOME",
        "LOCALAPPDATA",
        "RUNNER_TEMP",
        "TEMP",
        "TMP",
        "USERPROFILE",
    ] {
        vars.insert(key, root.into());
    }
    vars.insert("SYSTEMROOT", system.clone().into());
    vars.insert("WINDIR", system.clone().into());
    for key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432"] {
        if let Some(value) = env::var_os(key) {
            vars.insert(key, value);
        }
    }
    vars.insert("PATH", system.join("System32").into());
    vars.insert("HERDR_APP_HOME", root.join("app").into());
    vars.insert("HERDR_NATIVE_HOME", root.join("engine").into());
    vars.insert("HC_SESSION", format!("test-{}", name(root)).into());
    vars.insert("HERDR_DESKTOP_PHASE", phase.into());
    vars.insert("HERDR_NATIVE_CONSOLE_TEST", "github-hosted".into());
    let mut entries = Vec::new();
    for (key, value) in vars {
        entries.extend(key.encode_utf16());
        entries.push(u16::from(b'='));
        entries.extend(value.encode_wide());
        entries.push(0);
    }
    entries.push(0);
    entries
}

fn run(root: &Path, phase: &str, flags: u32) -> io::Result<Vec<usize>> {
    let app = wide(env::current_exe()?.to_str().unwrap());
    let mut cmd = wide(&format!("web-test --exact {CASE} --test-threads=1"));
    let cwd = wide(root.to_str().unwrap());
    let env = environment(root, phase);
    let mut desktop = wide(&name(root));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as _,
        lpDesktop: desktop.as_mut_ptr(),
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: all paths are absolute and terminated, the desktop name is from
    // the same fresh directory, cmd is writable. No inherited handles.
    let (child, job) = unsafe {
        if CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            flags | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &startup,
            &mut process,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let child = OwnedHandle::from_raw_handle(process.hProcess);
        let thread = OwnedHandle::from_raw_handle(process.hThread);
        let job = client::job::Job::attach(&child).and_then(|job| {
            if ResumeThread(thread.as_raw_handle()) == 1 {
                Ok(job)
            } else {
                Err(io::Error::other(
                    "could not resume the private desktop driver",
                ))
            }
        });
        match job {
            Ok(job) => (child, job),
            Err(error) => {
                TerminateProcess(child.as_raw_handle(), 1);
                WaitForSingleObject(child.as_raw_handle(), 2000);
                return Err(error);
            }
        }
    };
    let start = Instant::now();
    let mut ended = None;
    let mut msg = MSG::default();
    // SAFETY: we pump only this thread's message queue. Keep the driver's
    // handle and its job alive until after the final queued events.
    unsafe {
        loop {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            if start.elapsed() > Duration::from_secs(45) {
                job.terminate()?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "private desktop driver",
                ));
            }
            if let Some(end) = ended {
                if Instant::now() >= end {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            } else {
                match WaitForSingleObject(child.as_raw_handle(), 5) {
                    WAIT_TIMEOUT => continue,
                    WAIT_OBJECT_0 => ended = Some(Instant::now() + Duration::from_millis(200)),
                    _ => return Err(io::Error::last_os_error()),
                }
            }
        }
        let mut code = 1;
        if GetExitCodeProcess(child.as_raw_handle(), &mut code) == 0 || code != 0 {
            let stage = fs::read_to_string(root.join("stage")).unwrap_or_else(|_| phase.into());
            return Err(io::Error::other(format!(
                "private desktop {stage} exited with {code}"
            )));
        }
    }
    Ok(SHOWN.take())
}
