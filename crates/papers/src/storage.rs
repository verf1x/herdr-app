//! On-demand sizes of files belonging to the native profile. The only deletion
//! plan is made inside the generated preview cache, never from a caller's path.
use cap_std::fs::{Dir, Metadata, MetadataExt};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const LIMIT: usize = 4096;
const DAY: Duration = Duration::from_secs(86_400);

/// Logical bytes. A busy or very large folder can give a lower bound.
#[derive(Default)]
pub struct Sizes {
    pub journal: u64,
    pub turns: u64,
    pub attachments: u64,
    pub previews: u64,
    pub partial: bool,
    old: Vec<Version>,
    home: Option<PathBuf>,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    creation: u64,
}

impl Stamp {
    fn new(info: &Metadata) -> io::Result<Self> {
        #[cfg(windows)]
        if info.file_attributes() & 0x400 != 0 {
            // FILE_ATTRIBUTE_REPARSE_POINT
            return Err(ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        if info.is_file() && info.nlink() != 1 {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Self {
            size: info.len(),
            modified: info.modified()?.into_std(),
            #[cfg(unix)]
            identity: (info.dev(), info.ino()),
            #[cfg(windows)]
            creation: info.creation_time(),
        })
    }

    fn old(&self, minimum: Duration) -> bool {
        self.modified.elapsed().is_ok_and(|age| age >= minimum)
    }
}

/// Check the name without following links and compare it to the handle we
/// actually obtained. All subsequent operations are relative to that handle.
fn subdir(parent: &Dir, name: &str) -> io::Result<(Dir, Stamp)> {
    let info = parent.symlink_metadata(name)?;
    if !info.is_dir() {
        return Err(ErrorKind::InvalidData.into());
    }
    let before = Stamp::new(&info)?;
    let dir = parent.open_dir(name)?;
    if Stamp::new(&dir.dir_metadata()?)? != before {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok((dir, before))
}

fn file(parent: &Dir, name: &str) -> io::Result<Stamp> {
    let info = parent.symlink_metadata(name)?;
    if !info.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    Stamp::new(&info)
}

struct Version {
    name: String,
    stamp: Stamp,
    files: Vec<(String, Stamp)>,
    playback: Option<Box<Version>>,
}

impl Version {
    fn scan(
        parent: &Dir,
        name: String,
        budget: &mut Budget,
        total: &mut u64,
    ) -> io::Result<Option<Self>> {
        let (dir, stamp) = subdir(parent, &name)?;
        let mut can_remove = stamp.old(budget.minimum);
        let mut files = Vec::new();
        let mut playback = None;
        let earlier = std::mem::take(&mut budget.partial);
        budget.entries(&dir, |budget, entry| {
            // Only descend into one named subdirectory. A converter's
            // temporary directory protects the entire version.
            if name != "playback" && entry == "playback" {
                playback = Self::scan(&dir, entry, budget, total)?.map(Box::new);
                can_remove &= playback.is_some();
                return Ok(());
            }
            let item = file(&dir, &entry)?;
            *total = total.saturating_add(item.size);
            let known = if name == "playback" {
                matches!(
                    entry.as_str(),
                    "preview.mp4" | "preview.webm" | "player.html"
                )
            } else {
                derived(&entry)
            };
            can_remove &= item.old(budget.minimum) && known;
            if can_remove {
                files.push((entry, item));
            }
            Ok(())
        });
        can_remove &= !budget.partial;
        budget.partial |= earlier;
        Ok(can_remove.then_some(Self {
            name,
            stamp,
            files,
            playback,
        }))
    }

    fn bytes(&self) -> u64 {
        let media = self.playback.as_ref().map_or(0, |p| p.bytes());
        self.files
            .iter()
            .fold(media, |sum, (_, f)| sum.saturating_add(f.size))
    }

    fn remove(self, view: &Dir) -> io::Result<()> {
        let (dir, stamp) = subdir(view, &self.name)?;
        if stamp != self.stamp || !stamp.old(DAY) {
            return Err(ErrorKind::InvalidData.into());
        }
        // A page or image could have been replaced without touching the
        // directory timestamp. Check all of them before deleting the first.
        for (name, old) in &self.files {
            if file(&dir, name)? != *old {
                return Err(ErrorKind::InvalidData.into());
            }
        }
        if Stamp::new(&dir.dir_metadata()?)? != stamp {
            return Err(ErrorKind::InvalidData.into());
        }
        if let Some(playback) = self.playback {
            playback.remove(&dir)?;
        }
        for (name, old) in self.files {
            if file(&dir, &name)? != old {
                return Err(ErrorKind::InvalidData.into());
            }
            dir.remove_file(name)?;
        }
        // Only remove an empty directory. Never recurse into another entry.
        drop(dir);
        view.remove_dir(self.name)
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

fn derived(name: &str) -> bool {
    if matches!(
        name,
        "as.docx" | "as.png" | "quick.png" | "page-2.md" | "film.png" | "sheet.png" | "player.html"
    ) {
        return true;
    }
    if let Some(page) = name
        .strip_prefix("page-")
        .and_then(|s| s.strip_suffix(".bgra.z"))
    {
        return page
            .split_once('-')
            .is_some_and(|(a, b)| digits(a) && digits(b));
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    (matches!(ext, "png" | "jpg" | "jpeg" | "svg" | "webp" | "gif")
        && (digits(stem) || stem.starts_with("word-media-") || stem.starts_with("ppt-media-")))
        || (ext == "png"
            && stem.strip_prefix("specimen-").is_some_and(|s| {
                matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit())
            }))
}

struct Budget {
    minimum: Duration,
    left: usize,
    until: Instant,
    partial: bool,
}

impl Budget {
    fn entries(&mut self, dir: &Dir, mut visit: impl FnMut(&mut Self, String) -> io::Result<()>) {
        let Ok(all) = dir.entries() else {
            self.partial = true;
            return;
        };
        for entry in all {
            if self.left == 0 || Instant::now() >= self.until {
                self.partial = true;
                break;
            }
            self.left -= 1;
            if entry
                .ok()
                .and_then(|e| e.file_name().into_string().ok())
                .is_none_or(|name| visit(self, name).is_err())
            {
                self.partial = true;
            }
        }
    }

    fn folder(&mut self, parent: &Dir, name: &str) -> Option<Dir> {
        match subdir(parent, name) {
            Ok((dir, _)) => Some(dir),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(_) => {
                self.partial = true;
                None
            }
        }
    }
}

/// The weekly sweep uses the same checks as a manual cleanup, including
/// the age of individual files inside an older version directory.
pub(crate) fn expire(all: &Path) -> io::Result<()> {
    if !all.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let dir = Dir::open_ambient_dir(all, cap_std::ambient_authority())?;
    let mut budget = Budget {
        minimum: DAY * 7,
        left: LIMIT,
        until: Instant::now() + Duration::from_millis(100),
        partial: false,
    };
    budget.entries(&dir, |budget, name| {
        if version_name(&name) {
            let meta = dir.symlink_metadata(&name)?;
            if meta.is_dir()
                && Stamp::new(&meta)?.old(budget.minimum)
                && let Some(expired) = Version::scan(&dir, name, budget, &mut 0)?
            {
                expired.remove(&dir)?;
            }
        }
        Ok(())
    });
    Ok(())
}

fn version_name(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Sizes {
    pub fn measure(home: &Path) -> io::Result<Self> {
        Self::scan(home, LIMIT)
    }

    fn scan(home: &Path, limit: usize) -> io::Result<Self> {
        if !home.is_absolute() || !home.symlink_metadata()?.is_dir() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let root = Dir::open_ambient_dir(home, cap_std::ambient_authority())?;
        let mut budget = Budget {
            minimum: DAY,
            left: limit,
            until: Instant::now() + Duration::from_millis(250),
            partial: false,
        };
        let mut sizes = Self::default();
        for name in [
            "journal.db",
            "journal.db-shm",
            "journal.db-wal",
            "journal.db-journal",
        ] {
            match file(&root, name) {
                Ok(stamp) => sizes.journal = sizes.journal.saturating_add(stamp.size),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(_) => budget.partial = true,
            }
        }
        // These are estimates only. Never open SQLite, inspect conversations
        // or keep a handle to any material needed to undo a turn.
        for name in ["turns", "pasted", "pictures"] {
            let Some(dir) = budget.folder(&root, name) else {
                continue;
            };
            let bytes = if name == "turns" {
                &mut sizes.turns
            } else {
                &mut sizes.attachments
            };
            budget.entries(&dir, |_, entry| {
                *bytes = bytes.saturating_add(file(&dir, &entry)?.size);
                Ok(())
            });
        }
        if let Some(view) = budget.folder(&root, "view") {
            budget.entries(&view, |budget, name| {
                if !version_name(&name) {
                    return Ok(());
                }
                if let Some(old) = Version::scan(&view, name, budget, &mut sizes.previews)? {
                    sizes.old.push(old);
                }
                Ok(())
            });
            if !sizes.old.is_empty() {
                sizes.home = Some(home.to_owned());
            }
        }
        sizes.partial = budget.partial;
        Ok(sizes)
    }

    pub fn unused(&self) -> u64 {
        self.old
            .iter()
            .fold(0u64, |sum, v| sum.saturating_add(v.bytes()))
    }

    /// Consumes the exact estimate shown in the confirmation. Anything that
    /// changed since then must wait for another explicit request.
    pub fn clear_previews(self) -> io::Result<()> {
        if let Some(home) = self.home {
            if !home.symlink_metadata()?.is_dir() {
                return Err(ErrorKind::InvalidInput.into());
            }
            let root = Dir::open_ambient_dir(home, cap_std::ambient_authority())?;
            let (view, _) = subdir(&root, "view")?;
            for old in self.old {
                old.remove(&view)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn age(path: &Path) {
        backdate(path, 2);
    }

    fn backdate(path: &Path, days: u32) {
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.access_mode(0x100).custom_flags(0x02000000);
        }
        options
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - DAY * days)
            .unwrap();
    }

    fn preview(root: &Path, id: u64, old: bool) -> PathBuf {
        let dir = root.join(format!("view/{id:016x}"));
        fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page-1-128.bgra.z");
        fs::write(&page, b"page").unwrap();
        if old {
            age(&page);
            age(&dir);
        }
        page
    }

    #[test]
    fn weekly_expiry_preserves_unknown_files_and_fresh_pages_in_old_folders() {
        let home = tempfile::tempdir().unwrap();
        let view = home.path().join("view");
        let page = preview(home.path(), 1, false);
        let fresh = preview(home.path(), 2, true);
        let old = preview(home.path(), 3, false);
        let draft = page.with_file_name("draft.txt");
        std::fs::write(&draft, b"notes").unwrap();
        for path in [&draft, &page, &old] {
            backdate(path, 8);
        }
        for path in [&page, &fresh, &old] {
            backdate(path.parent().unwrap(), 8);
        }
        expire(&view).unwrap();
        assert_eq!(std::fs::read(draft).unwrap(), b"notes");
        assert!(page.exists() && fresh.exists());
        assert!(!old.parent().unwrap().exists());
    }

    #[test]
    fn only_known_unused_previews_can_go_and_the_files_behind_undo_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let kept = [
            "journal.db",
            "journal.db-wal",
            "journal.db-shm",
            "turns/abc.sqlite",
            "turns/abc.sqlite-wal",
            "pasted/file",
            "pictures/shop.png",
            "view/mine/page-2.md",
            "versions/installed",
            "projects/shop",
            "view/0123456789abcdef/manual.txt",
        ];
        for path in kept.map(|p| root.join(p)) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"keep").unwrap();
            age(&path);
            age(path.parent().unwrap());
        }
        let old = preview(root, 1, true);
        let new = preview(root, 2, false);
        let sizes = Sizes::measure(root).unwrap();
        assert_eq!((sizes.journal, sizes.turns, sizes.attachments), (12, 8, 8));
        assert_eq!(
            (sizes.previews, sizes.unused(), sizes.partial),
            (12, 4, false)
        );
        assert!(old.is_file());
        sizes.clear_previews().unwrap();
        assert!(!old.exists() && new.is_file());
        for path in kept {
            assert_eq!(fs::read(root.join(path)).unwrap(), b"keep");
        }
    }

    #[test]
    fn playback_is_counted_but_a_conversion_in_progress_keeps_the_whole_version() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for id in 1..=2 {
            let page = preview(root, id, true);
            let playback = page.with_file_name("playback");
            fs::create_dir(&playback).unwrap();
            if id == 2 {
                fs::create_dir(playback.join(".preview-shop")).unwrap();
            }
            for name in ["preview.mp4", "preview.webm", "player.html"] {
                let path = playback.join(name);
                fs::write(&path, b"shot").unwrap();
                age(&path);
            }
            age(&playback);
            age(page.parent().unwrap());
        }
        let sizes = Sizes::measure(root).unwrap();
        assert_eq!((sizes.previews, sizes.unused()), (32, 16));
        sizes.clear_previews().unwrap();
        assert!(!root.join("view/0000000000000001").exists());
        let held = root.join("view/0000000000000002");
        assert!(held.join("playback/.preview-shop").exists());
        assert!(held.join("playback/preview.mp4").exists());
        assert!(held.join("page-1-128.bgra.z").exists());
    }

    #[test]
    fn a_reopened_version_or_replaced_image_is_protected_after_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        for reopen in [true, false] {
            let page = preview(tmp.path(), 1, true);
            let sizes = Sizes::measure(tmp.path()).unwrap();
            assert_eq!(sizes.unused(), 4);
            if reopen {
                drop(tempfile::NamedTempFile::new_in(page.parent().unwrap()).unwrap());
            } else {
                fs::write(&page, b"new!").unwrap();
            }
            assert!(sizes.clear_previews().is_err());
            assert!(page.is_file());
        }
    }

    #[test]
    fn a_truncated_count_does_not_authorise_a_partly_seen_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let page = preview(tmp.path(), 1, true);
        let other = page.with_file_name("sheet.png");
        fs::write(&other, b"old").unwrap();
        age(&other);
        age(page.parent().unwrap());
        let sizes = Sizes::scan(tmp.path(), 2).unwrap();
        assert!(sizes.partial);
        assert_eq!(sizes.unused(), 0);
        sizes.clear_previews().unwrap();
        assert!(page.is_file() && other.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn neither_linked_versions_nor_a_redirected_cache_are_followed() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let project = root.join("shop");
        let external = preview(&project, 1, true);
        let page = preview(root, 1, true);
        symlink(&project, root.join("turns")).unwrap();
        symlink(
            external.parent().unwrap(),
            root.join("view/2222222222222222"),
        )
        .unwrap();
        let sizes = Sizes::measure(root).unwrap();
        assert!(sizes.partial);
        assert_eq!((sizes.turns, sizes.previews, sizes.unused()), (0, 4, 4));
        fs::rename(root.join("view"), root.join("earlier")).unwrap();
        symlink(project.join("view"), root.join("view")).unwrap();
        assert!(sizes.clear_previews().is_err());
        assert!(external.is_file() && page.is_file());
        assert!(
            root.join("earlier/0000000000000001/page-1-128.bgra.z")
                .is_file()
        );
    }
}
