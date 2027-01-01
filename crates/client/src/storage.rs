//! Publish complete files inside a private profile. SQLite handles the journal.
use std::io::{self, Write};
use std::path::Path;
use tempfile::NamedTempFile;

fn staged(path: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(not(windows))]
    let mut file = NamedTempFile::new_in(dir)?;
    #[cfg(windows)]
    let mut file = crate::private::staged(dir)?;
    file.write_all(bytes)?;
    Ok(file)
}

/// A reader can see either complete version, even with concurrent writers.
pub fn replace_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    crate::private::replace(staged(path, bytes)?, path)?;
    #[cfg(not(windows))]
    staged(path, bytes)?.persist(path)?;
    Ok(())
}

/// Attachments and imports must never replace a file with the same name.
pub fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    staged(path, bytes)?.persist_noclobber(path)?;
    Ok(())
}

/// Prepare the bytes away from the UI thread. A caller can recheck the
/// destination immediately before publishing, or drop the staged file.
pub fn prepare_private(
    path: &Path,
    bytes: &[u8],
) -> io::Result<impl FnOnce() -> io::Result<()> + Send + use<>> {
    let file = staged(path, bytes)?;
    file.as_file().sync_all()?;
    let path = path.to_owned();
    Ok(move || {
        file.persist_noclobber(path)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_reader_keeps_the_previous_version_while_new_opens_see_the_next() -> io::Result<()> {
        use std::io::Read;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("чаты магазина.json");
        create_private(&path, b"before")?;
        let mut reader = fs::File::open(&path)?;
        replace_private(&path, b"after")?;
        assert_eq!(fs::read(&path)?, b"after");
        let mut previous = Vec::new();
        reader.read_to_end(&mut previous)?;
        assert_eq!(previous, b"before");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn concurrent_replacements_are_whole_and_private() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("past.json");
        create_private(&path, b"first")?;
        assert!(create_private(&path, b"second").is_err());
        assert_eq!(fs::read(&path)?, b"first");
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for n in 1..=4 {
                let (path, start) = (&path, &start);
                scope.spawn(move || {
                    let data = vec![n; 65536];
                    start.wait();
                    for _ in 0..8 {
                        replace_private(path, &data).unwrap();
                        let seen = fs::read(path).unwrap();
                        assert_eq!(seen.len(), 65536);
                        assert!(seen.iter().all(|b| *b == seen[0]));
                    }
                });
            }
        });
        #[cfg(unix)]
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        #[cfg(windows)]
        crate::private::open_read(&path)?;
        assert!(replace_private(&path, b"latest").is_ok());
        let target = dir.path().join("folder");
        fs::create_dir(&target)?;
        assert!(replace_private(&target, b"cannot publish").is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn a_redirected_lock_cannot_truncate_another_file() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = crate::Home::at(dir.path().join("engine"))?;
        let target = dir.path().join("shop");
        fs::write(&target, "keep")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, home.lock())?;
        #[cfg(windows)]
        fs::hard_link(&target, home.lock())?;
        assert!(home.open_lock().is_err());
        assert_eq!(fs::read(&target)?, b"keep");
        Ok(())
    }
}
