//! Folders, and texts that are read, edited and saved. The rules are those of
//! herdr-kit (`src/files.rs`): nobody's edit is ever written over unseen.

use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1251};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;
use std::time::SystemTime;

/// So many names of one folder are shown.
const MOST: usize = 3_000;
/// A longer text is shown by its beginning.
pub const LONG: u64 = 2 << 20;
const BEGINNING: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_folder: bool,
    /// Git is told to leave it alone.
    pub ignored: bool,
}

/// What `inner`, a folder inside of `root`, holds: folders first.
pub fn folder(root: &Path, inner: &str) -> io::Result<Vec<Entry>> {
    let ignored = ignored(root);
    let mut all: Vec<Entry> = fs::read_dir(root.join(inner))?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if name == ".git" || name == ".DS_Store" {
                return None;
            }
            // Of a link: what it leads to.
            let kind = entry.file_type().ok()?;
            let is_folder = kind.is_dir() || kind.is_symlink() && entry.path().is_dir();
            let inner = Path::new(inner).join(&name);
            Some(Entry {
                ignored: ignored
                    .matched_path_or_any_parents(&inner, is_folder)
                    .is_ignore(),
                is_folder,
                name,
            })
        })
        .collect();
    all.sort_by_cached_key(|e| (!e.is_folder, e.name.to_lowercase(), e.name.clone()));
    all.truncate(MOST);
    Ok(all)
}

fn ignored(root: &Path) -> Gitignore {
    let mut rules = GitignoreBuilder::new(root);
    let file = root.join(".gitignore");
    // A named pipe waits for a writer. Listing a checkout should never
    // connect to one, even when the rules file points to it.
    if file.is_file() {
        rules.add(file);
    }
    rules.build().unwrap_or_else(|_| Gitignore::empty())
}

/// What stands at a path. A folder: true.
pub fn stands(path: &Path) -> Option<bool> {
    fs::metadata(path).ok().map(|m| m.is_dir())
}

/// When a file was written and how long it is: enough to know that nothing changed.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Hash)]
pub struct Stamp {
    modified: Option<SystemTime>,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

#[cfg(test)]
impl Stamp {
    pub(crate) fn sized(size: u64) -> Self {
        Self {
            size,
            ..Self::default()
        }
    }
}

impl From<&fs::Metadata> for Stamp {
    fn from(file: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            modified: file.modified().ok(),
            size: file.len(),
            #[cfg(unix)]
            identity: (file.dev(), file.ino(), file.ctime(), file.ctime_nsec()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// Of these very bytes: a save goes only over them.
    pub version: String,
    pub size: u64,
    pub stamp: Stamp,
    /// Only its beginning.
    pub is_part: bool,
    /// How it is written, when not in UTF-8.
    pub letters: Option<&'static str>,
}

impl Text {
    /// Saving it would spoil the file.
    pub fn is_fixed(&self) -> bool {
        self.is_part || self.letters.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// As it was.
    Same,
    Folder,
    Text(Text),
    /// Not a text.
    Other {
        size: u64,
        stamp: Stamp,
    },
}

/// Only whole texts are compared by their contents. Pictures and partial
/// previews can be much larger than the part the person sees.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Revision {
    Contents(String),
    Metadata(Stamp),
}

/// Avoid decoding or delivering the same version twice.
pub fn read(path: &Path, had: Option<&Revision>) -> io::Result<Found> {
    read_with(path, had, || open_regular(path))
}

pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The name can become a pipe between stat and open.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    Ok(file)
}

/// Read a complete text for locating quotes. Bound the read itself too, since
/// another writer can replace or grow the file after the metadata check.
pub fn whole_text(path: &Path, limit: u64) -> io::Result<Option<String>> {
    let about = fs::metadata(path)?;
    if !about.is_file() || about.len() >= limit {
        return Ok(None);
    }
    let mut bytes = vec![];
    open_regular(path)?.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() as u64 >= limit {
        return Ok(None);
    }
    Ok(decode(&bytes).map(|(text, _)| text))
}

fn read_with(
    path: &Path,
    had: Option<&Revision>,
    open: impl FnOnce() -> io::Result<File>,
) -> io::Result<Found> {
    let about = fs::metadata(path)?;
    if about.is_dir() {
        return Ok(Found::Folder);
    }
    let (size, stamp) = (about.len(), Stamp::from(&about));
    // A pipe or a device would never end.
    if !about.is_file() {
        return Ok(Found::Other { size: 0, stamp });
    }
    if had == Some(&Revision::Metadata(stamp)) {
        return Ok(Found::Same);
    }
    // These are never edited as a text, whatever their letters. A `.key` may be one.
    if crate::kind(path).is_some_and(|kind| kind != crate::Kind::Other) {
        return Ok(Found::Other { size, stamp });
    }
    let is_part = size > LONG;
    let mut bytes = vec![];
    let most = if is_part { BEGINNING } else { LONG + 1 };
    open()?.take(most).read_to_end(&mut bytes)?;
    let is_part = is_part || bytes.len() as u64 > LONG;
    if is_part {
        bytes.truncate(BEGINNING as usize);
    }
    if is_part && let Some(end) = bytes.iter().rposition(|b| *b == b'\n') {
        bytes.truncate(end + 1);
    }
    let version = version(&bytes);
    if !is_part && matches!(had, Some(Revision::Contents(old)) if old == &version) {
        return Ok(Found::Same);
    }
    Ok(match decode(&bytes) {
        None => Found::Other { size, stamp },
        Some((text, letters)) => Found::Text(Text {
            text,
            version,
            size,
            stamp,
            is_part,
            letters,
        }),
    })
}

fn version(bytes: &[u8]) -> String {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    format!("{:x}-{}", hash.finish(), bytes.len())
}

/// A text, and how it is written when not in UTF-8. None: these are no letters.
pub fn decode(bytes: &[u8]) -> Option<(String, Option<&'static str>)> {
    for (mark, letters) in [(b"\xff\xfe", UTF_16LE), (b"\xfe\xff", UTF_16BE)] {
        if let Some(rest) = bytes.strip_prefix(mark) {
            return Some((letters.decode(rest).0.into_owned(), Some("UTF-16")));
        }
    }
    if bytes.iter().take(8_000).any(|b| *b == 0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some((text.to_owned(), None));
    }
    // Old Windows programs write so. Signs no text has give away the rest.
    let strange = |b: &&u8| **b < 32 && !matches!(**b, b'\t' | b'\n' | b'\r' | 12 | 27);
    if bytes.iter().filter(strange).count() > bytes.len() / 200 {
        return None;
    }
    let text = WINDOWS_1251.decode_without_bom_handling(bytes).0;
    Some((text.into_owned(), Some("windows-1251")))
}

#[derive(Debug)]
pub enum NotSaved {
    /// Somebody wrote the file after it was read.
    Conflict,
    /// It is not there any more.
    Gone,
    Failed(io::Error),
}

impl From<io::Error> for NotSaved {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Writes a text over the version it was made from, or, with none, as a file
/// that is not there yet. Gives the new version and stamp.
pub fn save(path: &Path, text: &str, over: Option<&str>) -> Result<(String, Stamp), NotSaved> {
    let file = match over {
        Some(over) => replace(path, text, over, || ())?,
        None => create(path, text)?,
    };
    let about = file.metadata()?;
    let stamp = Stamp::from(&about);
    Ok((version(text.as_bytes()), stamp))
}

fn create(path: &Path, text: &str) -> Result<File, NotSaved> {
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(folder)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Like File::create_new, subject to the process umask.
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut file = builder.prefix(".herdr-").tempfile_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .map_err(|e| match e.error.kind() {
            ErrorKind::AlreadyExists => NotSaved::Conflict,
            _ => NotSaved::Failed(e.error),
        })
}

fn changed(e: io::Error) -> NotSaved {
    match e.kind() {
        ErrorKind::NotFound => NotSaved::Gone,
        _ => e.into(),
    }
}

/// Avoid reading an unbounded replacement or blocking on a pipe.
fn unchanged(path: &Path, over: &str) -> Result<fs::Permissions, NotSaved> {
    let meta = fs::metadata(path).map_err(changed)?;
    let size = over
        .rsplit_once('-')
        .and_then(|(_, n)| n.parse::<u64>().ok());
    if !meta.is_file() || size != Some(meta.len()) {
        return Err(NotSaved::Conflict);
    }
    let mut bytes = vec![];
    open_regular(path)
        .map_err(changed)?
        .take(meta.len().saturating_add(1))
        .read_to_end(&mut bytes)?;
    if version(&bytes) != over {
        return Err(NotSaved::Conflict);
    }
    Ok(meta.permissions())
}

/// The last check follows the same link the editor opened.
fn replace(
    path: &Path,
    text: &str,
    over: &str,
    meanwhile: impl FnOnce(),
) -> Result<File, NotSaved> {
    let target = path.canonicalize().map_err(changed)?;
    unchanged(&target, over)?;
    let folder = target.parent().ok_or(NotSaved::Conflict)?;
    let mut file = tempfile::Builder::new()
        .prefix(".herdr-")
        .tempfile_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    meanwhile();
    if path.canonicalize().map_err(changed)? != target {
        return Err(NotSaved::Conflict);
    }
    file.as_file().set_permissions(unchanged(&target, over)?)?;
    file.persist(&target).map_err(|e| NotSaved::Failed(e.error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn text(path: &Path) -> Text {
        match read(path, None).unwrap() {
            Found::Text(text) => text,
            other => panic!("{other:?}"),
        }
    }

    fn put(folder: &tempfile::TempDir, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_document_is_no_text_even_when_it_is_written_in_letters() {
        let root = tempfile::tempdir().unwrap();
        let is_text = |name| {
            let path = put(&root, name, "{\\rtf1 letters}");
            matches!(read(&path, None).unwrap(), Found::Text(_))
        };
        assert!(!is_text("a.rtf") && !is_text("a.pdf") && !is_text("a.png"));
        // A key of a server, not slides of Keynote.
        assert!(is_text("a.key") && is_text("a.csv") && is_text("a.ipynb"));
    }

    #[test]
    fn only_the_first_three_thousand_names_after_sorting_are_listed() {
        let root = tempfile::tempdir().unwrap();
        for n in (0..=MOST).rev() {
            put(&root, &format!("item-{n:04}"), "");
        }
        put(&root, "zoo/order", "");
        let all = folder(root.path(), "").unwrap();
        assert_eq!(all.len(), 3000);
        assert!(all[0].is_folder);
        assert_eq!(all[1].name, "item-0000");
        assert_eq!(all.last().unwrap().name, "item-2998");
    }

    #[cfg(unix)]
    #[test]
    fn directory_rules_cannot_block_on_a_pipe() {
        use std::os::unix::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let pipe = root.path().join(".gitignore");
        let done = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap();
        assert!(done.success());
        put(&root, "item", "");
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let path = root.path();
            s.spawn(move || sent.send(folder(path, "")).unwrap());
            let result = received.recv_timeout(std::time::Duration::from_secs(2));
            if result.is_err() {
                // Unblock a regressed reader before joining the thread.
                drop(
                    fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(libc::O_NONBLOCK)
                        .open(pipe),
                );
            }
            assert_eq!(result.unwrap().unwrap().len(), 2);
        });
    }

    #[test]
    fn a_folder_has_its_folders_first_and_tells_what_git_leaves_alone() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "b.rs",
            "A.rs",
            "zoo/x",
            "out/x",
            ".git/x",
            ".DS_Store",
            ".env",
            "src/gen/x",
        ] {
            put(&root, name, "");
        }
        put(&root, ".gitignore", "out\n/src/gen\n");
        let names = |inner| {
            let all = folder(root.path(), inner).unwrap();
            let name = |e: Entry| format!("{}{}", e.name, if e.ignored { " –" } else { "" });
            all.into_iter().map(name).collect::<Vec<_>>()
        };
        assert_eq!(
            names(""),
            ["out –", "src", "zoo", ".env", ".gitignore", "A.rs", "b.rs"]
        );
        assert_eq!(names("src"), ["gen –"]);
        assert_eq!(names("src/gen"), ["x –"]);
        assert!(folder(root.path(), "none").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.path().join("zoo"), root.path().join("y")).unwrap();
            assert_eq!(names("")[2], "y");
        }
    }

    #[test]
    fn whole_text_uses_contents_even_when_the_clock_disagrees() {
        let root = tempfile::tempdir().unwrap();
        let path = put(&root, "order.md", "one");
        let first = text(&path);
        let at = first.stamp.modified.unwrap();
        let had = Revision::Contents(first.version);
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(at - std::time::Duration::from_secs(8))
            .unwrap();
        assert_eq!(read(&path, Some(&had)).unwrap(), Found::Same);
        fs::write(&path, "two").unwrap();
        file.set_modified(at).unwrap();
        let Found::Text(now) = read(&path, Some(&had)).unwrap() else {
            panic!("missed the new contents")
        };
        assert_eq!(now.stamp.modified, first.stamp.modified);
        assert_eq!(now.stamp.size, first.stamp.size);
        assert_eq!(now.text, "two");
    }

    #[test]
    fn media_and_large_files_are_checked_without_opening_them() {
        let root = tempfile::tempdir().unwrap();
        let picture = put(&root, "cup.png", b"picture");
        let binary = put(&root, "cup", b"a\0b");
        let large = put(&root, "log.txt", vec![b'x'; LONG as usize + 1]);
        for path in [picture, binary, large] {
            let stamp = match read(&path, None).unwrap() {
                Found::Text(t) if t.is_part => t.stamp,
                Found::Other { stamp, .. } => stamp,
                _ => panic!("unexpected text"),
            };
            let had = Revision::Metadata(stamp);
            assert_eq!(
                read_with(&path, Some(&had), || panic!("read again")).unwrap(),
                Found::Same
            );
            fs::write(&path, b"new data").unwrap();
            assert_ne!(read(&path, Some(&had)).unwrap(), Found::Same);
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_pipe_or_device_is_not_opened_even_when_its_name_suggests_text() {
        let root = tempfile::tempdir().unwrap();
        let pipe = root.path().join("notes.md");
        let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: name points to a null-terminated path in a private folder.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for path in [pipe.as_path(), Path::new("/dev/null")] {
            assert_eq!(whole_text(path, 128).unwrap(), None);
            let found = read_with(path, None, || panic!("opened a special file")).unwrap();
            assert!(matches!(found, Found::Other { size: 0, .. }));
        }
    }

    #[test]
    fn a_text_says_how_it_is_written_and_what_is_no_text() {
        let root = tempfile::tempdir().unwrap();
        let plain = put(&root, "a", "раз\n");
        let was = text(&plain);
        assert_eq!(whole_text(&plain, 7).unwrap(), None);
        assert_eq!(whole_text(&plain, 8).unwrap().as_deref(), Some("раз\n"));
        assert_eq!((was.text.as_str(), was.is_fixed()), ("раз\n", false));
        let had = Revision::Contents(was.version);
        assert_eq!(read(&plain, Some(&had)).unwrap(), Found::Same);
        fs::write(&plain, "раз и два\n").unwrap();
        assert_ne!(read(&plain, Some(&had)).unwrap(), Found::Same);
        let old = text(&put(&root, "old", b"\xe4\xe0"));
        assert_eq!(
            (old.text.as_str(), old.letters),
            ("да", Some("windows-1251"))
        );
        let wide = text(&put(&root, "wide", b"\xff\xfeh\0i\0"));
        assert_eq!((wide.text.as_str(), wide.letters), ("hi", Some("UTF-16")));
        assert!(wide.is_fixed());
        let other = |path: &Path| matches!(read(path, None).unwrap(), Found::Other { .. });
        assert!(other(&put(&root, "bin", b"a\0b")));
        assert!(other(&put(&root, "noise", b"\x01\x02\xff\x03")));
        assert_eq!(read(root.path(), None).unwrap(), Found::Folder);
        assert_eq!(
            read(&root.path().join("no"), None).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        #[cfg(unix)]
        assert!(other(Path::new("/dev/zero")));
    }

    #[test]
    fn a_long_text_is_shown_by_its_beginning_in_whole_lines() {
        let root = tempfile::tempdir().unwrap();
        let long = text(&put(&root, "log", "строка\n".repeat(200_000)));
        assert!(long.is_part && long.is_fixed() && long.size > LONG);
        assert!(long.text.len() as u64 <= BEGINNING && long.text.ends_with("строка\n"));
    }

    #[test]
    fn a_save_goes_only_over_what_was_read() {
        let root = tempfile::tempdir().unwrap();
        let path = put(&root, "a", "one");
        let one = text(&path).version;
        let (two, stamp) = save(&path, "two", Some(&one)).unwrap();
        assert_eq!(
            (text(&path).version, text(&path).stamp),
            (two.clone(), stamp)
        );
        // An agent was here.
        fs::write(&path, "agent").unwrap();
        assert!(matches!(
            save(&path, "mine", Some(&two)),
            Err(NotSaved::Conflict)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "agent");
        let agent = text(&path).version;
        // Also one that comes while the disk is busy.
        let raced = replace(&path, "mine", &agent, || fs::write(&path, "again").unwrap());
        assert!(matches!(raced, Err(NotSaved::Conflict)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "again");
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            save(&path, "mine", Some(&agent)),
            Err(NotSaved::Gone)
        ));
        // Nothing is left of the tries.
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_new_file_brings_its_folders_and_takes_no_place() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a/b/new");
        save(&path, "one", None).unwrap();
        assert!(matches!(save(&path, "two", None), Err(NotSaved::Conflict)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");
    }

    #[test]
    #[cfg(unix)]
    fn a_link_redirected_during_a_save_changes_neither_target() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let first = put(&root, "first", "one");
        let second = put(&root, "second", "two");
        let link = root.path().join("link");
        symlink(&first, &link).unwrap();
        let result = replace(&link, "mine", &text(&link).version, || {
            fs::remove_file(&link).unwrap();
            symlink(&second, &link).unwrap();
        });
        assert!(matches!(result, Err(NotSaved::Conflict)));
        assert_eq!(fs::read_to_string(first).unwrap(), "one");
        assert_eq!(fs::read_to_string(link).unwrap(), "two");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
    }

    #[test]
    fn saving_a_long_name_needs_no_longer_name_beside_it() {
        let root = tempfile::tempdir().unwrap();
        let path = put(&root, &"a".repeat(250), "one");
        save(&path, "two", Some(&text(&path).version)).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "two");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_save_keeps_the_rights_and_the_link() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let (path, link) = (put(&root, "run", "a"), root.path().join("link"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&path, &link).unwrap();
        save(&link, "b", Some(&text(&link).version)).unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&path).unwrap(), "b");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        // A folder nothing can be written to: why, and no half of a file.
        let closed = root.path().join("closed");
        fs::create_dir(&closed).unwrap();
        fs::write(closed.join("a"), "a").unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)).unwrap();
        let version = text(&closed.join("a")).version;
        let refused = save(&closed.join("a"), "b", Some(&version));
        // Root may write everywhere.
        if unsafe { libc_uid() } != 0 {
            assert!(matches!(refused, Err(NotSaved::Failed(_))));
            assert_eq!(fs::read_to_string(closed.join("a")).unwrap(), "a");
        }
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    unsafe fn libc_uid() -> u32 {
        unsafe extern "C" {
            fn getuid() -> u32;
        }
        unsafe { getuid() }
    }
}
