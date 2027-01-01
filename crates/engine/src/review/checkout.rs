//! Git supplies path names only. Read actual worktree bytes, including
//! unsaved-to-Git changes, without refreshing the index or running filters.
use super::{Image, content_key, digest};
use crate::{Home, repo};
use anyhow::{Context, Result, bail, ensure};
use cap_std::ambient_authority;
#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
use cap_std::fs::{Dir, OpenOptions};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const NAMES: usize = 25_000;
pub(super) const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_INPUT: u64 = 256 * 1024 * 1024;
const SCAN: Duration = Duration::from_secs(3);

pub(super) struct Checkout {
    pub path: PathBuf,
    pub dir: Dir,
    pub scope: String,
}

pub(super) fn safe(path: &str) -> bool {
    if path.is_empty() || path.contains(['\0', '\u{fffd}', '\\']) || path.starts_with('/') {
        return false;
    }
    path.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && !part
                .trim_end_matches([' ', '.'])
                .eq_ignore_ascii_case(".git")
            && !part.contains(':')
            && !part.to_ascii_lowercase().starts_with(".herdr-review-")
            && matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            )
    })
}

pub(super) fn project(home: &Home, folder: &str) -> Result<PathBuf> {
    let path = Path::new(folder);
    ensure!(path.is_absolute(), "expected an absolute project path");
    let path = path.canonicalize()?;
    let profile = home.path().canonicalize()?;
    ensure!(
        !profile.starts_with(&path) && !path.starts_with(&profile),
        "the profile overlaps this project"
    );
    ensure!(path.is_dir(), "the project folder is gone");
    Ok(path)
}

#[cfg(unix)]
fn identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = path.metadata()?;
    Ok((m.dev(), m.ino()))
}

#[cfg(windows)]
fn identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    let file = fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    Ok(client::private::identity(&file)?)
}

fn git(path: &Path, args: &[&str], okay: &[i32]) -> Result<String> {
    let mut command = vec!["--no-optional-locks", "-c", "core.untrackedCache=false"];
    command.extend_from_slice(args);
    repo::limited(path, &command, okay, SCAN, 4 * 1024 * 1024)
        .map_err(|why| anyhow::anyhow!("could not read project files: {why:?}"))
}

impl Checkout {
    pub fn open(path: PathBuf) -> Result<Self> {
        let git_dir = git(&path, &["rev-parse", "--absolute-git-dir"], &[0])?;
        let head = git(
            &path,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            &[0, 1],
        )?;
        let branch = git(&path, &["symbolic-ref", "--quiet", "HEAD"], &[0, 1])?;
        let scope = digest(&serde_json::to_vec(&(
            identity(&path)?,
            git_dir,
            branch,
            head,
        ))?);
        Ok(Self {
            dir: Dir::open_ambient_dir(&path, ambient_authority())?,
            path,
            scope,
        })
    }

    /// Reject redirected parents. All later operations use a capability to
    /// the verified parent instead of resolving the project path again.
    pub fn parent(&self, path: &str, create: bool) -> Result<Option<Dir>> {
        ensure!(safe(path), "invalid project path");
        let mut dir = self.dir.try_clone()?;
        for component in Path::new(path)
            .parent()
            .context("missing parent")?
            .components()
        {
            let Component::Normal(name) = component else {
                bail!("invalid path")
            };
            match dir.symlink_metadata(name) {
                Ok(m) => ensure!(m.is_dir() && !redirected(&m), "the file's parent changed"),
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => dir.create_dir(name)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            }
            dir = dir.open_dir(name)?;
        }
        Ok(Some(dir))
    }

    pub fn read(&self, path: &str) -> Result<Option<Image>> {
        let Some(dir) = self.parent(path, false)? else {
            return Ok(None);
        };
        read(&dir, name(path)?, None)
    }

    /// A stamp is only an optimisation when taking the next picture. Restore
    /// always reads and compares the actual bytes of every affected file.
    pub fn picture(&self, db: &Connection) -> Result<BTreeMap<String, String>> {
        let began = Instant::now();
        let raw = git(
            &self.path,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                ".",
            ],
            &[0],
        )?;
        let names = raw.split_terminator('\0').collect::<BTreeSet<_>>();
        ensure!(names.len() <= NAMES, "too many project files");
        let mut cache = db.prepare_cached("SELECT stamp, image FROM cache WHERE path=?1")?;
        let mut remember = db.prepare_cached("INSERT OR REPLACE INTO cache VALUES(?1,?2,?3)")?;
        let mut insert = db.prepare_cached("INSERT OR IGNORE INTO images VALUES(?1,?2,?3,?4)")?;
        let mut entries = BTreeMap::new();
        let mut size = 0;
        for path in names {
            ensure!(began.elapsed() < SCAN, "project scan timed out");
            if path
                .rsplit('/')
                .next()
                .is_some_and(|s| s.starts_with(".herdr-review-"))
            {
                continue;
            }
            ensure!(safe(path), "unsupported path in checkout");
            // A tracked path below a replaced directory cannot be read safely.
            let Some(dir) = self.parent(path, false)? else {
                continue;
            };
            let file = name(path)?;
            let previous: Option<(String, String)> = cache
                .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            let Some(image) = read(&dir, file, previous.as_ref())? else {
                continue;
            };
            if !image.cached {
                if let Some(data) = image.data.as_ref() {
                    size += data.len() as u64;
                    ensure!(size <= MAX_INPUT, "too much new data to capture");
                }
                insert.execute(params![
                    image.key,
                    image.mode,
                    i64::try_from(image.size)?,
                    image.data
                ])?;
                remember.execute(params![path, image.stamp, image.key])?;
            }
            entries.insert(path.to_owned(), image.key);
        }
        Ok(entries)
    }
}

pub(super) fn name(path: &str) -> Result<&str> {
    ensure!(safe(path), "invalid checkpoint path");
    path.rsplit('/').next().context("missing name")
}

#[cfg(unix)]
fn redirected(m: &cap_std::fs::Metadata) -> bool {
    m.is_symlink()
}
#[cfg(windows)]
fn redirected(m: &cap_std::fs::Metadata) -> bool {
    use cap_std::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(unix)]
pub(super) fn stamp(file: &fs::File) -> io::Result<(String, u32, bool)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    let mode = m.mode() & 0o7777;
    let mark = format!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        mode,
        m.nlink()
    );
    Ok((mark, mode, m.nlink() == 1 && mode & 0o7000 == 0))
}

#[cfg(windows)]
pub(super) fn stamp(file: &fs::File) -> io::Result<(String, u32, bool)> {
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let m = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live file handle and an entire output record are provided.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let identity = client::private::identity(file)?;
    let mark = format!(
        "{identity:?}:{}:{}:{}",
        m.len(),
        m.creation_time(),
        m.last_write_time()
    );
    Ok((
        mark,
        0,
        info.nNumberOfLinks == 1 && !m.permissions().readonly(),
    ))
}

pub(super) fn read(
    dir: &Dir,
    name: &str,
    previous: Option<&(String, String)>,
) -> Result<Option<Image>> {
    let meta = match dir.symlink_metadata(name) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if redirected(&meta) || !meta.is_file() {
        // The link's text can change without changing the length. Never
        // open a link or descend into a submodule.
        let target = dir.read_link_contents(name).unwrap_or_default();
        let mark = format!(
            "special:{}:{:?}:{target:?}",
            meta.len(),
            meta.modified().ok()
        );
        return Ok(Some(Image::unavailable(mark, meta.len())));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = dir.open_with(name, &options)?.into_std();
    let m = file.metadata()?;
    ensure!(m.is_file(), "not a regular file");
    let (mark, mode, ordinary) = stamp(&file)?;
    if m.len() > MAX_FILE || !ordinary {
        return Ok(Some(Image::unavailable(mark, m.len())));
    }
    // Windows permits a writer to defer a last-write time update until all
    // handles are closed. There the cache never replaces reading a file.
    if cfg!(unix)
        && let Some((old, key)) = previous
        && old == &mark
    {
        return Ok(Some(Image {
            key: key.clone(),
            stamp: mark,
            mode,
            size: m.len(),
            data: None,
            cached: true,
        }));
    }
    let mut bytes = Vec::with_capacity(m.len() as usize);
    (&file).take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == m.len() && stamp(&file)?.0 == mark,
        "a file changed during capture"
    );
    Ok(Some(Image {
        key: content_key(mode, &bytes),
        stamp: mark,
        mode,
        size: m.len(),
        data: Some(bytes),
        cached: false,
    }))
}
