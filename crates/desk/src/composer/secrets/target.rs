//! The user chooses a new file independently of the requesting agent.
//! Hold the selected directory across the round trip for exclusive access.
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub(super) struct Target {
    pub(super) path: PathBuf,
    work: PathBuf,
    #[cfg(unix)]
    folder: cap_std::fs::Dir,
    #[cfg(windows)]
    folder: std::fs::File,
}

fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(unix)]
    {
        !path.starts_with("/Volumes") && !path.starts_with("/mnt") && !path.starts_with("/net")
    }
}

fn available(path: &Path) -> bool {
    matches!(path.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

impl Target {
    pub(super) fn choose(path: &Path, work: &Path) -> Result<Self> {
        ensure!(path.is_absolute() && local(path) && work.is_absolute() && local(work));
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("file name")?;
        ensure!(
            name.chars()
                .all(|c| c.is_alphanumeric() || " .-_".contains(c))
                && !name.contains("..")
                && (name.ends_with(".env") || name == ".env.local")
        );
        let work = work.canonicalize()?;
        let root = path.parent().context("directory")?.canonicalize()?;
        ensure!(local(&root) && !root.starts_with(&work));
        // Prevent a turn capture or a commit from picking up the new file.
        for folder in root.ancestors() {
            ensure!(
                folder
                    .file_name()
                    .is_none_or(|s| !s.eq_ignore_ascii_case(".git"))
            );
            ensure!(available(&folder.join(".git")));
        }
        let path = root.join(name);
        ensure!(
            available(&path)
                && path
                    .to_str()
                    .is_some_and(|s| !s.chars().any(|c| c.is_control()
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
        );
        #[cfg(unix)]
        let folder = {
            use cap_std::fs::{Dir, MetadataExt};
            let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
            let info = dir.dir_metadata()?;
            // SAFETY: getuid takes no arguments and cannot fail.
            ensure!(info.uid() == unsafe { libc::getuid() } && info.mode() & 0o022 == 0);
            dir
        };
        #[cfg(windows)]
        let folder = client::private::pin_directory(&root)?;
        Ok(Self { path, work, folder })
    }

    pub(super) fn write(self, bytes: &[u8]) -> Result<()> {
        let again = Self::choose(&self.path, &self.work)?;
        ensure!(again.path == self.path && again.work == self.work);
        #[cfg(windows)]
        {
            ensure!(
                client::private::identity(&self.folder)?
                    == client::private::identity(&again.folder)?
            );
            client::create_private(&self.path, bytes)?;
        }
        #[cfg(unix)]
        {
            use cap_std::fs::{MetadataExt, OpenOptions, OpenOptionsExt};
            use std::io::Write;
            let id = |m: cap_std::fs::Metadata| (m.dev(), m.ino());
            let dir = &self.folder;
            ensure!(id(dir.dir_metadata()?) == id(again.folder.dir_metadata()?));
            let name = self.path.file_name().context("missing name")?;
            let temp = format!(".herdr-{}.tmp", uuid::Uuid::new_v4().simple());
            let mut f = dir.open_with(
                &temp,
                OpenOptions::new().create_new(true).write(true).mode(0o600),
            )?;
            let own = id(f.metadata()?);
            let held = || dir.symlink_metadata(&temp).is_ok_and(|m| id(m) == own);
            let mut write = || -> Result<()> {
                f.write_all(bytes)?;
                f.sync_all()?;
                ensure!(held());
                dir.hard_link(&temp, dir, name)?;
                Ok(())
            };
            let result = write();
            if held() {
                let _ = dir.remove_file(&temp);
            }
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_a_new_file_outside_the_chat_and_git_can_receive_the_form() -> Result<()> {
        let root = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        }
        let work = root.path().join("shop");
        let project = root.path().join("site");
        fs::create_dir(&work)?;
        fs::create_dir_all(project.join(".git"))?;
        for name in [
            "file",
            "shop/values.env",
            "site/.env.local",
            "launch.cmd",
            ".env.sh",
            "../x/hidden.env",
        ] {
            assert!(Target::choose(&root.path().join(name), &work).is_err());
        }
        let path = root.path().join(".env.local");
        let old = Target::choose(&path, &work)?;
        let new = Target::choose(&path, &work)?;
        new.write(b"SHOP='sample'\n")?;
        assert!(old.write(b"other").is_err());
        assert_eq!(fs::read(&path)?, b"SHOP='sample'\n");
        assert!(Target::choose(&path, &work).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        }
        #[cfg(windows)]
        client::private::open_read(&path)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_parent_cannot_redirect_a_confirmed_save() -> Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let work = dir.path().join("shop");
        let parent = dir.path().join("private");
        let outside = dir.path().join("other");
        for p in [&work, &parent, &outside] {
            fs::create_dir(p)?;
        }
        use std::os::unix::fs::PermissionsExt;
        let path = parent.join("test.env");
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777))?;
        assert!(Target::choose(&path, &work).is_err());
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700))?;
        let target = Target::choose(&path, &work)?;
        fs::rename(&parent, dir.path().join("old"))?;
        symlink(outside, &parent)?;
        assert!(target.write(b"sample").is_err());
        assert!(!path.exists());
        Ok(())
    }
}
