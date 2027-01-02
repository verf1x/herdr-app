//! Where a folder belongs: its repository and the branch it is on.

mod move_new;
pub use move_new::move_new_at;
pub mod worktree;

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A long history can contain many threads in one checkout. Share the walk
/// across callers. An unwatched checkout may move, so refresh it eventually.
const FRESH: Duration = Duration::from_secs(60);
const KEPT: usize = 4096;
const MAX_HINT: u64 = 8192;

#[derive(Clone, Debug)]
pub struct Place {
    pub project: String,
    pub checkout: String,
    git: Option<PathBuf>,
}

impl Place {
    /// Detached worktrees have a repository even when they have no branch.
    pub fn in_repository(&self) -> bool {
        self.git.is_some()
    }

    fn outside(folder: &str) -> Self {
        // A removed worktree of Claude Code still names its repository.
        let main = folder.split_once("/.claude/worktrees/");
        Self {
            project: main.map_or(folder, |x| x.0).to_owned(),
            checkout: folder.to_owned(),
            git: None,
        }
    }

    /// HEAD changes independently of the checkout and belongs to that
    /// particular worktree. A detached HEAD has no branch.
    pub fn branch(&self) -> Option<String> {
        let head = hint(&self.git.as_ref()?.join("HEAD")).ok()?;
        Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned())
    }
}

type Slot = Arc<OnceLock<Option<(Instant, Place)>>>;

#[derive(Default)]
struct Places(Mutex<HashMap<String, Slot>>);

static PLACES: LazyLock<Places> = LazyLock::new(Places::default);

impl Places {
    fn get(&self, folder: &str, scan: impl FnOnce() -> Option<Place>) -> Place {
        let slot = {
            let mut all = self.0.lock().unwrap();
            let fresh = |slot: &&Slot| {
                slot.get().is_none_or(|result| {
                    result.as_ref().is_some_and(|(at, _)| at.elapsed() < FRESH)
                })
            };
            if let Some(slot) = all.get(folder).filter(fresh) {
                slot.clone()
            } else {
                if all.len() >= KEPT {
                    // Only compete with completed walks, never an active one.
                    all.extract_if(|_, slot| slot.get().is_some())
                        .take(KEPT / 8)
                        .for_each(drop);
                }
                let slot = Slot::default();
                all.insert(folder.to_owned(), slot.clone());
                slot
            }
        };
        let found = slot.get_or_init(|| scan().map(|place| (Instant::now(), place)));
        found
            .as_ref()
            .map_or_else(|| Place::outside(folder), |(_, place)| place.clone())
    }

    fn forget(&self, root: &Path) {
        self.0
            .lock()
            .unwrap()
            .retain(|dir, _| !Path::new(dir).starts_with(root));
    }
}

/// A watcher saw a repository appear, change its pointer or go away.
pub fn forget(root: &Path) {
    PLACES.forget(root);
}

/// Project keys use the same separators in the window, history and CLI.
/// Windows canonicalization adds a local-device prefix that Git does not use.
pub fn wire(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return format!("//{}", unc.replace('\\', "/"));
        }
        let disk = path
            .strip_prefix(r"\\?\")
            .filter(|p| p.as_bytes().get(1) == Some(&b':'));
        disk.unwrap_or(&path).replace('\\', "/")
    }
    #[cfg(unix)]
    path.into_owned()
}

pub fn locate(folder: &str) -> Place {
    #[cfg(windows)]
    let folder = wire(Path::new(folder));
    #[cfg(windows)]
    let folder = folder.as_str();
    if folder.is_empty() {
        return Place::outside(folder);
    }
    PLACES.get(folder, || {
        let home = std::env::home_dir().unwrap_or_default();
        walk(folder, &home)
    })
}

pub fn project(folder: &str) -> String {
    locate(folder).project
}

pub fn checkout(folder: &str) -> String {
    locate(folder).checkout
}

pub fn branch(folder: &str) -> Option<String> {
    locate(folder).branch()
}

/// A repository pointer and a HEAD are small regular files. Do not follow
/// a pipe or read an arbitrary file into memory while restoring the sidebar.
fn hint(path: &Path) -> io::Result<String> {
    let about = fs::metadata(path)?;
    if !about.is_file() || about.len() > MAX_HINT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.take(MAX_HINT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_HINT || text.contains('\0') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

/// Relative gitdir paths start at the checkout containing the pointer.
/// Keep the spelling used by the project, even through a directory alias.
fn relative(folder: &Path, link: &str) -> PathBuf {
    let mut at = PathBuf::new();
    for component in folder.join(link).components() {
        match component {
            Component::ParentDir => {
                at.pop();
            }
            other => at.push(other),
        }
    }
    at
}

fn worktree_project(git: &Path) -> Option<&Path> {
    let trees = git.parent()?;
    let admin = trees.parent()?;
    (trees.ends_with("worktrees") && admin.ends_with(".git")).then(|| admin.parent())?
}

/// A submodule has its own checkout but still groups under its parent.
/// A malformed pointer or an unreadable directory is tried again next time.
fn walk(folder: &str, home: &Path) -> Option<Place> {
    let mut place = Place::outside(folder);
    for at in above(folder, home) {
        let dot = at.join(".git");
        let meta = match fs::metadata(&dot) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let git = if meta.is_dir() {
            dot
        } else {
            let text = hint(&dot).ok()?;
            let link = text.strip_prefix("gitdir:")?.trim();
            if link.is_empty() {
                return None;
            }
            relative(at, link)
        };
        if place.git.is_none() {
            place.checkout = wire(at);
            place.git = Some(git.clone());
        }
        let main = if meta.is_dir() {
            Some(at)
        } else {
            worktree_project(&git)
        };
        if let Some(main) = main {
            place.project = wire(main);
            return Some(place);
        }
    }
    Path::new(folder).is_dir().then_some(place)
}

fn above<'a>(folder: &'a str, home: &'a Path) -> impl Iterator<Item = &'a Path> {
    let top = move |p: &&Path| *p != home && p.parent().is_some();
    let itself = Path::new(folder);
    itself
        .ancestors()
        .enumerate()
        .take_while(move |(n, p)| *n == 0 || top(p))
        .map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn native_and_verbatim_paths_have_one_project_key() {
        assert_eq!(wire(Path::new(r"\\?\D:\мой shop\src")), "D:/мой shop/src");
        assert_eq!(
            wire(Path::new(r"\\?\UNC\server\share\site")),
            "//server/share/site"
        );
        assert_eq!(
            wire(Path::new(r"\\wsl.localhost\Linux\home/site")),
            "//wsl.localhost/Linux/home/site"
        );
        let p = relative(Path::new(r"D:\shop\src"), r"..\..\..\site");
        assert_eq!(wire(&p), "D:/site");
        assert_eq!(project(r"Z:\gone\site\.claude\worktrees\x"), "Z:/gone/site");
    }

    fn project_under(folder: &str, home: &Path) -> String {
        walk(folder, home)
            .unwrap_or_else(|| Place::outside(folder))
            .project
    }

    #[test]
    fn simultaneous_questions_share_one_walk_and_do_not_block_other_projects() {
        use std::{sync::mpsc::channel, thread};
        let places = Places::default();
        let (enter, entered) = channel();
        let (go, wait) = channel();
        let (tell, answer) = channel();
        thread::scope(|s| {
            let places = &places;
            let first = s.spawn(move || {
                places.get("shop/src", || {
                    enter.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(8)).unwrap();
                    Some(Place::outside("shop"))
                })
            });
            entered.recv_timeout(Duration::from_secs(3)).unwrap();
            let another = s.spawn(move || places.get("shop/src", || panic!("duplicate walk")));
            s.spawn(move || {
                tell.send(places.get("site/src", || Some(Place::outside("site"))))
                    .unwrap();
            });
            let site = answer.recv_timeout(Duration::from_secs(2));
            go.send(()).unwrap();
            assert_eq!(site.unwrap().project, "site");
            assert_eq!(first.join().unwrap().checkout, "shop");
            assert_eq!(another.join().unwrap().project, "shop");
        });
        places.forget(Path::new("shop"));
        assert_eq!(
            places.get("site/src", || panic!("forgot site")).project,
            "site"
        );
        assert_eq!(places.get("shop/src", || None).checkout, "shop/src");
        assert_eq!(
            places
                .get("shop/src", || Some(Place::outside("new")))
                .checkout,
            "new"
        );
    }

    #[test]
    fn a_bad_pointer_is_retried_and_a_new_checkout_replaces_the_old_answer() {
        let home = tempfile::tempdir().unwrap();
        let checkout = home.path().join("shop");
        let entry = checkout.join(".git");
        let src = checkout.join("src");
        let folder = wire(&src);
        let folder = folder.as_str();
        fs::create_dir_all(&src).unwrap();
        fs::write(&entry, vec![b'x'; MAX_HINT as usize + 1]).unwrap();
        assert_eq!(project(folder), folder);
        fs::write(&entry, "gitdir:").unwrap();
        assert_eq!(super::checkout(folder), folder);
        fs::remove_file(&entry).unwrap();
        fs::create_dir(&entry).unwrap();
        assert_eq!(project(folder), wire(&checkout));
        fs::create_dir(src.join(".git")).unwrap();
        forget(&src);
        assert_eq!(project(folder), folder);
    }

    #[test]
    fn a_submodule_keeps_its_own_head_under_the_parent_project() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("shop");
        let git = root.join(".git/modules/cart");
        let sub = root.join("cart");
        fs::create_dir_all(&git).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/cart").unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        fs::write(sub.join(".git"), "gitdir: ../.git/modules/cart").unwrap();
        let here = locate(sub.to_str().unwrap());
        assert_eq!(here.checkout, wire(&sub));
        assert_eq!(here.project, wire(&root));
        assert_eq!(here.branch().as_deref(), Some("cart"));
        fs::write(git.join("HEAD"), "1337").unwrap();
        assert_eq!(here.branch(), None);
    }

    #[test]
    fn relative_worktree_links_share_the_project_and_follow_a_changing_branch() {
        let home = tempfile::tempdir().unwrap();
        let top = home.path().join("shop");
        let own = top.join(".git/worktrees/fix");
        let other = home.path().join("fix");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(other.join("src")).unwrap();
        let folder = other.join("src").to_string_lossy().into_owned();
        std::fs::write(other.join(".git"), "gitdir: ../shop/.git/worktrees/fix\n").unwrap();
        let head = own.join("HEAD");
        std::fs::write(&head, "ref: refs/heads/v1\n").unwrap();
        assert_eq!(project(&folder), wire(&top));
        assert_eq!(checkout(&folder), wire(&other));
        assert_eq!(branch(&folder).as_deref(), Some("v1"));
        std::fs::write(&head, "ref: refs/heads/v2\n").unwrap();
        assert_eq!(branch(&folder).as_deref(), Some("v2"));
    }

    #[test]
    fn a_worktree_belongs_to_its_repository_and_has_a_branch_of_its_own() {
        let root = std::env::temp_dir().join(format!("hn-place-{}", std::process::id()));
        let own = root.join("shop/.git/worktrees/fix");
        for folder in [&own, &root.join("shop/src"), &root.join("wt/src")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("shop/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(own.join("HEAD"), "ref: refs/heads/team/fix\n").unwrap();
        let link = format!("gitdir: {}\n", own.display());
        std::fs::write(root.join("wt/.git"), link).unwrap();
        let at = |p: &str| wire(&root.join(p));
        let project = |p: &str| project_under(&at(p), Path::new("/home/me"));
        assert_eq!(
            [project("shop/src"), project("wt/src")],
            [at("shop"), at("shop")]
        );
        assert_eq!(project("notes"), at("notes"));
        assert_eq!(
            project_under("/gone/site/.claude/worktrees/x", Path::new("/")),
            "/gone/site"
        );
        // The home folder is no project of what is in it.
        std::fs::create_dir_all(root.join("home/.git")).unwrap();
        std::fs::create_dir_all(root.join("home/a")).unwrap();
        assert_eq!(
            project_under(&at("home/a"), &root.join("home")),
            at("home/a")
        );
        assert_eq!(project_under(&at("home"), &root.join("home")), at("home"));
        assert_eq!(branch(&at("shop/src")).as_deref(), Some("main"));
        assert_eq!(branch(&at("wt/src")).as_deref(), Some("team/fix"));
        assert_eq!(branch(&at("notes")), None);
        assert_eq!(checkout(&at("shop/src")), at("shop"));
        assert_eq!(checkout(&at("wt/src")), at("wt"));
        assert_eq!(checkout(&at("notes")), at("notes"));
        std::fs::write(root.join("shop/.git/HEAD"), "1f2e3d\n").unwrap();
        assert_eq!(branch(&at("shop")), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
