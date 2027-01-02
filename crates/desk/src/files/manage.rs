//! File tree actions. Only individual entries under an existing checkout may change.
use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

pub(super) struct Affected {
    entries: Vec<(PathBuf, PathBuf)>,
}

impl Affected {
    pub(super) fn new(source: PathBuf, target: Option<PathBuf>) -> Self {
        let entries = std::iter::once(source)
            .chain(target)
            .map(|path| {
                let resolved = resolve(&path);
                (path, resolved)
            })
            .collect();
        Self { entries }
    }

    pub(super) fn contains(&self, candidate: &Path) -> bool {
        let matches_resolved =
            |resolved: &Path| self.entries.iter().any(|(_, path)| under(resolved, path));
        self.entries.iter().any(|(path, _)| under(candidate, path))
            || matches_resolved(&resolve(candidate))
            // A child symlink can resolve outside the directory being moved.
            || candidate.ancestors().skip(1).filter_map(|path| path.canonicalize().ok())
                .any(|ancestor| matches_resolved(&ancestor))
    }
}

/// Keep missing names following the deepest existing ancestor, so drafts for
/// deleted files and proposed destinations still resolve through root aliases.
fn resolve(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(absolute) = fs::canonicalize(ancestor) {
            return absolute.join(path.strip_prefix(ancestor).expect("ancestor of path"));
        }
    }
    path.to_owned()
}

fn under(path: &Path, ancestor: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        let path = path.to_string_lossy().to_lowercase();
        let ancestor = ancestor.to_string_lossy().to_lowercase();
        return Path::new(&path).starts_with(Path::new(&ancestor));
    }
    path.starts_with(ancestor)
}

fn parts(relative: &str) -> Result<Vec<&str>> {
    ensure!(!relative.contains('\0'), "invalid path");
    #[cfg(windows)]
    ensure!(!relative.contains(['\\', ':']), "invalid path");
    let parts: Vec<_> = relative.split('/').collect();
    for part in &parts {
        ensure!(
            matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            ) && !part.eq_ignore_ascii_case(".git"),
            "invalid path"
        );
        #[cfg(windows)]
        ensure!(!part.ends_with([' ', '.']), "invalid path");
    }
    Ok(parts)
}

pub(super) fn change(root: &Path, path: &str, target: Option<&str>) -> Result<()> {
    ensure!(
        root.is_absolute() && root.parent().is_some(),
        "invalid root"
    );
    let path = parts(path)?;
    let target = target.map(parts).transpose()?;
    let root: std::path::PathBuf = root.components().collect();
    platform::change(&root, &path, target.as_deref())
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::CString,
        fs::File,
        io,
        os::fd::{AsRawFd, FromRawFd},
        os::unix::fs::OpenOptionsExt,
    };

    const FLAGS: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    fn parent(root: &File, parts: &[&str]) -> Result<(File, CString)> {
        let (name, dirs) = parts.split_last().expect("validated nonempty path");
        let mut dir = root.try_clone()?;
        for part in dirs {
            let part = CString::new(*part)?;
            // Each step opens one child of the held directory without following links.
            let fd = unsafe { libc::openat(dir.as_raw_fd(), part.as_ptr(), FLAGS) };
            if fd < 0 {
                return Err(io::Error::last_os_error().into());
            }
            // A successful openat returned a new descriptor owned by this process.
            dir = unsafe { File::from_raw_fd(fd) };
        }
        Ok((dir, CString::new(*name)?))
    }

    pub(super) fn change(root: &Path, path: &[&str], target: Option<&[&str]>) -> Result<()> {
        let root = File::options().read(true).custom_flags(FLAGS).open(root)?;
        let (from, name) = parent(&root, path)?;
        let fd = from.as_raw_fd();
        let mut entry = std::mem::MaybeUninit::<libc::stat>::uninit();
        // Inspect the entry itself. The pointer refers to writable storage for stat.
        if unsafe {
            libc::fstatat(
                fd,
                name.as_ptr(),
                entry.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        // fstatat initialized the result on success.
        let kind = unsafe { entry.assume_init() }.st_mode & libc::S_IFMT;
        ensure!(
            matches!(kind, libc::S_IFDIR | libc::S_IFREG),
            "not a regular entry"
        );
        let status = match target {
            Some(target) => {
                let (to, next) = parent(&root, target)?;
                return move_new(fd, &name, to.as_raw_fd(), &next);
            }
            None => {
                let flags = if kind == libc::S_IFDIR {
                    libc::AT_REMOVEDIR
                } else {
                    0
                };
                // The live directory descriptor keeps resolution anchored.
                unsafe { libc::unlinkat(fd, name.as_ptr(), flags) }
            }
        };
        if status != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn move_new(from: i32, name: &std::ffi::CStr, to: i32, next: &std::ffi::CStr) -> Result<()> {
        // Both names are terminated and their parent descriptors stay live for the call.
        #[cfg(target_os = "linux")]
        let status = unsafe {
            libc::renameat2(
                from,
                name.as_ptr(),
                to,
                next.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        let status = unsafe {
            libc::renameatx_np(from, name.as_ptr(), to, next.as_ptr(), libc::RENAME_EXCL)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let status = anyhow::bail!("unsupported platform");
        if status != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        fs::File,
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
        path::PathBuf,
    };

    fn hold_dir(path: &Path) -> Result<File> {
        const READ_ATTRIBUTES: u32 = 0x80;
        const SHARE_READ_WRITE: u32 = 3;
        const OPEN_DIRECTORY_WITHOUT_FOLLOWING_REPARSE_POINTS: u32 = 0x02200000;
        let dir = File::options()
            .access_mode(READ_ATTRIBUTES)
            .share_mode(SHARE_READ_WRITE)
            .custom_flags(OPEN_DIRECTORY_WITHOUT_FOLLOWING_REPARSE_POINTS)
            .open(path)?;
        let metadata = dir.metadata()?;
        ensure!(
            metadata.is_dir() && metadata.file_attributes() & 0x400 == 0,
            "invalid directory"
        );
        Ok(dir)
    }

    fn entry(root: &Path, parts: &[&str], held: &mut Vec<File>) -> Result<PathBuf> {
        let (name, dirs) = parts.split_last().expect("validated nonempty path");
        let mut path = root.to_owned();
        for part in dirs {
            path.push(part);
            held.push(hold_dir(&path)?);
        }
        // A Windows long name can also be reached through an 8.3 alias.
        let canonical_root = root.canonicalize()?;
        let canonical = path.canonicalize()?;
        let relative = canonical.strip_prefix(&canonical_root)?;
        ensure!(
            !relative
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case(".git")),
            "invalid path"
        );
        let entry = path.join(name);
        if let Ok(actual) = entry.canonicalize() {
            ensure!(
                !actual
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(".git")),
                "invalid path"
            );
        }
        Ok(entry)
    }

    pub(super) fn change(root: &Path, path: &[&str], target: Option<&[&str]>) -> Result<()> {
        // Keep every ancestor open without delete sharing until the operation completes.
        let ancestors: Vec<_> = root.ancestors().collect();
        let mut held = ancestors
            .into_iter()
            .rev()
            .map(hold_dir)
            .collect::<Result<Vec<_>>>()?;
        let from = entry(root, path, &mut held)?;
        let metadata = fs::symlink_metadata(&from)?;
        ensure!(
            metadata.file_attributes() & 0x400 == 0 && (metadata.is_dir() || metadata.is_file()),
            "not a regular entry"
        );
        match target {
            Some(target) => move_new(&from, &entry(root, target, &mut held)?),
            None if metadata.is_dir() => Ok(fs::remove_dir(from)?),
            None => Ok(fs::remove_file(from)?),
        }
    }

    fn move_new(from: &Path, to: &Path) -> Result<()> {
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (a, b) = (wide(from), wide(to));
        unsafe extern "system" {
            fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        // Both paths are NUL-terminated. Zero flags require a rename without replacement or copying.
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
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

#[cfg(unix)]
#[test]
fn rejects_a_checkout_root_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep"), "original").unwrap();
    let root = dir.path().join("checkout");
    std::os::unix::fs::symlink(outside.path(), &root).unwrap();

    assert!(change(&root, "keep", None).is_err());
    assert_eq!(
        fs::read_to_string(outside.path().join("keep")).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[test]
fn protects_editors_and_missing_drafts_through_checkout_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(real.join("nested/project")).unwrap();
    fs::write(real.join("nested/project/open"), "text").unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();

    let affected = Affected::new(real.join("nested"), Some(real.join("moved")));
    assert!(affected.contains(&alias.join("nested/project/open")));
    assert!(affected.contains(&alias.join("moved/unsaved")));
    assert!(!affected.contains(&alias.join("nested-other/open")));
}

#[cfg(windows)]
#[test]
fn protects_editors_through_windows_case_aliases() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Nested")).unwrap();
    let affected = Affected::new(dir.path().join("Nested"), None);
    assert!(affected.contains(&dir.path().join("nEsTeD/unsaved")));
    assert!(!affected.contains(&dir.path().join("NestedOther/unsaved")));
}
