//! Follows folders that somebody looks at, and tells when something changes in them.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

/// A burst, as of a build or a switch of the branch, is told of once.
const BURST: Duration = Duration::from_millis(120);
/// What is written all the time and read by nobody.
const NOISE: [&str; 7] = [
    "/node_modules/",
    "/target/",
    "/.next/",
    "/dist/",
    "/.venv/",
    "/__pycache__/",
    "/.claude/worktrees/",
];

#[derive(Default)]
pub struct Watches {
    /// By the client: which one it follows.
    follows: HashMap<u64, String>,
    live: HashMap<String, Subscription>,
}

impl Watches {
    /// `tell` is called on a thread of its own.
    pub fn follow(
        &mut self,
        client: u64,
        folder: Option<String>,
        tell: impl Fn(String) + Send + 'static,
    ) {
        match folder {
            Some(folder) => {
                // A failed registration can be tried again when the folder returns.
                if self
                    .live
                    .get(&folder)
                    .is_some_and(|s| s.worker.is_finished())
                {
                    self.live.remove(&folder);
                }
                self.live
                    .entry(folder.clone())
                    .or_insert_with_key(|path| subscribe(path.clone(), watch, tell));
                self.follows.insert(client, folder);
            }
            None => _ = self.follows.remove(&client),
        }
        let follows = &self.follows;
        self.live.retain(|f, _| follows.values().any(|o| o == f));
    }

    pub fn who(&self, folder: &str) -> Vec<u64> {
        let of = self.follows.iter().filter(|f| f.1 == folder);
        of.map(|f| *f.0).collect()
    }
}

/// Registering a recursive watcher can walk a large tree. Its creation and
/// destruction both belong off the engine thread. One pending wake-up suffices
/// even for a build that changes thousands of paths.
struct Subscription {
    stopped: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
    worker: thread::JoinHandle<()>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

fn subscribe<T>(
    folder: String,
    open: impl FnOnce(&str, mpsc::SyncSender<()>) -> Option<T> + Send + 'static,
    tell: impl Fn(String) + Send + 'static,
) -> Subscription {
    let (wake, moves) = mpsc::sync_channel(1);
    let stopped = Arc::new(AtomicBool::new(false));
    let end = stopped.clone();
    let moved = wake.clone();
    let worker = thread::spawn(move || {
        let over = || end.load(Ordering::Acquire);
        if over() {
            return;
        }
        let Some(_watcher) = open(&folder, moved) else {
            return;
        };
        // A read requested immediately after Follow could have finished before
        // registration. Refresh once to close that gap.
        if !over() {
            tell(folder.clone());
        }
        while !over() && moves.recv().is_ok() {
            if over() {
                break;
            }
            thread::sleep(BURST);
            let _ = moves.try_recv();
            if !over() {
                tell(folder.clone());
            }
        }
    });
    Subscription {
        stopped,
        wake,
        worker,
    }
}

fn allowed(path: &Path, home: Option<&Path>) -> bool {
    path.parent().is_some() && home.is_none_or(|h| !h.starts_with(path))
}

/// None: something always changes there, or it is not there.
fn watch(folder: &str, moved: mpsc::SyncSender<()>) -> Option<RecommendedWatcher> {
    let top = Path::new(folder).canonicalize().ok()?;
    let home = std::env::home_dir().and_then(|h| h.canonicalize().ok());
    if !allowed(&top, home.as_deref()) {
        return None;
    }
    let seen = top.clone();
    let asked = std::path::PathBuf::from(folder);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !event.kind.is_access()
            && event.paths.iter().any(|p| matters(&seen, p))
        {
            if event.paths.iter().any(|p| p.ends_with(".git")) {
                client::place::forget(&asked);
            }
            let _ = moved.try_send(());
        }
    })
    .ok()?;
    if let Err(e) = watcher.watch(&top, RecursiveMode::Recursive) {
        eprintln!("{folder}: {e}");
        return None;
    }
    // A worktree has its index and its HEAD in the repository.
    let git = top.join(".git");
    if git
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 8192)
        && let Ok(link) = std::fs::read_to_string(git)
        && let Some(own) = link.trim().strip_prefix("gitdir: ")
        && let Ok(admin) = top.join(own).canonicalize()
        && allowed(&admin, home.as_deref())
        && admin.join("HEAD").is_file()
    {
        let _ = watcher.watch(&admin, RecursiveMode::Recursive);
    }
    Some(watcher)
}

/// Of git's own files only those that say what is committed and staged.
fn matters(top: &Path, path: &Path) -> bool {
    // From the top down: a checkout may itself be in a folder of the noise.
    let inside = path.strip_prefix(top).unwrap_or(path);
    let inside = format!("/{}", inside.to_string_lossy());
    match inside.split_once("/.git/") {
        Some((_, git)) => {
            let name = git.rsplit('/').next();
            matches!(name, Some("index" | "HEAD")) && !git.starts_with("logs/")
                || git.starts_with("refs/")
        }
        None => !NOISE.iter().any(|n| inside.contains(n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_reported_once_and_the_next_one_gets_its_own_delay() {
        use std::time::Instant;
        let (give, opened) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let _subscription = subscribe(
            "shop".into(),
            move |_, moved| {
                give.send(moved).unwrap();
                Some(())
            },
            move |folder| {
                tell.send((folder, Instant::now())).unwrap();
            },
        );
        let limit = Duration::from_secs(4);
        let write = opened.recv_timeout(limit).unwrap();
        assert_eq!(told.recv_timeout(limit).unwrap().0, "shop");
        assert_eq!(BURST, Duration::from_millis(120));
        for _ in 0..2 {
            let start = Instant::now();
            write.send(()).unwrap();
            for _ in 0..128 {
                let _ = write.try_send(());
            }
            let (folder, at) = told.recv_timeout(limit).unwrap();
            assert_eq!(folder, "shop");
            assert!(at.duration_since(start) >= BURST);
        }
        assert!(matches!(
            told.recv_timeout(BURST * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn noise_is_not_heard_and_the_index_is() {
        let of = |p: &str| matters(Path::new("/w/shop"), Path::new(p));
        for path in [
            "/w/shop/src/a.rs",
            "/w/shop/.git/index",
            "/w/shop/.git/refs/heads/main",
            "/w/main/.git/worktrees/shop/HEAD",
        ] {
            assert!(of(path), "{path}");
        }
        for path in [
            "/w/shop/.git/objects/ab/cd",
            "/w/shop/.git/logs/HEAD",
            "/w/shop/.git/index.lock",
            "/w/shop/node_modules/x/y.js",
            "/w/shop/target/debug/a",
        ] {
            assert!(!of(path), "{path}");
        }
        let tree = "/w/shop/.claude/worktrees/fix";
        let file = format!("{tree}/a.rs");
        assert!(matters(Path::new(tree), Path::new(&file)));
    }

    #[test]
    fn cancelling_a_slow_registration_does_not_wait_or_publish() {
        let (entered, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (told, heard) = mpsc::channel();
        let slow = subscribe(
            "shop".into(),
            move |_, _| {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(10)).ok()
            },
            move |f| {
                let _ = told.send(f);
            },
        );
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        let (ready, messages) = mpsc::channel();
        let fast = subscribe(
            "site".into(),
            |_, _| Some(()),
            move |f| {
                let _ = ready.send(f);
            },
        );
        assert_eq!(
            messages.recv_timeout(Duration::from_secs(5)).unwrap(),
            "site"
        );
        for _ in 0..10000 {
            let _ = fast.wake.try_send(());
        }
        assert_eq!(
            messages.recv_timeout(Duration::from_secs(5)).unwrap(),
            "site"
        );
        drop(fast);
        drop(slow);
        release.send(()).unwrap();
        assert_eq!(
            heard.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_folder_is_followed_while_somebody_looks() {
        let root = std::env::temp_dir().join(format!("hn-watch-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let folder = root.to_string_lossy().into_owned();
        let (told, tells) = mpsc::channel();
        let mut watches = Watches::default();
        watches.follow(1, Some(folder.clone()), move |f| _ = told.send(f));
        assert_eq!(watches.who(&folder), [1]);
        assert_eq!(tells.recv_timeout(Duration::from_secs(10)).unwrap(), folder);
        watches.follow(2, Some(folder.clone()), |_| {
            panic!("duplicate subscription")
        });
        assert_eq!(watches.live.len(), 1);
        assert_eq!(watches.who(&folder).len(), 2);
        watches.follow(1, None, |_| {});
        assert_eq!(watches.who(&folder), [2]);
        // The system may begin a moment after it was asked to.
        let till = std::time::Instant::now() + Duration::from_secs(10);
        let heard = loop {
            std::fs::write(root.join("sub/a.txt"), "x").unwrap();
            if let Ok(folder) = tells.recv_timeout(Duration::from_millis(500)) {
                break Some(folder);
            }
            if std::time::Instant::now() > till {
                break None;
            }
        };
        assert_eq!(heard.as_ref(), Some(&folder));
        watches.follow(2, None, |_| {});
        assert!(watches.live.is_empty());
        // Of the whole disk and of the home folder nobody would hear the end.
        let home = std::env::home_dir().unwrap();
        for folder in ["/", home.to_str().unwrap()] {
            assert!(watch(folder, mpsc::sync_channel(1).0).is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
