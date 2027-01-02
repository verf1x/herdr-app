//! Git reports no line counts for untracked files. Share the work between
//! windows, including while a worker is still reading a particular version.

use std::collections::HashMap;
use std::fs::{Metadata, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

const LIMIT: u64 = 512 << 10;
const KEEP: usize = 20_000;

type Slot = Arc<OnceLock<Option<u32>>>;

#[derive(Default)]
struct Counts(Mutex<HashMap<PathBuf, (String, Slot)>>);

static KNOWN: LazyLock<Counts> = LazyLock::new(Counts::default);

/// An editor can replace a file and restore its modification date. Include
/// the identity and status change time wherever the platform exposes them.
pub(super) fn version(m: &Metadata) -> String {
    let time = m
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let key = format!("{:x}-{:x}", time.unwrap_or_default().as_nanos(), m.len());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{key}-{:x}-{:x}-{:x}-{:x}",
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec()
        )
    }
    #[cfg(not(unix))]
    key
}

pub(super) fn lines(path: &Path, m: &Metadata, key: &str) -> u32 {
    // The added Git blob of a symlink is the link text itself.
    if m.is_symlink() {
        return std::fs::read_link(path).map_or(0, |link| {
            link.as_os_str()
                .as_encoded_bytes()
                .split_inclusive(|c| *c == b'\n')
                .count() as u32
        });
    }
    if !m.is_file() || m.len() >= LIMIT {
        return 0;
    }
    KNOWN.get(path, key, || read(path, key))
}

impl Counts {
    fn get(&self, path: &Path, key: &str, count: impl FnOnce() -> Option<u32>) -> u32 {
        let slot = {
            let mut all = self.0.lock().unwrap();
            let known = all
                .get(path)
                .filter(|(at, slot)| at == key && !matches!(slot.get(), Some(None)));
            if let Some((_, slot)) = known {
                slot.clone()
            } else {
                if all.len() >= KEEP {
                    all.extract_if(|_, (_, slot)| slot.get().is_some())
                        .take(KEEP / 8)
                        .for_each(drop);
                }
                let slot = Slot::default();
                all.insert(path.to_owned(), (key.to_owned(), slot.clone()));
                slot
            }
        };
        slot.get_or_init(count).unwrap_or_default()
    }
}

fn read(path: &Path, key: &str) -> Option<u32> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file() || version(&m) != key {
        return None;
    }
    let mut bytes = Vec::with_capacity(m.len() as usize);
    (&file).take(LIMIT).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != m.len() || version(&file.metadata().ok()?) != key {
        return None;
    }
    Some(if bytes.contains(&0) {
        0
    } else {
        bytes.split_inclusive(|c| *c == b'\n').count() as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn concurrent_readers_count_once_per_version_and_retry_an_unfinished_read() {
        let counts = Counts::default();
        let file = Path::new("shop");
        let starts = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    assert_eq!(
                        counts.get(file, "v1", || {
                            starts.fetch_add(1, Ordering::SeqCst);
                            Some(5)
                        }),
                        5
                    );
                });
            }
        });
        assert_eq!(starts.into_inner(), 1);
        assert_eq!(counts.get(file, "v2", || None), 0);
        assert_eq!(counts.get(file, "v2", || Some(3)), 3);
        assert_eq!(counts.get(file, "v2", || panic!("same version")), 3);
        assert_eq!(counts.get(file, "v3", || Some(0)), 0);
        assert_eq!(counts.get(file, "v3", || panic!("empty file")), 0);
    }
}
