//! Windows browser stand-in. Read the actual inherited handles after
//! CreateProcessW, including when both the app name and profile have spaces.
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{BorrowedHandle, RawHandle};
use std::path::Path;

#[path = "../../../client/tests/support/console.rs"]
mod console;

fn pipe(fd: i32) -> File {
    unsafe extern "C" {
        fn _get_osfhandle(fd: i32) -> isize;
    }
    // SAFETY: the C runtime owns the descriptors inherited at startup. Keep
    // them open and give Rust a separate owner of each cloned handle.
    unsafe {
        let value = _get_osfhandle(fd);
        assert!(value > 0);
        let handle = BorrowedHandle::borrow_raw(value as RawHandle);
        File::from(handle.try_clone_to_owned().unwrap())
    }
}

fn main() {
    console::assert_hidden();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().unwrap();
    let root = exe.parent().unwrap();
    if let Some(name) = root.file_name().and_then(|s| s.to_str())
        && name.starts_with("hn-console-")
    {
        // The real browser launch supplies a clean environment. Its test
        // binary carries the unique desktop name in its directory instead.
        check_desktop(name);
        if args == ["agent"] {
            return;
        }
        if args == ["engine"] {
            let home = std::env::var_os("HERDR_NATIVE_HOME").unwrap();
            let home = Path::new(&home).canonicalize().unwrap();
            assert_eq!(home, root.join("engine").canonicalize().unwrap());
            File::create_new(home.join("ready")).unwrap();
            return;
        }
    }
    let value = |key: &str| args.iter().find_map(|s| s.strip_prefix(key)).unwrap();
    assert!(args.iter().any(|s| s == "--remote-debugging-pipe"));
    assert!(
        !args
            .iter()
            .any(|s| s.starts_with("--remote-debugging-port"))
    );
    let dir = std::env::current_dir().unwrap().canonicalize().unwrap();
    let profile = Path::new(value("--user-data-dir=")).canonicalize().unwrap();
    assert_eq!(profile, dir.join("data"));
    assert_eq!(std::env::temp_dir().canonicalize().unwrap(), dir);
    for (name, leaf) in [("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")] {
        let home = std::env::var_os(name).unwrap();
        let path = Path::new(&home).canonicalize().unwrap();
        assert_eq!(path, dir.join("AppData").join(leaf));
        assert!(path.is_dir());
    }
    // A browser has to be able to resolve CSIDL_LOCAL_APPDATA in order to
    // distinguish the private preview profile from the default profile.
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetFolderPathW(window: usize, id: i32, token: usize, kind: u32, dest: *mut u16)
        -> i32;
    }
    let mut buffer = [0u16; 260];
    // SAFETY: the documented MAX_PATH buffer lives through the call.
    assert_eq!(
        unsafe { SHGetFolderPathW(0, 0x1c, 0, 0, buffer.as_mut_ptr()) },
        0
    );
    let (read, mut write) = (pipe(3), pipe(4));
    let mut line = Vec::new();
    BufReader::new(read).read_until(0, &mut line).unwrap();
    assert!(line.ends_with(&[0]));
    write.write_all(&line).unwrap();
}

fn check_desktop(expected: &str) {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(thread: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            object: *mut c_void,
            index: i32,
            value: *mut c_void,
            len: u32,
            used: *mut u32,
        ) -> i32;
    }
    const UOI_NAME: i32 = 2;
    let mut name = [0u16; 64];
    let mut used = 0;
    // SAFETY: the OS owns our current desktop. The buffer length is in bytes.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        assert!(!desktop.is_null());
        assert_ne!(
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as _,
                &mut used,
            ),
            0
        );
    }
    assert!(name.starts_with(&expected.encode_utf16().chain([0]).collect::<Vec<_>>()));
}
