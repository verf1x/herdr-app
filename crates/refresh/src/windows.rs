//! Windows may keep the image of a running program mapped indefinitely.
//! Only the digest in "current" changes. Never rename an active executable
//! or require elevation, developer mode or the right to create symlinks.
use crate::layout::{self, Guard, directory};
use crate::{Build, Layout, Problem, Result};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
};

impl Layout {
    pub(crate) fn selected(&self) -> Result<PathBuf> {
        let mut digest = String::new();
        client::private::open_read(&self.active())?
            .take(65)
            .read_to_string(&mut digest)?;
        if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Problem::Installation);
        }
        let path = self.versions().join(digest);
        directory(&path)?;
        Ok(path)
    }

    pub(crate) fn points_to(&self, build: Option<&Build>) -> Result<()> {
        match build {
            Some(build) if self.selected()? == self.place(build)? => Ok(()),
            None if matches!(self.active().symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound) => {
                Ok(())
            }
            _ => Err(Problem::Installation),
        }
    }

    pub(crate) fn activate(&self, build: Option<&Build>) -> Result<()> {
        if let Some(build) = build {
            directory(&self.place(build)?)?;
            client::replace_private(&self.active(), build.digest.as_bytes())?;
        } else if self.active().symlink_metadata().is_ok() {
            self.selected()?;
            fs::remove_file(self.active())?;
        }
        Ok(())
    }
}

pub(super) fn plain(metadata: &Metadata) -> Result<()> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Problem::Installation);
    }
    Ok(())
}

// Local ZIPs may come from Downloads, outside a private directory. Read
// through the checked handle, then verify the private copy.
pub(super) fn regular(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    plain(&file.metadata()?)?;
    Ok(file)
}

pub(super) fn first_lock(parent: &Path) -> Result<Guard> {
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent.join(".herdr-desktop-install.lock"))
        .map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                Problem::Locked
            } else {
                Problem::Storage
            }
        })?;
    layout::guard(file)
}

pub(super) fn check_environment(command: &mut Command, home: &Path) -> Result<()> {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(Problem::Startup)?;
    command
        .env("SystemRoot", &root)
        .env("WINDIR", &root)
        .env("PATH", root.join("System32"))
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home.join("Local"))
        .env("APPDATA", home.join("Roaming"))
        .env("TEMP", home)
        .env("TMP", home);
    Ok(())
}

// Fixed entry points contain no home path or other interpolated text.
// Their exact bytes identify them during reinstallation and removal.
pub(super) fn links(home: &Path) -> Vec<(PathBuf, PathBuf)> {
    vec![
        (
            home.join(".local/bin/herdr-desktop.ps1"),
            "herdr-desktop".into(),
        ),
        (
            home.join(".local/share/herdr-desktop/data/state/agent/bin/kit.ps1"),
            "kit".into(),
        ),
    ]
}

fn script(target: &Path) -> Result<&'static [u8]> {
    match target.to_str() {
        Some("herdr-desktop") => Ok(include_bytes!("windows/launch.ps1")),
        Some("kit") => Ok(include_bytes!("windows/kit.ps1")),
        _ => Err(Problem::Installation),
    }
}

pub(super) fn owned(path: &Path, target: &Path) -> Result<bool> {
    let expected = script(target)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Ok(m) if m.is_file() && m.len() == expected.len() as u64 => {
            let mut actual = Vec::new();
            client::private::open_read(path)?
                .take(m.len() + 1)
                .read_to_end(&mut actual)?;
            if actual != expected {
                return Err(Problem::Installation);
            }
            Ok(true)
        }
        _ => Err(Problem::Installation),
    }
}

pub(super) fn create_entry(path: &Path, target: &Path) -> Result<()> {
    client::create_private(path, script(target)?)?;
    Ok(())
}

#[cfg(test)]
mod tests;
