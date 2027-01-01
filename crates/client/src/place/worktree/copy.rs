//! User-selected paths are literal and relative to the main checkout. Stage
//! every file first, then move each top-level selection without replacement.
use super::*;
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, OpenOptions};

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Action {
    pub name: String,
    pub command: String,
    pub files: Vec<String>,
}

impl Action {
    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && !self.name.chars().any(char::is_control)
            && !self.command.chars().any(char::is_control)
            && (!self.files.is_empty() || !self.command.trim().is_empty())
            && self.files.iter().enumerate().all(|(i, f)| {
                let p = Path::new(f);
                safe(f)
                    && self.files[..i]
                        .iter()
                        .all(|old| !p.starts_with(old) && !Path::new(old).starts_with(p))
            })
    }
}

fn safe(path: &str) -> bool {
    !path.contains([':', '\\'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && !part.ends_with(['.', ' '])
                && !part.eq_ignore_ascii_case(".git")
                && !part.starts_with(".herdr-worktree-")
                && !part.starts_with(".herdr-prepare-")
        })
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(unix)]
    {
        !meta.is_symlink()
    }
}

fn parent(root: &Dir, path: &Path, create: bool) -> Result<Option<Dir>> {
    let mut at = root.try_clone()?;
    for name in path.parent().context("Expected a relative file")?.iter() {
        match at.symlink_metadata(name) {
            Ok(m) => ensure!(m.is_dir() && ordinary(&m), "Folder redirected"),
            Err(e) if e.kind() == io::ErrorKind::NotFound && create => at.create_dir(name)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        at = at.open_dir(name)?;
    }
    Ok(Some(at))
}

fn source(dir: &Dir, name: &str) -> Result<fs::File> {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = dir.open_with(name, opts.read(true))?.into_std();
    let meta = file.metadata()?;
    ensure!(meta.is_file() && plain(&meta), "Expected a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.nlink() == 1 && meta.mode() & 0o7000 == 0,
            "Special file or hard link"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: this live handle writes to one output record.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(info.nNumberOfLinks == 1, "Cannot prepare a hard link");
    }
    Ok(file)
}

fn copy_file(input: &mut fs::File, dest: &Dir, name: &str) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::io::AsRawFd;
    #[cfg(target_os = "macos")]
    {
        let leaf = std::ffi::CString::new(name)?;
        // SAFETY: both descriptors and the single UTF-8 component outlive
        // the call. APFS creates its own independent, copy-on-write file.
        if unsafe { libc::fclonefileat(input.as_raw_fd(), dest.as_raw_fd(), leaf.as_ptr(), 0) } == 0
        {
            return Ok(());
        }
    }
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        use std::os::unix::fs::MetadataExt;
        opts.mode(input.metadata()?.mode() & 0o700);
    }
    let mut output = dest
        .open_with(name, opts.write(true).create_new(true))?
        .into_std();
    #[cfg(target_os = "linux")]
    // SAFETY: both regular files are open for the duration of FICLONE.
    if unsafe { libc::ioctl(output.as_raw_fd(), libc::FICLONE, input.as_raw_fd()) } == 0 {
        return Ok(());
    }
    io::copy(input, &mut output)?;
    Ok(())
}

fn stage(source_dir: &Dir, dest: &Dir, name: &str, depth: usize) -> Result<()> {
    ensure!(depth < 128 && safe(name), "Invalid worktree source");
    let meta = source_dir.symlink_metadata(name)?;
    ensure!(ordinary(&meta), "Cannot prepare a symbolic link");
    if meta.is_dir() {
        let from = source_dir.open_dir(name)?;
        dest.create_dir(name)?;
        let to = dest.open_dir(name)?;
        for entry in from.entries()? {
            let item = entry?.file_name();
            stage(
                &from,
                &to,
                item.to_str().context("Invalid filename")?,
                depth + 1,
            )?;
        }
        return Ok(());
    }
    ensure!(meta.is_file(), "Expected a regular file or folder");
    let mut input = source(source_dir, name)?;
    let before = input.metadata()?;
    copy_file(&mut input, dest, name)?;
    let after = input.metadata()?;
    ensure!(
        before.len() == after.len()
            && before.modified()? == after.modified()?
            && identity(&input)? == identity(&source(source_dir, name)?)?,
        "The source file changed"
    );
    Ok(())
}

/// Never interpret an action here. Only the terminal opened by the explicit
/// button has the user's command. Closing its dialog cannot launch anything.
pub fn prepare(home: &Home, tree: &Checkout, action: &Action) -> Result<()> {
    ensure!(action.valid(), "Check the command and project paths");
    ensure!(!tree.locked, "This worktree is locked");
    tree.verify()?;
    if action.files.is_empty() {
        return Ok(());
    }
    ensure!(tree.linked(), "Select an unlocked worktree for the copies");
    let _writer = writer(home)?;
    let path = Path::new(&tree.path);
    let temp = tempfile::Builder::new()
        .prefix(".herdr-prepare-")
        .tempdir_in(path)?;
    let staged = Home::at(temp.path().to_path_buf())?;
    let buf = Dir::open_ambient_dir(staged.path(), ambient_authority())?;
    let _owned = temp.keep();
    let result = publish(home, tree, action, &buf);
    let cleanup = buf.remove_open_dir_all();
    result?;
    cleanup?;
    Ok(())
}

fn publish(home: &Home, tree: &Checkout, action: &Action, buf: &Dir) -> Result<()> {
    let path = Path::new(&tree.path);
    let primary = Path::new(&tree.project);
    let src = Dir::open_ambient_dir(primary, ambient_authority())?;
    let dst = Dir::open_ambient_dir(path, ambient_authority())?;
    let profile = PathBuf::from(wire(home.path()));
    ensure!(
        identity(&src.try_clone()?.into_std_file())? == tree.main
            && identity(&dst.try_clone()?.into_std_file())? == tree.tree,
        "The checkout changed"
    );
    for name in &action.files {
        let relative = Path::new(name);
        let from = primary.join(relative);
        ensure!(
            !path.starts_with(&from)
                && !from.starts_with(path)
                && !profile.starts_with(&from)
                && !from.starts_with(&profile),
            "Invalid checkout source"
        );
        let leaf = relative
            .file_name()
            .and_then(|s| s.to_str())
            .context("Expected a file")?;
        if let Some(dir) = parent(&dst, relative, false)? {
            match dir.symlink_metadata(leaf) {
                Ok(_) => bail!("Already exists: {name}"),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        let input = parent(&src, relative, false)?.context("Missing source folder")?;
        let output = parent(buf, relative, true)?.context("Missing staging folder")?;
        stage(&input, &output, leaf, 0).with_context(|| format!("Cannot prepare {name}"))?;
    }
    tree.verify()?;
    for name in &action.files {
        let relative = Path::new(name);
        let leaf = relative.file_name().context("Missing filename")?;
        let from = parent(buf, relative, false)?
            .context("Missing staging folder")?
            .into_std_file();
        let to = parent(&dst, relative, true)?
            .context("Missing destination folder")?
            .into_std_file();
        crate::place::move_new_at(&from, leaf, &to, leaf)
            .with_context(|| format!("Cannot copy {name}"))?;
    }
    Ok(())
}
