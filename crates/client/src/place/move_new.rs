//! Rename a single entry relative to already open directories. Moving
//! worktrees and restoring a file both need the same no-replacement rule.
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::Path;

/// Neither the source nor destination name may refer to a parent. In
/// particular a concurrent create at the destination must win the race.
pub fn move_new_at(a: &File, from: &OsStr, b: &File, to: &OsStr) -> io::Result<()> {
    for name in [from, to] {
        if Path::new(name).file_name() != Some(name) || name.as_encoded_bytes().contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    move_leaf(a, from, b, to)
}

#[cfg(unix)]
fn move_leaf(a: &File, from: &OsStr, b: &File, to: &OsStr) -> io::Result<()> {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, io::AsRawFd},
    };
    let from = CString::new(from.as_bytes())?;
    let to = CString::new(to.as_bytes())?;
    // SAFETY: all descriptors and nul-terminated single components remain
    // valid until the call returns. Neither call follows the named leaf.
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            a.as_raw_fd(),
            from.as_ptr(),
            b.as_raw_fd(),
            to.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            a.as_raw_fd(),
            from.as_ptr(),
            b.as_raw_fd(),
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let result: i32 = {
        let _ = (a, b, from, to);
        -1
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn move_leaf(a: &File, from: &OsStr, b: &File, to: &OsStr) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, MoveFileExW};
    let full = |dir: &File, leaf: &OsStr| -> io::Result<Vec<u16>> {
        if leaf.encode_wide().any(|c| c == u16::from(b':')) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut path = vec![0u16; 32768];
        // SAFETY: dir is open and path is a writable UTF-16 buffer of the
        // advertised capacity. A too-small buffer is not used as a path.
        let len = unsafe {
            GetFinalPathNameByHandleW(dir.as_raw_handle(), path.as_mut_ptr(), path.len() as u32, 0)
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len >= path.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        path.truncate(len);
        if path.last() != Some(&92) {
            path.push(92)
        }
        path.extend(leaf.encode_wide());
        path.push(0);
        Ok(path)
    };
    let (src, dst) = (full(a, from)?, full(b, to)?);
    // SAFETY: flags zero prohibit replacement and cross-volume copy.
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neither_an_existing_destination_nor_a_parent_can_be_replaced() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path();
        let mut options = File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        let dir = options.read(true).open(path)?;
        std::fs::write(path.join("one"), "first")?;
        std::fs::write(path.join("two"), "second")?;
        let rename = |to: &str| move_new_at(&dir, "one".as_ref(), &dir, to.as_ref());
        for bad in ["two", "../out", "..", ".", "one/two", ""] {
            assert!(rename(bad).is_err());
        }
        assert_eq!(std::fs::read(path.join("two"))?, b"second");
        rename("новый документ")?;
        assert!(!path.join("one").exists());
        assert_eq!(std::fs::read(path.join("новый документ"))?, b"first");
        Ok(())
    }
}
