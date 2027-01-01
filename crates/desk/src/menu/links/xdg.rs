//! Installed desktop applications on freedesktop systems.
use super::platform::{self, Handler, Target};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn read(command: &mut Command) -> io::Result<String> {
    let output = command.env("LC_ALL", "C").output()?;
    if !output.status.success() {
        return Err(io::Error::other(output.status.to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn entry(id: &str, data: &[PathBuf]) -> Option<PathBuf> {
    if id.contains(['/', '\\', '\0']) || !id.ends_with(".desktop") || id.starts_with('.') {
        return None;
    }
    data.iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join("applications").join(id))
        .find(|p| p.is_file())
}

pub fn apps(path: Option<&Path>) -> io::Result<Vec<Handler>> {
    let mime = match path {
        Some(file) => read(
            Command::new("xdg-mime")
                .args(["query", "filetype"])
                .arg(file),
        )?,
        None => "x-scheme-handler/https".to_owned(),
    };
    let default =
        read(Command::new("xdg-mime").args(["query", "default", &mime])).unwrap_or_default();
    let all = read(Command::new("gio").args(["mime", &mime])).unwrap_or_default();
    let mut data = vec![];
    if let Some(home) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".local/share")))
    {
        data.push(home);
    }
    let dirs =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data.extend(std::env::split_paths(&dirs));
    let mut out = vec![];
    for id in std::iter::once(default.as_str()).chain(all.lines().map(str::trim)) {
        let Some(path) = entry(id, &data) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut lines = raw
            .lines()
            .skip_while(|line| line.trim() != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['));
        let Some(name) = lines.find_map(|line| line.strip_prefix("Name=")) else {
            continue;
        };
        out.push(Handler {
            name: name.into(),
            path,
            default: id == default,
        });
    }
    Ok(out)
}

pub fn open(target: &Target, app: Option<&Path>) -> io::Result<()> {
    match app {
        #[cfg(target_os = "linux")]
        Some(path) if matches!(target, Target::Browser(_, suffix) if !suffix.is_empty()) => {
            launch_uri(path, &target.address())
        }
        Some(path) => platform::checked(
            Command::new("gio")
                .arg("launch")
                .arg(path)
                .arg(target.address()),
        ),
        None => platform::checked(Command::new("xdg-open").arg(target.address())),
    }
}

/// GPUI's current X11 and Wayland writers advertise text only. Let the
/// clipboard owner supply a typed stream to other applications instead.
pub fn put(mime: &str, bytes: &[u8]) -> io::Result<()> {
    let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let mut copy = Command::new("wl-copy");
        copy.args(["--type", mime]);
        copy
    } else {
        let mut copy = Command::new("xclip");
        copy.args(["-selection", "clipboard", "-t", mime, "-in"]);
        copy
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = child
        .stdin
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?
        .write_all(bytes);
    let status = child.wait()?;
    result?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(status.to_string()))
    }
}

// The gio command converts a file URL back to a path. Pass the original URI
// to the selected handler so its query and fragment can reach the browser.
// Resolve GIO only here. A machine without a desktop, e.g. WSL, needs none.
#[cfg(target_os = "linux")]
fn launch_uri(app: &Path, uri: &str) -> io::Result<()> {
    use libloading::Library;
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt as _;
    use std::ptr::null_mut;
    use std::sync::OnceLock;

    #[repr(C)]
    struct List {
        data: *mut c_void,
        next: *mut List,
        prev: *mut List,
    }
    type Desktop = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type Launch =
        unsafe extern "C" fn(*mut c_void, *mut List, *mut c_void, *mut *mut c_void) -> c_int;
    type Release = unsafe extern "C" fn(*mut c_void);

    static GIO: OnceLock<Option<Library>> = OnceLock::new();
    let name = CString::new(app.as_os_str().as_bytes())?;
    let uri = CString::new(uri)?;
    let mut list = List {
        data: uri.as_ptr().cast_mut().cast(),
        next: null_mut(),
        prev: null_mut(),
    };
    // SAFETY: the system GIO library stays loaded, including for any callbacks.
    // These are the C signatures of GDesktopAppInfo and GAppInfo. launch_uris
    // borrows the single GList node and its string during the call. The app
    // holds one reference and the two optional arguments may both be null.
    unsafe {
        let gio = GIO
            .get_or_init(|| Library::new("libgio-2.0.so.0").ok())
            .as_ref()
            .ok_or(io::ErrorKind::Unsupported)?;
        let desktop = gio
            .get::<Desktop>(b"g_desktop_app_info_new_from_filename\0")
            .map_err(io::Error::other)?;
        let launch = gio
            .get::<Launch>(b"g_app_info_launch_uris\0")
            .map_err(io::Error::other)?;
        let release = gio
            .get::<Release>(b"g_object_unref\0")
            .map_err(io::Error::other)?;
        let info = desktop(name.as_ptr());
        if info.is_null() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let accepted = launch(info, &mut list, null_mut(), null_mut()) != 0;
        release(info);
        if accepted {
            Ok(())
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_registered_desktop_name_selects_a_handler() {
        let root = tempfile::tempdir().unwrap();
        let data = [root.path().to_path_buf()];
        let path = root.path().join("applications/shop.desktop");
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[Desktop Entry]\nName=Shop\n").unwrap();
        assert_eq!(entry("shop.desktop", &data), Some(path.clone()));
        assert!(entry(path.to_str().unwrap(), &data).is_none());
        assert!(entry("../applications/shop.desktop", &data).is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_local_browser_gets_the_uri_instead_of_a_path() {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("shop.desktop");
        let probe = root.path().join("record");
        let got = root.path().join("received");
        std::fs::write(&probe, r#"printf %s "$1" > "$(dirname "$0")/received""#).unwrap();
        std::fs::write(
            &entry,
            format!(
                "[Desktop Entry]\nType=Application\nName=Shop\nExec=/bin/sh \"{}\" %u\n",
                probe.display()
            ),
        )
        .unwrap();
        let target = Target::Browser("/shop/a #.html".into(), "?mode=screen#part".into());
        if let Err(error) = open(&target, Some(&entry)) {
            if error.kind() == io::ErrorKind::Unsupported {
                return;
            }
            panic!("local browser: {error}");
        }
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < limit {
            if std::fs::read_to_string(&got).is_ok_and(|s| !s.is_empty()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(std::fs::read_to_string(got).unwrap(), target.address());
    }
}
