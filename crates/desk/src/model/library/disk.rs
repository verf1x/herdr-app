//! Only the picker supplies a path. A file's contents cannot choose one.
use super::portable::{BYTES, FILES, Stored, Transcript};
use anyhow::{Result, bail, ensure};
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use talk::snapshot;
mod removal;
pub(super) use removal::Removal;

pub(super) const EXT: &str = ".jsonl.gz";
const FOLDER: &str = "thread-views";

fn path_ok(path: &Path) -> bool {
    if !path.is_absolute()
        || !path.file_name().and_then(|n| n.to_str()).is_some_and(|s| {
            s.len() > EXT.len()
                && s.ends_with(EXT)
                && !s.chars().any(|c| {
                    c.is_control()
                        || matches!(c,':'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    true
}

fn regular(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT, including junctions and cloud stubs.
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    m.is_file() && m.len() <= BYTES as u64
}

fn file(path: &Path, private: bool) -> Result<Vec<u8>> {
    let before = path.symlink_metadata()?;
    ensure!(regular(&before), "expected a regular file");
    #[cfg(unix)]
    let input = {
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?
    };
    #[cfg(windows)]
    let input = if private {
        client::private::open_read(path)?
    } else {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT keeps even a replaced link inert.
        File::options()
            .read(true)
            .custom_flags(0x0020_0000)
            .open(path)?
    };
    let after = input.metadata()?;
    ensure!(regular(&after), "file changed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            (before.dev(), before.ino()) == (after.dev(), after.ino()),
            "file changed"
        );
        ensure!(
            !private
                || (after.mode() & 0o077 == 0
                    && after.nlink() == 1
                    && after.uid() == path.parent().unwrap().metadata()?.uid()),
            "not a private file"
        );
    }
    let mut bytes = Vec::new();
    input.take(BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == after.len(), "file changed");
    Ok(bytes)
}

fn folder(home: &Path, create: bool) -> Result<PathBuf> {
    let dir = home.join(FOLDER);
    match dir.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_dir(), "not a directory");
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    meta.uid() == home.symlink_metadata()?.uid() && meta.mode() & 0o077 == 0,
                    "not a private folder"
                );
            }
            #[cfg(windows)]
            client::private::verify_directory(&dir)?;
        }
        Err(e) if create && e.kind() == ErrorKind::NotFound => {
            client::Home::at(dir.clone())?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}

pub(super) fn read(path: &Path) -> Result<Transcript> {
    ensure!(path_ok(path), "select a local thread file");
    Transcript::decode(&file(path, false)?)
}

pub(super) fn snapshot_items(path: &Path) -> Result<Vec<talk::Item>> {
    ensure!(
        path.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(snapshot::is_view)
            && path
                .parent()
                .is_some_and(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir())),
        "invalid snapshot"
    );
    Ok(serde_json::from_slice(&file(path, false)?)?)
}

pub(super) fn saved(home: &Path, chat: &str, record: &Stored) -> Result<Transcript> {
    ensure!(snapshot::is_view(chat), "invalid identity");
    let path = folder(home, false)?.join(format!("{chat}{EXT}"));
    let copy = Transcript::decode(&file(&path, true)?)?;
    ensure!(
        copy.id() == chat && &copy.stored() == record,
        "archive mismatch"
    );
    Ok(copy)
}

/// Never persist unverified gzip headers, foreign file metadata or field names.
pub(super) fn install(home: &Path, copy: &Transcript) -> Result<Stored> {
    let dir = folder(home, true)?;
    let path = dir.join(format!("{}{EXT}", copy.id()));
    match path.symlink_metadata() {
        Ok(_) => {
            let existing = Transcript::decode(&file(&path, true)?)?;
            ensure!(existing.same(copy), "archive conflict");
            return Ok(existing.stored());
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if dir.read_dir()?.take(FILES).count() >= FILES {
        bail!("archive limit")
    }
    client::create_private(&path, &copy.encode()?)?;
    Ok(copy.stored())
}

pub(super) fn export(path: &Path, copy: &Transcript) -> Result<()> {
    ensure!(path_ok(path), "expected a local .jsonl.gz path");
    client::create_private(path, &copy.encode()?)?;
    Ok(())
}
