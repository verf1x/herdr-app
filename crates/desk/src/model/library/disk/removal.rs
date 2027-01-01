//! Deletion is restricted to the canonical copy installed in the native
//! profile. Keep the file open between decoding the transcript and taking
//! it out of the index. The selected source path never enters this API.
use super::{BYTES, EXT, Stored, Transcript, folder, regular};
use anyhow::{Result, ensure};
use std::io::Read;
use std::path::Path;
use talk::snapshot;

#[cfg(windows)]
use client::private::Removable;

pub(in crate::model::library) struct Removal(Removable);

impl Removal {
    pub(in crate::model::library) fn prepare(
        home: &Path,
        chat: &str,
        stored: &Stored,
    ) -> Result<Self> {
        ensure!(snapshot::is_view(chat), "invalid identity");
        let path = folder(home, false)?.join(format!("{chat}{EXT}"));
        let held = Removable::open(&path)?;
        let metadata = held.file().metadata()?;
        ensure!(regular(&metadata), "invalid private copy");
        let mut bytes = Vec::new();
        held.file().take(BYTES as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == metadata.len(), "file changed");
        let copy = Transcript::decode(&bytes)?;
        ensure!(
            copy.id() == chat && &copy.stored() == stored,
            "wrong transcript"
        );
        Ok(Self(held))
    }

    pub(in crate::model::library) fn finish(self) -> Result<()> {
        self.0.remove()?;
        Ok(())
    }
}

#[cfg(unix)]
use local::Removable;

#[cfg(unix)]
mod local {
    use super::*;
    use std::ffi::CString;
    use std::fs::{File, Metadata};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::PathBuf;

    pub(super) struct Removable {
        home: PathBuf,
        dir: File,
        name: CString,
        file: File,
        before: Metadata,
    }

    fn child(dir: &File, name: &CString) -> Result<File> {
        let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW;
        // SAFETY: name is a single terminated component under a live
        // directory handle. A successful descriptor belongs to us.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: openat just returned this new descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn same(a: &Metadata, b: &Metadata) -> bool {
        a.dev() == b.dev() && a.ino() == b.ino()
    }

    impl Removable {
        pub(super) fn open(path: &Path) -> Result<Self> {
            let parent = path.parent().expect("private archive directory");
            let home = parent.parent().expect("profile").to_owned();
            let name = CString::new(path.file_name().unwrap().as_bytes())?;
            let dir = File::options()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(parent)?;
            let info = dir.metadata()?;
            ensure!(
                info.uid() == home.symlink_metadata()?.uid() && info.mode() & 0o077 == 0,
                "not a private directory"
            );
            let file = child(&dir, &name)?;
            let before = file.metadata()?;
            ensure!(
                regular(&before)
                    && before.nlink() == 1
                    && before.mode() & 0o077 == 0
                    && before.uid() == info.uid(),
                "not a private file"
            );
            Ok(Self {
                home,
                dir,
                name,
                file,
                before,
            })
        }

        pub(super) fn file(&self) -> &File {
            &self.file
        }

        pub(super) fn remove(self) -> Result<()> {
            let parent = folder(&self.home, false)?.symlink_metadata()?;
            ensure!(same(&parent, &self.dir.metadata()?), "directory changed");
            let now = child(&self.dir, &self.name)?.metadata()?;
            let before = &self.before;
            ensure!(
                same(before, &now)
                    && now.nlink() == 1
                    && now.len() == before.len()
                    && now.ctime() == before.ctime()
                    && now.ctime_nsec() == before.ctime_nsec()
                    && now.modified()? == before.modified()?
                    && now.mode() == before.mode()
                    && now.uid() == before.uid(),
                "file changed"
            );
            // SAFETY: the live directory and single component above are the
            // ones used for the identity check. No symlink is followed.
            if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }
    }
}
