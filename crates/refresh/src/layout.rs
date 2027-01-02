//! Only directories made by this launcher are update targets. The profile is
//! a sibling of the versioned program directories and is never snapshotted.
use crate::{Build, Problem, Result, State, network::regular};
use std::fs::{self, File};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};

const MARK: &[u8] = b"dev.herdr-desktop.desk\n1\n";
#[cfg(target_os = "macos")]
pub(crate) const APP: &str = "Herdr Desktop.app";
#[cfg(target_os = "macos")]
pub(crate) const BIN: &str = "Herdr Desktop.app/Contents/MacOS";
#[cfg(not(target_os = "macos"))]
pub(crate) const BIN: &str = "bin";

pub(crate) fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

pub(crate) fn mkdir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::DirBuilder::new().mode(0o700).create(path)?;
    #[cfg(windows)]
    {
        fs::create_dir(path)?;
        client::private::directory(path)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn directory(path: &Path) -> Result<()> {
    client::private::verify_directory(path).map_err(|_| Problem::Installation)
}

#[cfg(unix)]
pub(crate) fn directory(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(Problem::Installation);
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Initialize an empty, private directory prepared by the installer.
    pub fn create(root: &Path) -> Result<Self> {
        directory(root)?;
        if root.read_dir()?.next().is_some() {
            return Err(Problem::Installation);
        }
        let root = root.canonicalize()?;
        client::create_private(&root.join("identity"), MARK)?;
        for name in [
            "versions",
            "updates",
            "data",
            "data/engine",
            "data/profile",
            "data/state",
        ] {
            mkdir(&root.join(name))?;
        }
        Self::open(&root)
    }

    pub fn open(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Problem::Installation);
        }
        directory(root)?;
        let root = root.canonicalize()?;
        let mut marker = vec![];
        regular(&root.join("identity"))?
            .take(64)
            .read_to_end(&mut marker)?;
        if marker != MARK {
            return Err(Problem::Installation);
        }
        for name in [
            "versions",
            "updates",
            "data",
            "data/engine",
            "data/profile",
            "data/state",
        ] {
            directory(&root.join(name))?;
        }
        Ok(Self { root })
    }

    pub fn active(&self) -> PathBuf {
        self.root.join("current")
    }

    #[cfg(unix)]
    pub(crate) fn selected(&self) -> Result<PathBuf> {
        Ok(self.active())
    }

    pub fn programs(&self) -> Result<PathBuf> {
        Ok(self.selected()?.join(BIN))
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    pub(crate) fn updates(&self) -> PathBuf {
        self.root.join("updates")
    }

    pub(crate) fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub(crate) fn place(&self, build: &Build) -> Result<PathBuf> {
        build.validate()?;
        Ok(self.versions().join(&build.digest))
    }

    #[cfg(unix)]
    pub(crate) fn points_to(&self, build: Option<&Build>) -> Result<()> {
        let current = self.active();
        match build {
            Some(build) => {
                let path = self.place(build)?;
                if current.read_link().ok().as_deref()
                    != Some(Path::new("versions").join(&build.digest).as_path())
                {
                    return Err(Problem::Installation);
                }
                directory(&path)?;
            }
            None => {
                if !matches!(current.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
                {
                    return Err(Problem::Installation);
                }
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    pub(crate) fn activate(&self, build: Option<&Build>) -> Result<()> {
        if let Some(build) = build {
            directory(&self.place(build)?)?;
            let dir = tempfile::tempdir_in(&self.root)?;
            let link = dir.path().join("current");
            symlink(Path::new("versions").join(&build.digest), &link)?;
            fs::rename(link, self.active())?;
        } else if self.active().is_symlink() {
            fs::remove_file(self.active())?;
        }
        Ok(())
    }

    pub(crate) fn lock(&self) -> Result<Guard> {
        lock(&self.root.join("update.lock"))
    }

    pub fn state(&self) -> Result<State> {
        let path = self.updates().join("state.json");
        if !path.try_exists()? && !path.is_symlink() {
            return Ok(State::default());
        }
        let mut data = vec![];
        regular(&path)?.take(1 << 20).read_to_end(&mut data)?;
        let state: State = serde_json::from_slice(&data).map_err(|_| Problem::Storage)?;
        state.settings.validate()?;
        for build in state.installed.iter().chain(&state.backups) {
            build.validate()?;
        }
        if let Some(offer) = state.offer() {
            state.confirm(offer)?;
        }
        if let Some(pending) = &state.pending {
            state.confirm(pending)?;
        }
        Ok(state)
    }

    pub(crate) fn save(&self, state: &State) -> Result<()> {
        let data = serde_json::to_vec(state).map_err(|_| Problem::Storage)?;
        client::replace_private(&self.updates().join("state.json"), &data)?;
        Ok(())
    }
}

// A sibling thread may fork with a copy of the descriptor while we own
// the lock. Release it explicitly even if that child has not yet exec'd.
pub(crate) struct Guard(File);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) fn lock(path: &Path) -> Result<Guard> {
    #[cfg(windows)]
    let file = client::private::open_rw(path)?;
    #[cfg(unix)]
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Problem::Storage);
    }
    guard(file)
}

pub(crate) fn guard(file: File) -> Result<Guard> {
    file.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => Problem::Locked,
        fs::TryLockError::Error(_) => Problem::Storage,
    })?;
    Ok(Guard(file))
}
