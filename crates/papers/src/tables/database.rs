//! SQLite previews must not leave journals in a checkout.
use super::{Connection, PATIENCE, Table, Why, tables};
use crate::Stamp;
use rusqlite::OpenFlags;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn version(path: &Path) -> Result<Option<Stamp>, Why> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(Stamp::from(&meta))),
        Ok(_) => Err(Why::NotSuch),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn open(path: &Path, closed: bool) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if !closed {
        return Connection::open_with_flags(path, flags);
    }
    // A read-only connection can still create -wal and -shm beside a closed
    // file. With immutable=1 the caller must check for concurrent changes.
    // Encode the actual path. Replacing a non-UTF-8 byte could open
    // another database with a similar name.
    let mut name = "file:".to_owned();
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'/' | b':' | b'.' | b'-' | b'_' | b'~' => name.push(byte as char),
            c if c.is_ascii_alphanumeric() => name.push(c as char),
            c => {
                use std::fmt::Write as _;
                write!(name, "%{c:02x}").unwrap();
            }
        }
    }
    name.push_str("?immutable=1");
    Connection::open_with_flags(name, flags | OpenFlags::SQLITE_OPEN_URI)
}

fn read(mut base: Connection, till: Instant) -> rusqlite::Result<Vec<Table>> {
    base.progress_handler(10_000, Some(move || Instant::now() > till))?;
    // One snapshot for the list of names, their rows and the counts.
    let snapshot = base.transaction()?;
    tables(&snapshot)
}

pub fn base(path: &Path) -> Result<Vec<Table>, Why> {
    let path = path.canonicalize()?;
    let wal = beside(&path, "-wal");
    let shm = beside(&path, "-shm");
    let journal = beside(&path, "-journal");
    let till = Instant::now() + PATIENCE;
    for _ in 0..2 {
        let version_now = || Ok::<_, Why>((version(&path)?, version(&wal)?, version(&journal)?));
        let before = version_now()?;
        let active = before.2.is_some() || (before.1.is_some() && version(&shm)?.is_some());
        let result = if active {
            // A live writer may not have checkpointed the latest rows.
            open(&path, false).and_then(|db| read(db, till))
        } else if before.1.is_some() {
            // A copied database may have its WAL without the index. Let
            // SQLite rebuild that index only in a private temporary folder.
            #[cfg(unix)]
            let folder = {
                use std::os::unix::fs::PermissionsExt;
                tempfile::Builder::new()
                    .permissions(fs::Permissions::from_mode(0o700))
                    .tempdir()?
            };
            #[cfg(not(unix))]
            let folder = tempfile::tempdir()?;
            #[cfg(windows)]
            client::private::directory(folder.path())?;
            let copy = folder.path().join("view.db");
            // Only a database with an orphaned journal needs a local copy.
            // Never fill a disk just by clicking a row.
            let mut left = 64_u64 << 20;
            for (file, dest) in [(&path, copy.clone()), (&wal, beside(&copy, "-wal"))] {
                use std::io::Read as _;
                if file.metadata()?.len() > left {
                    return Err(Why::TooLarge);
                }
                if Instant::now() >= till {
                    return Err(Why::Long);
                }
                let mut from = fs::File::open(file)?.take(left + 1);
                let mut into = fs::File::create_new(dest)?;
                let n = std::io::copy(&mut from, &mut into)?;
                left = left.checked_sub(n).ok_or(Why::TooLarge)?;
            }
            open(&copy, false).and_then(|db| read(db, till))
        } else {
            open(&path, true).and_then(|db| read(db, till))
        };
        if !active && before != version_now()? {
            continue;
        }
        return match result {
            Err(_) => Err(Why::Damaged),
            Ok(tables) if tables.is_empty() => Err(Why::Empty),
            Ok(tables) => Ok(tables),
        };
    }
    Err(Why::Locked)
}
