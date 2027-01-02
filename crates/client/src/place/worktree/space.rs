//! A thread may have a private starting directory without becoming an
//! ordinary project. A private profile never supplies the agent's cwd itself.
use super::{
    disk::{folder, vacant},
    wire,
};
use anyhow::{Result, ensure};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Scratch,
    Workspaces,
}

impl Area {
    fn name(self) -> &'static str {
        match self {
            Self::Scratch => "scratch",
            Self::Workspaces => "workspaces",
        }
    }

    /// The caller picks a fresh random name. A collision, including an
    /// existing empty directory, must leave the other thread alone.
    pub fn path(self, profile: &Path, id: &str) -> Result<String> {
        ensure!(
            valid_id(id) && profile.is_absolute(),
            "Invalid thread directory"
        );
        let path = profile.join(self.name()).join(format!("chat-{id}"));
        let path = wire(&path);
        ensure!(
            path.chars().all(|c| !c.is_control()) && !path.starts_with("//"),
            "Expected a local profile"
        );
        if let Some(guest) = crate::wsl::current() {
            ensure!(
                guest.paths.from_windows(&path).is_some(),
                "Profile outside this WSL distribution"
            );
        }
        Ok(path)
    }

    pub fn create(self, profile: &Path, id: &str) -> Result<String> {
        let path = self.path(profile, id)?;
        let area = profile.join(self.name());
        ready(profile)?;
        if vacant(&area)? {
            crate::Home::at(area.clone())?;
        }
        private(&area)?;
        outside_git(&area)?;
        let parent = folder(&area)?;
        let target = Path::new(&path);
        ensure!(vacant(target)?, "Thread directory exists");
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(target)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(target)?;
        #[cfg(windows)]
        crate::private::directory(target)?;
        ensure!(folder(&area)? == parent, "Thread directory moved");
        check_root(profile, &path)?;
        Ok(path)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

/// Purely lexical so a project picker or list can classify a row even if
/// the disk is unavailable. Before using the folder, call check on a worker.
pub fn area(profile: &str, path: &str) -> Option<Area> {
    let relative = path.strip_prefix(profile)?.strip_prefix('/')?;
    let (parent, child) = relative.split_once('/')?;
    let kind = match parent {
        "scratch" => Area::Scratch,
        "workspaces" => Area::Workspaces,
        _ => return None,
    };
    valid_id(child.strip_prefix("chat-")?).then_some(kind)
}

fn outside_git(folder: &Path) -> Result<()> {
    for ancestor in folder.ancestors() {
        ensure!(
            vacant(&ancestor.join(".git"))?,
            "The profile is inside a repository"
        );
    }
    Ok(())
}

fn private(path: &Path) -> Result<()> {
    folder(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata()?;
        // SAFETY: getuid takes no arguments and cannot fail.
        let uid = unsafe { libc::getuid() };
        ensure!(
            meta.uid() == uid && meta.mode() & 0o077 == 0,
            "Not a private directory"
        );
    }
    #[cfg(windows)]
    crate::private::verify_directory(path)?;
    Ok(())
}

pub(super) fn ready(profile: &Path) -> Result<()> {
    private(profile)?;
    outside_git(profile)
}

/// Recheck after the person comes back to a draft or an old session.
/// A project can be promoted and git init can then run in its own root.
pub fn check(profile: &Path, path: &str) -> Result<()> {
    #[cfg(unix)]
    if !Path::new(path).starts_with(profile) {
        return Ok(());
    }
    let Some(kind) = area(&wire(profile), path) else {
        return Ok(());
    };
    if kind == Area::Workspaces {
        return super::group::members(profile, path).map(drop);
    }
    check_root(profile, path)
}

pub(super) fn check_root(profile: &Path, path: &str) -> Result<()> {
    let Some(kind) = area(&wire(profile), path) else {
        return Ok(());
    };
    let parent = profile.join(kind.name());
    private(profile)?;
    private(&parent)?;
    private(Path::new(path))?;
    outside_git(&parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "0123456789abcdef";

    #[test]
    fn scratch_is_private_disjoint_and_never_uses_an_existing_directory() {
        let root = tempfile::tempdir().unwrap();
        let profile = crate::Home::at(root.path().join("profile")).unwrap();
        let home = profile.path();
        let first = Area::Scratch.create(home, ID).unwrap();
        let second = Area::Scratch.create(home, "1111111111111111").unwrap();
        assert_ne!(first, second);
        assert!(Path::new(&first).read_dir().unwrap().next().is_none());
        assert_eq!(area(&wire(home), &first), Some(Area::Scratch));
        assert_eq!(area(&wire(home), &format!("{first}/child")), None);
        assert_eq!(area(&wire(home), &format!("{first}0")), None);
        assert!(Area::Scratch.create(home, ID).is_err());
        assert!(Area::Scratch.create(home, "../../main").is_err());
        assert!(Area::Workspaces.create(home, "../../main").is_err());
        check(home, &first).unwrap();
    }

    #[test]
    fn no_private_thread_uses_the_profiles_parent_repository() {
        let root = tempfile::tempdir().unwrap();
        let profile = crate::Home::at(root.path().join("profile")).unwrap();
        let home = profile.path();
        let first = Area::Scratch.create(home, ID).unwrap();
        std::fs::create_dir(root.path().join(".git")).unwrap();
        assert!(check(home, &first).is_err());
        assert!(Area::Scratch.create(home, "1111111111111111").is_err());
        assert!(Area::Workspaces.create(home, "1111111111111111").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_private_parent_or_child_cannot_redirect_a_new_thread() {
        use std::{fs, os::unix::fs::symlink};
        let root = tempfile::tempdir().unwrap();
        let profile = crate::Home::at(root.path().join("profile")).unwrap();
        let other = crate::Home::at(root.path().join("other")).unwrap();
        let home = profile.path();
        let first = Area::Scratch.create(home, ID).unwrap();
        fs::remove_dir(&first).unwrap();
        symlink(other.path(), &first).unwrap();
        assert!(check(home, &first).is_err());
        fs::rename(home.join("scratch"), home.join("old")).unwrap();
        symlink(other.path(), home.join("scratch")).unwrap();
        assert!(Area::Scratch.create(home, ID).is_err());
        assert!(other.path().read_dir().unwrap().next().is_none());
    }
}
