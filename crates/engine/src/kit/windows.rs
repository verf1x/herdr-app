//! Use executable aliases, not command scripts that reinterpret an agent's
//! arguments. Hard links need no Developer Mode or symlink privilege.
use super::{Result, viewer};
use anyhow::ensure;
use client::private;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

type Id = (u64, u64);

fn identity(path: &Path) -> io::Result<Id> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    private::identity(&File::open(path)?)
}

pub(super) fn same(a: &Path, b: &Path) -> bool {
    identity(a).is_ok_and(|id| identity(b).is_ok_and(|other| other == id))
}

pub(super) fn install(dir: &Path, exe: &Path) -> Result<()> {
    private::directory(dir)?;
    let source = identity(exe)?;
    let marker = dir.join(".aliases");
    let known: BTreeSet<Id> = match private::open_read(&marker) {
        Ok(file) => serde_json::from_reader(file)?,
        Err(error) if error.kind() == ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => return Err(error.into()),
    };
    let mut existing = BTreeSet::new();
    let mut missing = vec![];
    for name in std::iter::once("kit").chain(viewer::NAMES.iter().copied()) {
        let path = dir.join(format!("{name}.exe"));
        match identity(&path) {
            Ok(id) if id == source => continue,
            Ok(id) => {
                ensure!(known.contains(&id), "Already in use: {}", path.display());
                existing.insert(id);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        missing.push(path);
    }
    if missing.is_empty() {
        return Ok(());
    }

    let stage = tempfile::tempdir_in(dir)?;
    let template = stage.path().join("engine.exe");
    if fs::hard_link(exe, &template).is_err() {
        // The profile can be on another drive. Keep a single local copy.
        let mut output = private::open_rw(&template)?;
        io::copy(&mut File::open(exe)?, &mut output)?;
    }
    let id = identity(&template)?;
    // A restart in the middle of renaming must recognize both generations.
    existing.insert(id);
    client::replace_private(&marker, &serde_json::to_vec(&existing)?)?;
    for path in missing {
        let next = stage.path().join("next.exe");
        fs::hard_link(&template, &next)?;
        fs::rename(next, path)?;
    }
    if existing.len() > 1 {
        client::replace_private(&marker, &serde_json::to_vec(&[id])?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_aliases_follow_updates_but_never_replace_an_unrelated_program() -> Result<()> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("bin");
        let alias = bin.join("kit.exe");
        let first = root.path().join("shop.exe");
        let second = root.path().join("site.exe");
        fs::write(&first, b"old")?;
        fs::write(&second, b"new")?;
        install(&bin, &first)?;
        assert!(same(&first, &alias));
        install(&bin, &second)?;
        assert!(same(&alias, &second) && same(&alias, &bin.join("code.exe")));
        fs::remove_file(&alias)?;
        fs::write(&alias, b"keep")?;
        assert!(install(&bin, &first).is_err());
        assert_eq!(fs::read(alias)?, b"keep");
        Ok(())
    }
}
