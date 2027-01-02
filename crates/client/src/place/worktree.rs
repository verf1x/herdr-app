//! Explicit actions in a local project. No command, include list or archive
//! path is read from the checked-out source. Git never switches a branch.
mod archive;
mod copy;
mod disk;
pub mod group;
pub mod space;

use super::wire;
use crate::Home;
use anyhow::{Context, Result, bail, ensure};
pub use archive::{Saved, archive, archived, archived_branches, restore, saved};
pub use copy::{Action, prepare};
use disk::{Identity, folder, identity, plain, regular};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The identities belong to the preview. Neither a replaced project nor a
/// branch that changed under the confirmation can inherit the action.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Checkout {
    pub project: String,
    pub path: String,
    pub branch: Option<String>,
    pub head: String,
    pub locked: bool,
    main: Identity,
    tree: Identity,
    linked: Option<Admin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Admin {
    path: PathBuf,
    id: Identity,
}

impl Checkout {
    pub fn linked(&self) -> bool {
        self.linked.is_some()
    }

    /// Check again after any asynchronous boundary, including the time
    /// taken to prepare the new checkout for a command.
    pub fn verify(&self) -> Result<()> {
        ensure!(
            list(&self.project)?.iter().any(|t| t == self),
            "The checkout changed. Reopen project actions."
        );
        Ok(())
    }
}

fn local(project: &str) -> Result<PathBuf> {
    let path = Path::new(project);
    ensure!(
        path.is_absolute() && !project.chars().any(char::is_control),
        "Expected a local project"
    );
    #[cfg(windows)]
    if let Some(guest) = crate::wsl::current() {
        ensure!(
            guest.paths.from_windows(project).is_some(),
            "The project is outside this WSL distribution"
        );
    }
    folder(path)?;
    Ok(path.canonicalize()?)
}

/// Worktree metadata queries and the lock have no checkout, status, diff,
/// credential or content-filter step. Never let a parent Git invocation
/// redirect them to another index or administrative directory.
fn git(project: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    let output = crate::background(&mut command)
        .current_dir(project)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        bail!(
            "Git: {}",
            reason.trim().chars().take(400).collect::<String>()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

struct Row {
    folder: PathBuf,
    head: String,
    branch: Option<String>,
    lock: Option<String>,
}

fn rows(project: &Path) -> Result<Vec<Row>> {
    let listing = git(project, &["worktree", "list", "--porcelain", "-z"])?;
    let mut rows = vec![];
    for entry in listing.split("\0\0").filter(|s| !s.is_empty()) {
        let item = |prefix| entry.split('\0').find_map(|s| s.strip_prefix(prefix));
        let folder = PathBuf::from(item("worktree ").context("Unknown worktree path")?);
        ensure!(
            folder.is_absolute() && !entry.split('\0').any(|s| s == "bare"),
            "Expected a checked-out project"
        );
        let lock = entry.split('\0').find_map(|s| {
            if s == "locked" {
                Some(String::new())
            } else {
                s.strip_prefix("locked ").map(String::from)
            }
        });
        rows.push(Row {
            folder,
            head: item("HEAD ").context("Missing checkout revision")?.into(),
            branch: item("branch refs/heads/").map(String::from),
            lock,
        });
    }
    let main = rows.first().context("Missing main checkout")?;
    ensure!(
        main.folder.canonicalize()? == project.canonicalize()?,
        "Expected the main checkout"
    );
    Ok(rows)
}

fn pointer(file: &Path, prefix: &str) -> Result<PathBuf> {
    let mut file = regular(file)?;
    ensure!(file.metadata()?.len() <= 8192, "Invalid worktree pointer");
    let mut text = String::new();
    use std::io::Read;
    (&mut file).take(8193).read_to_string(&mut text)?;
    let value = text
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(prefix)
        .context("Invalid worktree pointer")?;
    ensure!(
        text.len() <= 8192 && !value.is_empty() && !value.chars().any(char::is_control),
        "Invalid worktree path"
    );
    Ok(PathBuf::from(value))
}

fn admin(project: &Path, tree: &Path) -> Result<Admin> {
    let git = project.join(".git");
    let owners = git.join("worktrees");
    folder(&owners)?;
    let admin = tree.join(pointer(&tree.join(".git"), "gitdir: ")?);
    let id = folder(&admin)?;
    let admin = admin.canonicalize()?;
    ensure!(
        admin.parent() == Some(owners.as_path()),
        "This worktree belongs to another repository"
    );
    let backlink = admin.join(pointer(&admin.join("gitdir"), "")?);
    ensure!(
        backlink.canonicalize()? == tree.join(".git"),
        "This worktree points elsewhere"
    );
    let common = admin.join(pointer(&admin.join("commondir"), "")?);
    ensure!(
        common.canonicalize()? == git,
        "This checkout has a different common directory"
    );
    Ok(Admin { path: admin, id })
}

pub fn list(project: &str) -> Result<Vec<Checkout>> {
    let project = local(project)?;
    let id = folder(&project)?;
    let mut main = Checkout {
        project: wire(&project),
        path: wire(&project),
        branch: None,
        head: String::new(),
        locked: false,
        main: id,
        tree: id,
        linked: None,
    };
    match fs::symlink_metadata(project.join(".git")) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(vec![main]),
        Err(err) => return Err(err.into()),
        Ok(meta) if !meta.is_dir() || !plain(&meta) => return Ok(vec![main]),
        _ => {}
    }
    let mut entries = rows(&project)?.into_iter();
    let first = entries.next().context("Missing main checkout")?;
    main.branch = first.branch;
    main.head = first.head;
    let mut all = vec![main];
    for row in entries {
        let Ok(tree) = folder(&row.folder) else {
            continue;
        };
        let path = row.folder.canonicalize()?;
        if path == project
            || path.starts_with(project.join(".git"))
            || project.starts_with(&path)
            || wire(&path) != wire(&row.folder)
            || wire(&path).chars().any(char::is_control)
        {
            continue;
        }
        let Ok(linked) = admin(&project, &path) else {
            continue;
        };
        all.push(Checkout {
            project: wire(&project),
            path: wire(&path),
            branch: row.branch,
            head: row.head,
            locked: row.lock.is_some(),
            main: id,
            tree,
            linked: Some(linked),
        });
    }
    Ok(all)
}

/// One writer per profile. No lock is kept by an open dialog.
fn writer(home: &Home) -> Result<crate::home::Writer> {
    let dir = Home::at(home.path().join("saved-worktrees"))?;
    crate::home::Writer::take(dir.open_lock()?).context("Another worktree operation is in progress")
}

#[cfg(test)]
mod tests;
