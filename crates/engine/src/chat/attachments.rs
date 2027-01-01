//! Identity of the files selected for delayed delivery. Only the final
//! check can read inline images, from the very handles it verified.
use agents::Picture;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::Instant;
use talk::dispatch::Paused;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    volume: u64,
    id: [u8; 16],
    size: u64,
    written: (i64, i64),
    changed: (i64, i64),
}

pub(crate) fn inspect(files: &[String], by: Instant) -> Option<Vec<Stamp>> {
    files.iter().map(|name| stamp(&open(name, by)?)).collect()
}

pub(crate) fn verify(
    files: &[String],
    selected: &[Stamp],
    inline: bool,
    by: Instant,
) -> Result<Vec<Picture>, Paused> {
    if files.len() != selected.len() {
        return Err(Paused::Changed);
    }
    let mut pictures = Vec::new();
    let mut remaining = 32_usize << 20;
    let mut read = false;
    for (name, expected) in files.iter().zip(selected) {
        let file = open(name, by).ok_or(Paused::Unavailable)?;
        if stamp(&file).ok_or(Paused::Unavailable)? != *expected {
            return Err(Paused::Changed);
        }
        if inline && talk::is_picture(name) {
            read = true;
            if let Some(picture) = crate::shrink::selected(&file, expected.size) {
                remaining = remaining
                    .checked_sub(picture.data.len())
                    .ok_or(Paused::Unavailable)?;
                pictures.push(picture);
            }
        }
    }
    // The paths also go to the agent. A replacement or an in-place edit
    // during decoding invalidates the entire prompt, including earlier files.
    if read && inspect(files, by).ok_or(Paused::Unavailable)? != selected {
        return Err(Paused::Changed);
    }
    Ok(pictures)
}

fn open(name: &str, by: Instant) -> Option<File> {
    if Instant::now() >= by {
        return None;
    }
    let path = Path::new(name);
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK also covers a FIFO replacing a file after symlink_metadata.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path).ok()
}

#[cfg(unix)]
fn stamp(file: &File) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.ino() == 0 {
        return None;
    }
    Some(Stamp {
        volume: info.dev(),
        id: u128::from(info.ino()).to_le_bytes(),
        size: info.len(),
        written: (info.mtime(), info.mtime_nsec()),
        changed: (info.ctime(), info.ctime_nsec()),
    })
}

#[cfg(windows)]
fn stamp(file: &File) -> Option<Stamp> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_ID_INFO, FILE_TYPE_DISK, FileBasicInfo,
        FileIdInfo, GetFileInformationByHandleEx, GetFileType,
    };
    let mut id = FILE_ID_INFO::default();
    let mut info = FILE_BASIC_INFO::default();
    let handle = file.as_raw_handle();
    // SAFETY: the File owns the live handle throughout both synchronous
    // calls. Each output matches its Win32 information class and size.
    let ok = unsafe {
        GetFileType(handle) == FILE_TYPE_DISK
            && GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                std::ptr::from_mut(&mut info).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                std::ptr::from_mut(&mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            ) != 0
    };
    let metadata = file.metadata().ok()?;
    if !ok
        || !metadata.is_file()
        || info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || id.FileId.Identifier == [0; 16]
    {
        return None;
    }
    Some(Stamp {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
        size: metadata.len(),
        written: (info.LastWriteTime, 0),
        changed: (info.ChangeTime, info.CreationTime),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, FileTimes};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn verify_every_identity_even_when_the_path_length_and_write_time_match() {
        let home = tempfile::tempdir().unwrap();
        let same = home.path().join("shop.txt");
        let path = home.path().join("товар 1.txt");
        fs::write(&same, b"test").unwrap();
        let write = |seconds| {
            fs::write(&path, b"cart").unwrap();
            let stamp = UNIX_EPOCH + Duration::from_secs(seconds);
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(stamp))
                .unwrap();
        };
        let names = [
            same.to_string_lossy().to_string(),
            path.to_string_lossy().to_string(),
        ];
        let check = || inspect(&names, Instant::now() + Duration::from_secs(3)).unwrap();
        write(1_700_000_000);
        let before = check();
        assert_eq!(before, check());
        write(1_710_000_000);
        let newer = check();
        assert_ne!(before[1].written, newer[1].written);
        fs::rename(&path, home.path().join("previous")).unwrap();
        write(1_700_000_000);
        let replaced = check();
        assert_eq!(before[0], replaced[0]);
        assert_eq!(before[1].size, replaced[1].size);
        assert_eq!(before[1].written, replaced[1].written);
        assert_ne!(before[1].id, replaced[1].id);
        assert!(inspect(&names, Instant::now()).is_none());
        assert!(
            inspect(
                &["shop.txt".into()],
                Instant::now() + Duration::from_secs(1)
            )
            .is_none()
        );
        fs::remove_file(&path).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&same, &path).unwrap();
        assert!(inspect(&names, Instant::now() + Duration::from_secs(1)).is_none());
    }
}
