//! File tree actions. Only individual entries under an existing checkout may change.
use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

fn entry(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_owned();
    #[cfg(windows)]
    ensure!(!relative.contains(['\\', ':', '\0']), "invalid path");
    for part in relative.split('/') {
        ensure!(
            matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            ) && !part.eq_ignore_ascii_case(".git"),
            "invalid path"
        );
        #[cfg(windows)]
        ensure!(!part.ends_with([' ', '.']), "invalid path");
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(m) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(m.file_attributes() & 0x400 == 0, "reparse point");
                }
                ensure!(m.is_dir() || m.is_file(), "not a regular entry");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_new(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // Both C strings live across the call. Exclusive rename avoids clobbering a racing writer.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn move_new(from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(from), wide(to));
    // Both paths are NUL-terminated. MoveFileW never replaces an existing destination.
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    if unsafe { MoveFileW(a.as_ptr(), b.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn move_new(_: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("unsupported platform")
}

pub(super) fn change(root: &Path, path: &str, target: Option<&str>) -> Result<()> {
    ensure!(
        root.is_absolute() && root.parent().is_some() && root.is_dir(),
        "invalid root"
    );
    let from = entry(root, path)?;
    match target {
        Some(target) => move_new(&from, &entry(root, target)?)?,
        None if from.is_dir() => fs::remove_dir(from)?,
        None => fs::remove_file(from)?,
    }
    Ok(())
}

#[test]
fn no_overwrite_no_recursive_delete_no_escape() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("site")).unwrap();
    fs::write(root.join("shop"), "draft").unwrap();
    fs::write(root.join("site/a"), "kept").unwrap();
    for target in ["../x", ".git/config", "/x", "site/a", "", "site/./b"] {
        assert!(change(root, "shop", Some(target)).is_err());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("site"), root.join("link")).unwrap();
        assert!(change(root, "link/a", None).is_err());
    }
    assert!(change(root, "site", None).is_err());
    change(root, "shop", Some("site/b")).unwrap();
    assert_eq!(fs::read_to_string(root.join("site/b")).unwrap(), "draft");
    assert_eq!(fs::read_to_string(root.join("site/a")).unwrap(), "kept");
    change(root, "site/b", None).unwrap();
    assert!(!root.join("site/b").exists());
    change(root, "site/a", None).unwrap();
    change(root, "site", None).unwrap();
    assert!(!root.join("site").exists());
}
