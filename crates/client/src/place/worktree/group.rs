//! A new local thread can span explicitly selected repositories. Build
//! linked checkouts in an empty private folder. Never copy loose files,
//! follow repository instructions or remove a partially created checkout.
mod git;
#[cfg(test)]
mod tests;
use super::*;
use space::Area;
use std::io::Read;

const COUNT: std::ops::RangeInclusive<usize> = 2..=8;
const INDEX: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct Plan {
    profile: PathBuf,
    owner: Identity,
    id: String,
    branch: String,
    root: String,
    sources: Vec<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    label: String,
    tree: Checkout,
    git: Identity,
}

/// Report only the paths a confirmed attempt touched. Unknown is distinct
/// from absent when a disk or Git became unavailable during the operation.
#[derive(Debug, Default)]
pub struct Remaining {
    pub root: bool,
    pub entries: Vec<Footprint>,
}

#[derive(Debug)]
pub struct Footprint {
    pub label: String,
    pub files: Option<bool>,
    pub branch: Option<bool>,
    pub registered: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    owner: Identity,
    members: Vec<Checkout>,
}

fn index(root: &Path) -> PathBuf {
    root.with_extension("json")
}

fn label(path: &Path) -> Result<String> {
    let label = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("Name the repository")?;
    ensure!(
        !label.starts_with('.')
            && label.trim() == label
            && label.len() <= 120
            && !label.ends_with('.')
            && label.chars().all(|c| !c.is_control()
                && !matches!(c,'/'|'\\'|':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "Invalid repository name"
    );
    Ok(label.to_owned())
}

fn inspect(path: &Path, branch: &str) -> Result<Source> {
    let text = path.to_str().context("Unsupported repository name")?;
    ensure!(
        path.is_absolute()
            && !wire(path).starts_with("//")
            && !text
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "Expected a local repository"
    );
    let path = local(text)?;
    let owner = folder(&path.join(".git"))?;
    git::settings(&path)?;
    let name = label(&path)?;
    let main = list(&wire(&path))?.remove(0);
    ensure!(
        !main.linked()
            && matches!(main.head.len(), 40 | 64)
            && main.head.bytes().all(|c| c.is_ascii_hexdigit())
            && main.head.bytes().any(|c| c != b'0'),
        "A main checkout with a commit is required"
    );
    ensure!(git::available(&path, branch)?, "Branch already exists");
    git::regular_files(&path, &main.head)?;
    Ok(Source {
        label: name,
        tree: main,
        git: owner,
    })
}

impl Plan {
    pub fn new(profile: &Path, id: &str, paths: &[PathBuf]) -> Result<Self> {
        ensure!(
            COUNT.contains(&paths.len()),
            "Choose two to eight local repositories"
        );
        let root = Area::Workspaces.path(profile, id)?;
        space::ready(profile)?;
        let profile = profile.to_owned();
        let owner = folder(&profile)?;
        let branch = format!("herdr-{id}");
        let mut sources: Vec<Source> = Vec::new();
        for path in paths {
            let item = inspect(path, &branch)?;
            let project = Path::new(&item.tree.project);
            ensure!(
                !project.starts_with(&profile) && !profile.starts_with(project),
                "Profile and repository overlap"
            );
            for previous in &sources {
                let other = Path::new(&previous.tree.project);
                ensure!(
                    item.tree.main != previous.tree.main
                        && item.label.to_lowercase() != previous.label.to_lowercase()
                        && !project.starts_with(other)
                        && !other.starts_with(project),
                    "Choose separate repositories with distinct names"
                );
            }
            sources.push(item);
        }
        Ok(Self {
            profile,
            owner,
            id: id.into(),
            branch,
            root,
            sources,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }
    pub fn branch(&self) -> &str {
        &self.branch
    }
    pub fn sources(&self) -> impl Iterator<Item = (&str, &str)> {
        self.sources
            .iter()
            .map(|s| (s.tree.project.as_str(), s.tree.head.as_str()))
    }

    /// The prompt must describe this exact selection. A changed HEAD,
    /// checkout, Git directory or newly occupied name invalidates the plan.
    pub fn create(&self) -> Result<Vec<String>, Remaining> {
        let mut started = 0;
        let mut made = false;
        self.prepare(&mut made, &mut started).map_err(|_| {
            let entries = self.sources[..started]
                .iter()
                .map(|source| {
                    let path = Path::new(&self.root).join(&source.label);
                    let branch = git::available(Path::new(&source.tree.project), &self.branch)
                        .ok()
                        .map(|free| !free);
                    let registered = rows(Path::new(&source.tree.project)).ok().map(|entries| {
                        entries
                            .iter()
                            .any(|entry| wire(&entry.folder) == wire(&path))
                    });
                    Footprint {
                        label: source.label.clone(),
                        files: disk::vacant(&path).ok().map(|empty| !empty),
                        registered,
                        branch,
                    }
                })
                .collect();
            Remaining {
                root: made,
                entries,
            }
        })
    }

    fn prepare(&self, made: &mut bool, started: &mut usize) -> Result<Vec<String>> {
        let root = Path::new(&self.root);
        space::ready(&self.profile)?;
        ensure!(folder(&self.profile)? == self.owner, "Profile changed");
        let home = Home::at(self.profile.clone())?;
        let _writer = writer(&home)?;
        ensure!(
            disk::vacant(root)? && disk::vacant(&index(root))?,
            "Workspace exists"
        );
        for source in &self.sources {
            let current = inspect(Path::new(&source.tree.project), &self.branch)?;
            ensure!(&current == source, "A repository changed");
        }
        Area::Workspaces.create(&self.profile, &self.id)?;
        *made = true;
        let mut record = Record {
            owner: folder(root)?,
            members: Vec::new(),
        };
        for source in &self.sources {
            let at = Path::new(&source.tree.project);
            let target = root.join(&source.label);
            let path = wire(&target);
            ensure!(
                folder(root)? == record.owner && disk::vacant(&target)?,
                "Workspace changed"
            );
            source.tree.verify()?;
            ensure!(
                folder(&at.join(".git"))? == source.git,
                "Repository changed"
            );
            git::settings(at)?;
            *started += 1;
            // Do not let the source working tree's index or configuration
            // supply a checkout command. Inspect the new context as well.
            git::run(
                at,
                &[
                    "worktree",
                    "add",
                    "--no-track",
                    "--no-checkout",
                    "-b",
                    &self.branch,
                    &path,
                    &source.tree.head,
                ],
            )?;
            let linked = list(&source.tree.project)?
                .into_iter()
                .find(|tree| tree.path == path)
                .context("Missing new worktree")?;
            ensure!(
                linked.linked()
                    && !linked.locked
                    && linked.head == source.tree.head
                    && linked.branch.as_deref() == Some(&self.branch),
                "Unexpected new checkout"
            );
            git::settings(&target)?;
            git::run(&target, &["read-tree", &linked.head])?;
            git::run(&target, &["checkout-index", "--all"])?;
            linked.verify()?;
            record.members.push(linked);
        }
        let bytes = serde_json::to_vec(&record)?;
        ensure!(bytes.len() as u64 <= INDEX, "Workspace index too large");
        crate::create_private(&index(root), &bytes)?;
        members(&self.profile, &self.root)
    }
}

/// The private sibling index is outside the agent's working tree. Verify
/// identities, including Git links in both directions. An ordinary commit
/// or branch switch in an existing member must not invalidate the thread.
pub fn members(profile: &Path, path: &str) -> Result<Vec<String>> {
    ensure!(
        space::area(&wire(profile), path) == Some(Area::Workspaces),
        "Invalid workspace"
    );
    space::check_root(profile, path)?;
    let root = Path::new(path);
    ensure!(
        disk::vacant(&root.join(".git"))?,
        "Unexpected aggregate repository"
    );
    let mut bytes = Vec::new();
    #[cfg(windows)]
    let file = crate::private::open_read(&index(root))?;
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::MetadataExt;
        let file = regular(&index(root))?;
        let meta = file.metadata()?;
        ensure!(
            meta.nlink() == 1
                && meta.mode() & 0o077 == 0
                && meta.uid() == profile.symlink_metadata()?.uid(),
            "Invalid private workspace file"
        );
        file
    };
    file.take(INDEX + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= INDEX, "Invalid workspace index");
    let record: Record = serde_json::from_slice(&bytes)?;
    ensure!(
        COUNT.contains(&record.members.len()) && folder(root)? == record.owner,
        "Workspace changed"
    );
    let mut paths = Vec::with_capacity(record.members.len());
    for tree in record.members {
        let project = Path::new(&tree.project);
        let at = root.join(label(project)?);
        ensure!(
            tree.path == wire(&at)
                && !paths.contains(&tree.path)
                && !tree.project.starts_with("//")
                && wire(project) == tree.project
                && project.is_absolute()
                && folder(&at)? == tree.tree
                && folder(project)? == tree.main,
            "Workspace member changed"
        );
        ensure!(
            Some(admin(&project.canonicalize()?, &at.canonicalize()?)?) == tree.linked,
            "Worktree registration changed"
        );
        paths.push(tree.path);
    }
    Ok(paths)
}
