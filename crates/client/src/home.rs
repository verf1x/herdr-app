//! Where the engine keeps its things.

use anyhow::{Context, Result, bail};
use std::hash::{DefaultHasher, Hash, Hasher};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The longest name of a socket: macOS takes 104 bytes with the zero at the end.
const NAME: usize = 103;

#[derive(Clone, Debug)]
pub struct Home(PathBuf);

/// A short write to profile state. A simultaneous fork in another thread
/// can keep a duplicate descriptor until exec. Release explicitly rather
/// than depending on when the last descriptor happens to close.
pub(crate) struct Writer(std::fs::File);

impl Writer {
    pub(crate) fn take(file: std::fs::File) -> Result<Self, std::fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Home {
    /// An explicit engine override wins. Keep scratch windows and the
    /// installed fork separate from a standalone Native installation.
    pub fn find() -> Result<Self> {
        if let Some(own) = std::env::var_os("HERDR_NATIVE_HOME").filter(|v| !v.is_empty()) {
            return Self::at(PathBuf::from(own));
        }
        if let Some(app) = std::env::var_os("HERDR_APP_HOME").filter(|v| !v.is_empty()) {
            return Self::at(PathBuf::from(app).join("desktop"));
        }
        let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let user = || std::env::home_dir().map(|h| h.join(".local/state"));
        let state = state.filter(|p| p.is_absolute()).or_else(user);
        Self::at(
            state
                .context("no home folder")?
                .join("herdr-app")
                .join("desktop"),
        )
    }

    pub fn at(folder: PathBuf) -> Result<Self> {
        private(&folder)?;
        Ok(Self(folder.canonicalize()?))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// A one-time project list from the window that created this home.
    pub fn first_projects(&self) -> PathBuf {
        self.0.join("first-projects.json")
    }

    pub fn journal(&self) -> PathBuf {
        self.0.join("journal.db")
    }

    /// What is known of the conversations of all programs. It can be made anew.
    pub fn past(&self) -> PathBuf {
        self.0.join("past.json")
    }

    /// The file is reused across starts. Never truncate an existing path.
    #[cfg(windows)]
    pub fn open_lock(&self) -> Result<std::fs::File> {
        Ok(crate::private::open_rw(&self.lock())?)
    }

    #[cfg(unix)]
    pub fn open_lock(&self) -> Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        let lock = std::fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.lock())?;
        if !lock.metadata()?.is_file() {
            bail!("invalid engine lock");
        }
        Ok(lock)
    }

    pub fn lock(&self) -> PathBuf {
        self.0.join("engine.lock")
    }

    /// Pictures that came inside an agent's words, named by what is in them.
    pub fn pictures(&self) -> PathBuf {
        self.0.join("pictures")
    }

    pub fn engine(&self) -> Result<PathBuf> {
        self.socket("engine")
    }

    pub fn host(&self, id: &str) -> Result<PathBuf> {
        self.socket(id)
    }

    fn socket(&self, name: &str) -> Result<PathBuf> {
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            bail!("invalid socket name");
        }
        let own = self.0.join("run").join(name);
        let fits = own.as_os_str().as_encoded_bytes().len() <= NAME;
        #[cfg(windows)]
        let app = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|root| root.is_absolute());
        // Winsock can reject AF_UNIX on a secondary volume (WSAEINVAL).
        // Keep the journal there, but use the existing per-profile socket
        // directory on the local app data drive.
        #[cfg(windows)]
        let fits = fits && app.as_deref().is_none_or(|root| same_drive(root, &self.0));
        if fits {
            private(&self.0.join("run"))?;
            return Ok(own);
        }
        // Not the temporary folder of the environment: an agent may be given
        // another one, and `kit` would look in the wrong place.
        let mut hash = DefaultHasher::new();
        self.0.hash(&mut hash);
        #[cfg(unix)]
        let short = {
            let user = unsafe { libc::getuid() };
            PathBuf::from(format!("/tmp/herdr-native-{user}-{:016x}", hash.finish()))
        };
        #[cfg(windows)]
        let short = {
            let dir = format!(".hn-{:016x}", hash.finish());
            [app, std::env::home_dir()]
                .into_iter()
                .flatten()
                .filter(|root| root.is_absolute())
                .map(|root| root.join(&dir))
                .find(|root| root.join(name).as_os_str().as_encoded_bytes().len() <= NAME)
                .context("No short local folder for chat sockets")?
        };
        private(&short)?;
        Ok(short.join(name))
    }
}

#[cfg(windows)]
fn same_drive(a: &Path, b: &Path) -> bool {
    use std::path::{Component, Prefix};
    let drive = |path: &Path| match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(letter.to_ascii_uppercase())
            }
            _ => None,
        },
        _ => None,
    };
    drive(a) == drive(b)
}

/// A folder nobody else can look into.
#[cfg(windows)]
fn private(folder: &Path) -> Result<()> {
    crate::private::directory(folder).with_context(|| format!("{}", folder.display()))
}

#[cfg(unix)]
fn private(folder: &Path) -> Result<()> {
    let made = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder);
    made.with_context(|| format!("{}", folder.display()))?;
    let is = std::fs::symlink_metadata(folder)?;
    if !is.is_dir() || is.uid() != unsafe { libc::getuid() } {
        bail!("{} belongs to somebody else", folder.display());
    }
    if is.mode() & 0o077 != 0 {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_write_releases_the_lock_even_with_a_duplicate_handle() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let home = Home::at(folder.path().join("shop"))?;
        let first = home.open_lock()?;
        let duplicate = first.try_clone()?;
        let writer = Writer::take(first)?;
        assert!(Writer::take(home.open_lock()?).is_err());
        drop(writer);
        let _next = Writer::take(home.open_lock()?)?;
        drop(duplicate);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn canonical_profiles_keep_their_drive_identity() {
        let local = Path::new(r"C:\Users\test\AppData\Local");
        assert!(same_drive(local, Path::new(r"\\?\c:\Data\desk")));
        assert!(!same_drive(local, Path::new(r"\\?\D:\Data\desk")));
        assert!(!same_drive(local, Path::new(r"\\server\share\desk")));
    }

    #[cfg(windows)]
    #[test]
    fn short_home_can_listen_on_engine_and_host_sockets() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = Home::at(root.path().join("desk"))?;
        let addresses = [home.engine()?, home.host("example")?];
        for address in &addresses {
            let listener = crate::local::Listener::bind(address)?;
            let _sender = crate::local::Stream::connect(address)?;
            let _receiver = listener.accept()?;
            drop(listener);
            std::fs::remove_file(address)?;
        }
        for address in addresses {
            if let Some(dir) = address.parent().filter(|dir| !dir.starts_with(home.path())) {
                let _ = std::fs::remove_dir(dir);
            }
        }
        Ok(())
    }

    #[test]
    fn a_socket_has_a_short_name_wherever_the_home_is() {
        let root = std::env::temp_dir().join(format!("hn-home-{}", std::process::id()));
        let long = Home::at(root.join("a".repeat(90))).unwrap();
        let (socket, again) = (long.engine().unwrap(), long.engine().unwrap());
        assert!(socket.as_os_str().len() <= NAME && socket == again);
        let other = Home::at(root.join("b".repeat(90)))
            .unwrap()
            .engine()
            .unwrap();
        assert_ne!(socket, other);
        assert!(long.host("../another").is_err());
        assert!(long.host("..\\another").is_err());
        crate::local::Listener::bind(&socket).unwrap();
        let folder = socket.parent().unwrap();
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(folder).unwrap().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(folder).unwrap();
        std::fs::remove_dir_all(other.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
