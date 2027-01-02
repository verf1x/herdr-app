//! The first install is prepared beside the final root. Links to the launcher
//! are ours only if the stored destination matches this exact installation.
#[cfg(windows)]
use crate::windows::{create_entry, links, owned};
use crate::{
    Action, Layout, Phase, Problem, Report, Result, State,
    layout::{BIN, executable},
    network::Network,
    service::{self, Exchange},
};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use talk::wire::Transition;

fn root(home: &Path) -> PathBuf {
    home.join(".local/share/herdr-desktop")
}

#[cfg(unix)]
fn links(home: &Path) -> Vec<(PathBuf, PathBuf)> {
    let dir = root(home);
    let active = dir.join("current");
    let bin = active.join(BIN);
    vec![
        (
            home.join(".local/bin/herdr-desktop"),
            bin.join("herdr-desktop"),
        ),
        (
            dir.join("data/state/agent/bin/kit"),
            bin.join("herdr-native-engine"),
        ),
        #[cfg(target_os = "macos")]
        (
            home.join("Applications").join(crate::layout::APP),
            active.join(crate::layout::APP),
        ),
    ]
}

/// Ordinary user directories can already contain other programs. A failure
/// or removal must never replace them.
#[cfg(unix)]
fn owned(path: &Path, target: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_symlink() && path.read_link()? == target => Ok(true),
        Ok(_) => Err(Problem::Installation),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(unix)]
fn create_entry(path: &Path, target: &Path) -> Result<()> {
    symlink(target, path)?;
    Ok(())
}

// Paths here are assembled from fixed components under a canonical home.
// Check every component before creating a descendant or removing a link.
fn parent(home: &Path, path: &Path, create: bool) -> Result<()> {
    let relative = path
        .parent()
        .and_then(|p| p.strip_prefix(home).ok())
        .ok_or(Problem::Installation)?;
    let mut base = home.to_owned();
    for child in relative {
        base.push(child);
        if create {
            #[cfg(unix)]
            let result = fs::DirBuilder::new().mode(0o700).create(&base);
            #[cfg(windows)]
            let result = fs::create_dir(&base);
            match result {
                Ok(()) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        match base.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {
                #[cfg(windows)]
                crate::windows::plain(&meta)?;
            }
            Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            _ => return Err(Problem::Installation),
        }
    }
    Ok(())
}

#[derive(Default)]
struct Links(Vec<(PathBuf, PathBuf, PathBuf)>);
impl Drop for Links {
    fn drop(&mut self) {
        for (home, path, target) in &self.0 {
            if parent(home, path, false).is_ok() && matches!(owned(path, target), Ok(true)) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

impl Layout {
    pub fn installed(home: &Path) -> Result<Self> {
        let home = home.canonicalize()?;
        let root = root(&home);
        parent(&home, &root, false)?;
        Self::open(&root)
    }

    /// The window only opts in when executed from the managed application.
    pub fn for_window() -> Option<Self> {
        let path = std::env::var_os("HERDR_DESKTOP_INSTALL")?;
        let layout = Self::open(Path::new(&path)).ok()?;
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        let version = exe
            .strip_prefix(layout.versions())
            .ok()?
            .components()
            .next()?
            .as_os_str();
        let exe_here = layout
            .versions()
            .join(version)
            .join(BIN)
            .join(executable("window"));
        if exe != exe_here
            || std::env::var_os("HERDR_NATIVE_HOME").as_deref()
                != Some(layout.data().join("engine").as_os_str())
        {
            return None;
        }
        Some(layout)
    }

    pub fn window(&self) -> Result<Command> {
        let _lock = self.lock()?;
        let state = self.state()?;
        self.recover(&state)?;
        state.installed.ok_or(Problem::Installation)?;
        let mut cmd = Command::new(self.programs()?.join(executable("window")));
        self.environment(&mut cmd)?;
        // Standalone windows also accept no arguments. The integrated host
        // selects the interface from the isolated profile.
        let core = self.selected()?.join("core");
        let binary = core.join(executable("herdr-core"));
        if binary.is_file() {
            let alias = core.join(executable("hc"));
            // Earlier format-2 installations did not create the shell alias.
            if !alias.try_exists()? {
                fs::hard_link(&binary, &alias)?;
            }
            if crate::network::sum(&mut crate::network::regular(&alias)?)?
                != crate::network::sum(&mut crate::network::regular(&binary)?)?
            {
                return Err(Problem::Package);
            }
            let inherited = std::env::var_os("PATH");
            let paths = inherited.iter().flat_map(std::env::split_paths);
            let path = std::env::join_paths(std::iter::once(core.clone()).chain(paths))
                .map_err(|_| Problem::Installation)?;
            let dirs = std::env::join_paths([core]).map_err(|_| Problem::Installation)?;
            cmd.env("HERDR_CORE_DIRS", dirs).env("PATH", path);
        }
        Ok(cmd)
    }

    pub fn install(
        home: &Path,
        tag: Option<String>,
        now: bool,
        file: Option<PathBuf>,
        time: u64,
        progress: impl Fn(Phase),
    ) -> Result<Report> {
        install(
            home,
            Action::Bootstrap { tag, now, file },
            time,
            &progress,
            &Network::default(),
        )
    }

    pub fn remove(&self, home: &Path, all: bool, now: bool) -> Result<()> {
        let home = home.canonicalize()?;
        #[cfg(windows)]
        if std::env::current_exe()?
            .canonicalize()?
            .starts_with(self.path())
        {
            return Err(Problem::Installation);
        }
        if self.path() != root(&home) {
            return Err(Problem::Installation);
        }
        parent(&home, self.path(), false)?;
        let _lock = self.lock()?;
        let state = self.state()?;
        self.recover(&state)?;
        let links = links(&home);
        for (path, target) in &links {
            parent(&home, path, false)?;
            owned(path, target)?;
        }
        // Deleting the journal while a live host is appending to it would
        // orphan the process. Forced removal can keep the data, never lose it.
        let transition = Transition {
            next: None,
            idle: !now || all,
        };
        service::ready(self, transition)?;
        let _guard = Exchange::begin(self, transition)?;
        for (path, target) in links {
            parent(&home, &path, false)?;
            if owned(&path, &target)? {
                fs::remove_file(path)?;
            }
        }
        if all {
            fs::remove_dir_all(self.path())?;
        } else {
            if state.installed.is_some() {
                self.activate(None)?;
            }
            for build in state.installed.iter().chain(&state.backups) {
                let path = self.place(build)?;
                if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    fs::remove_dir_all(path)?;
                }
            }
            Network::clear(&self.updates());
            self.save(&State::default())?;
        }
        Ok(())
    }
}

pub(crate) fn install(
    home: &Path,
    action: Action,
    time: u64,
    progress: &dyn Fn(Phase),
    net: &Network,
) -> Result<Report> {
    let home = home.canonicalize()?;
    let root = root(&home);
    parent(&home, &root, true)?;
    let names = links(&home);
    let first = match root.symlink_metadata() {
        Ok(meta) if meta.is_dir() => false,
        Ok(_) => return Err(Problem::Installation),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => return Err(e.into()),
    };
    // Two first installations would have different staging locks. Protect
    // the short-lived launcher links from the other installer until rename.
    let _first_lock = if first {
        #[cfg(unix)]
        let guard = crate::layout::guard(fs::File::open(root.parent().unwrap())?)?;
        #[cfg(windows)]
        let guard = crate::windows::first_lock(root.parent().unwrap())?;
        if root.symlink_metadata().is_ok() {
            return Err(Problem::Locked);
        }
        Some(guard)
    } else {
        None
    };
    let temp;
    let layout = if first {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        builder.permissions(fs::Permissions::from_mode(0o700));
        temp = Some(
            builder
                .prefix(".native-")
                .tempdir_in(root.parent().unwrap())?,
        );
        #[cfg(windows)]
        client::private::directory(temp.as_ref().unwrap().path())?;
        Layout::create(temp.as_ref().unwrap().path())?
    } else {
        temp = None;
        Layout::open(&root)?
    };
    let guard = layout.lock()?;
    let mut created = Links::default();
    for (path, target) in names {
        let path = if let Ok(rel) = path.strip_prefix(&root) {
            layout.path().join(rel)
        } else {
            path
        };
        parent(&home, &path, true)?;
        if owned(&path, &target)? {
            continue;
        }
        create_entry(&path, &target)?;
        created.0.push((home.clone(), path, target));
    }
    let report = layout.perform_locked(&guard, net, action, time, progress)?;
    if let Some(temp) = temp {
        // Windows cannot move a directory containing an open lock file.
        // The parent lock still excludes a concurrent first installation.
        drop(guard);
        if root.symlink_metadata().is_ok() {
            return Err(Problem::Installation);
        }
        fs::rename(temp.path(), &root)?;
    }
    created.0.clear();
    Ok(report)
}
