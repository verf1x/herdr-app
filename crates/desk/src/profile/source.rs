//! Read a selected profile or a saved Kit view. Project paths inside this
//! data are just names. Never open a project or a substituted file to import it.
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or changed import source",
    )
}

pub(super) fn directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && plain(&m))
}

fn plain(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        !m.is_symlink()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT also rejects junctions and cloud stubs.
        m.file_attributes() & 0x400 == 0
    }
}

#[cfg(windows)]
fn open(path: &Path, max: u64) -> io::Result<File> {
    let file = client::private::open_import(path)?;
    if file.metadata()?.len() > max {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(unix)]
fn open(path: &Path, max: u64) -> io::Result<File> {
    use cap_std::fs::{Dir, MetadataExt as _, OpenOptions, OpenOptionsExt as _};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let parent = path.parent().ok_or_else(invalid)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let folder = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)?;
    let folder = Dir::from_std_file(folder);
    let before = folder.symlink_metadata(name)?;
    if !before.is_file() || before.len() > max {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = folder.open_with(name, options.read(true))?.into_std();
    let after = file.metadata()?;
    if !after.is_file()
        || after.len() != before.len()
        || after.nlink() != 1
        || (before.dev(), before.ino()) != (after.dev(), after.ino())
    {
        return Err(invalid());
    }
    Ok(file)
}

pub(super) fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let file = open(path, max)?;
    let len = file.metadata()?.len();
    let mut data = Vec::new();
    file.take(len.min(max)).read_to_end(&mut data)?;
    if data.len() as u64 != len {
        return Err(invalid());
    }
    Ok(data)
}

/// A legitimate transcript can span many turns. Decode it directly from the
/// checked handle, without allocating a file-sized input buffer or following
/// new data appended after opening.
pub(crate) fn snapshot<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let file = open(path, u64::MAX).ok()?;
    let len = file.metadata().ok()?.len();
    serde_json::from_reader(std::io::BufReader::new(file.take(len))).ok()
}
