//! Bound every move to verified directories. A destination created while
//! the confirmation is visible, even an empty directory, must survive.
use super::*;
use std::fs::File;

pub(super) type Identity = (u64, u64);

pub(super) fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(unix)]
    {
        !meta.is_symlink()
    }
}

pub(super) fn regular(path: &Path) -> Result<File> {
    let m = path.symlink_metadata()?;
    ensure!(m.is_file() && plain(&m), "Expected a regular file");
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.read(true).open(path)?;
    let actual = file.metadata()?;
    ensure!(actual.is_file() && plain(&actual), "The file changed");
    Ok(file)
}

pub(super) fn identity(file: &File) -> Result<Identity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        Ok((m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        Ok(crate::private::identity(file)?)
    }
}

pub(super) fn folder(path: &Path) -> Result<Identity> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && plain(&meta),
        "Expected a folder, not a link"
    );
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.read(true).open(path)?;
    let actual = file.metadata()?;
    ensure!(actual.is_dir() && plain(&actual), "The folder changed");
    identity(&file)
}

pub(super) fn vacant(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn move_new(src: &Path, dst: &Path) -> Result<()> {
    let side = |path: &Path| -> Result<_> {
        let parent = path.parent().context("Missing worktree parent")?;
        ensure!(
            wire(&parent.canonicalize()?) == wire(parent),
            "The parent folder changed"
        );
        let mut options = File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            crate::private::check_folder(parent)?;
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let dir = options.read(true).open(parent)?;
        ensure!(plain(&dir.metadata()?), "The parent folder changed");
        let name = path.file_name().context("Missing filename")?.to_owned();
        Ok((dir, name))
    };
    let (a, from) = side(src)?;
    let (b, to) = side(dst)?;
    crate::place::move_new_at(&a, &from, &b, &to)?;
    Ok(())
}
