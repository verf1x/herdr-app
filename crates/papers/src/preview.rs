//! Windows share three slots for preview work. A queued window yields its
//! executor thread. Only the dedicated PDF raster workers wait synchronously.

use async_lock::{Semaphore, SemaphoreGuard};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};

const SLOTS: usize = 3;

/// One queue per application, including all of its windows.
#[derive(Clone)]
pub struct Slots(Arc<Queue>);

struct Queue {
    room: Semaphore,
    temporary: OnceLock<tempfile::TempDir>,
}

impl Default for Slots {
    fn default() -> Self {
        Self(Arc::new(Queue {
            room: Semaphore::new(SLOTS),
            temporary: OnceLock::new(),
        }))
    }
}

impl Slots {
    pub async fn preparing(&self) -> SemaphoreGuard<'_> {
        self.0.room.acquire().await
    }

    pub(crate) fn raster(&self) -> SemaphoreGuard<'_> {
        self.0.room.acquire_blocking()
    }

    /// The in-memory app of a test or benchmark has no profile directory.
    /// Keep its files private until the last worker and window are gone.
    pub fn temporary(&self) -> &Path {
        self.0
            .temporary
            .get_or_init(|| tempfile::tempdir().expect("a temporary folder for test previews"))
            .path()
    }
}

type Writer = Mutex<()>;

/// Results for different files can be made in parallel. A second window
/// requesting the same output waits for a complete file or retries a failure.
fn writer(path: &Path) -> Arc<Writer> {
    static WRITERS: LazyLock<Mutex<HashMap<PathBuf, Weak<Writer>>>> = LazyLock::new(Mutex::default);
    let mut all = WRITERS.lock().unwrap();
    if let Some(lock) = all.get(path).and_then(Weak::upgrade) {
        return lock;
    }
    all.retain(|_, slot| slot.strong_count() > 0);
    let lock = Arc::<Writer>::default();
    all.insert(path.to_owned(), Arc::downgrade(&lock));
    lock
}

/// Only one producer per output in this process, even on a cache miss.
pub(crate) fn producing<T>(path: &Path, make: impl FnOnce() -> T) -> T {
    let slot = writer(path);
    let _hold = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    make()
}

pub(crate) fn made(
    to: PathBuf,
    write: impl FnOnce(&Path) -> Result<(), crate::Why>,
) -> Result<PathBuf, crate::Why> {
    if to.is_file() {
        return Ok(to);
    }
    producing(&to, || {
        if !to.is_file() {
            publish(&to, write)?;
        }
        Ok(to.clone())
    })
}

pub(crate) fn publish(
    to: &Path,
    write: impl FnOnce(&Path) -> Result<(), crate::Why>,
) -> Result<(), crate::Why> {
    // A converter may infer the output type or choose the name independently.
    // Keep that name inside a fresh directory, even across separate processes.
    let folder = to.parent().ok_or(crate::Why::Gone)?;
    std::fs::create_dir_all(folder)?;
    let temp = tempfile::Builder::new()
        .prefix(".preview-")
        .tempdir_in(folder)?;
    let part = temp.path().join(to.file_name().ok_or(crate::Why::Gone)?);
    write(&part)?;
    if !part.symlink_metadata()?.is_file() {
        return Err(crate::Why::Damaged);
    }
    match std::fs::rename(&part, to) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && to.is_file() => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Waker};

    #[test]
    fn in_memory_windows_leave_no_shared_cache_behind() {
        let own = Slots::default();
        let other = Slots::default();
        let worker = own.clone();
        let dir = worker.temporary().to_owned();
        assert_ne!(other.temporary(), dir);
        assert_eq!(own.temporary(), dir);
        drop(own);
        assert!(dir.is_dir());
        drop(worker);
        assert!(!dir.exists());
    }

    #[test]
    fn no_fourth_preview_can_enter_and_cancelled_waiters_leave_the_line() {
        let slots = Slots::default();
        let free = &slots.0.room;
        let mut cx = Context::from_waker(Waker::noop());
        let a = free.try_acquire().unwrap();
        let _b = free.try_acquire().unwrap();
        let _c = free.try_acquire().unwrap();
        {
            let mut first = std::pin::pin!(free.acquire());
            assert!(first.as_mut().poll(&mut cx).is_pending());
        }
        let mut second = std::pin::pin!(free.acquire());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        drop(a);
        assert!(second.as_mut().poll(&mut cx).is_ready());
    }
}
