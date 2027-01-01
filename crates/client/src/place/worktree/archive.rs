//! Keep the entire linked checkout together, including ignored files and
//! uncommitted changes. A Git lock reserves both its branch and its index
//! while the original folder is absent. Never stash, clean or switch.
use super::*;
use disk::{move_new, vacant};
use std::io::Read;
use std::time::SystemTime;

const PREFIX: &str = ".herdr-worktree-";
const LOCK: &str = "Herdr Native archive ";

fn valid(id: &str) -> bool {
    id.len() == 20 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// One NUL-delimited entry from Git's porcelain format. A replaced folder
/// must not bring a reserved checkout back into the branch picker.
pub fn archived(entry: &str) -> bool {
    entry.split('\0').any(|line| {
        line.strip_prefix("locked ")
            .and_then(|v| v.strip_prefix(LOCK))
            .is_some_and(valid)
    })
}

pub fn archived_branches(entries: &str) -> impl Iterator<Item = &str> {
    entries
        .split("\0\0")
        .filter(|entry| archived(entry))
        .filter_map(|entry| {
            entry
                .split('\0')
                .find_map(|s| s.strip_prefix("branch refs/heads/"))
        })
}

/// Never put ignored files where a later "git add ." in the main project
/// could find them. A checkout below the main root moves beside that root.
fn vault_parent(tree: &Checkout) -> Result<&Path> {
    let path = Path::new(&tree.path);
    let root = Path::new(&tree.project);
    let sibling = if path.starts_with(root) { root } else { path };
    sibling.parent().context("Missing archive parent")
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Saved {
    pub checkout: Checkout,
    id: String,
    parent: Identity,
    vault: Identity,
    index: Option<(Identity, u64, SystemTime)>,
    pointer: (Identity, PathBuf),
    reservation: Option<Identity>,
}

impl Saved {
    /// Also available when an external change blocks automatic restore.
    pub fn location(&self) -> Option<String> {
        self.vault().ok().map(|dir| wire(&dir.join("checkout")))
    }

    fn parent(&self) -> Result<&Path> {
        Path::new(&self.checkout.path)
            .parent()
            .context("Missing checkout parent")
    }

    fn reason(&self) -> String {
        format!("{LOCK}{}", self.id)
    }

    fn vault(&self) -> Result<PathBuf> {
        ensure!(valid(&self.id), "Invalid archive id");
        Ok(vault_parent(&self.checkout)?.join(format!("{PREFIX}{}", self.id)))
    }

    fn metadata(&self, home: &Home) -> PathBuf {
        home.path()
            .join("saved-worktrees")
            .join(format!("{}.json", self.id))
    }

    /// Check the Git record even when the checkout itself is put away.
    fn state(&self) -> Result<Row> {
        let project = Path::new(&self.checkout.project);
        ensure!(
            folder(project)? == self.checkout.main && folder(self.parent()?)? == self.parent,
            "The project or worktree parent changed"
        );
        let admin = self
            .checkout
            .linked
            .as_ref()
            .context("Not a linked checkout")?;
        ensure!(
            folder(&admin.path)? == admin.id && admin.path.canonicalize()? == admin.path,
            "Worktree metadata changed"
        );
        let entries = rows(project)?;
        let mut found = entries
            .into_iter()
            .skip(1)
            .filter(|r| wire(&r.folder) == self.checkout.path);
        let row = found
            .next()
            .context("This worktree is no longer registered")?;
        ensure!(
            found.next().is_none(),
            "This worktree has duplicate records"
        );
        Ok(row)
    }

    fn check(&self) -> Result<()> {
        let row = self.state()?;
        ensure!(
            row.lock.as_deref() == Some(&self.reason()),
            "Archive lock changed"
        );
        ensure!(
            self.reservation == Some(self.lock_file()?),
            "The reservation changed"
        );
        ensure!(
            self.checkout.branch == row.branch && self.checkout.head == row.head,
            "The archived branch changed"
        );
        ensure!(
            index(&self.checkout)? == self.index,
            "The archived index changed"
        );
        Ok(())
    }

    fn lock_file(&self) -> Result<Identity> {
        let admin = self
            .checkout
            .linked
            .as_ref()
            .context("Not a linked checkout")?;
        identity(&regular(&admin.path.join("locked"))?)
    }

    fn check_pointer(&self, at: &Path) -> Result<()> {
        let file = at.join(".git");
        let actual = (identity(&regular(&file)?)?, pointer(&file, "gitdir: ")?);
        ensure!(
            actual == self.pointer,
            "The archived worktree pointer changed"
        );
        let dir = Path::new(&self.checkout.path).join(actual.1);
        let admin = self
            .checkout
            .linked
            .as_ref()
            .context("Not a linked checkout")?;
        // A relative pointer is only resolvable at its original location.
        if at == Path::new(&self.checkout.path) || self.pointer.1.is_absolute() {
            ensure!(
                dir.canonicalize()? == admin.path,
                "The worktree changed ownership"
            );
        }
        Ok(())
    }

    fn forget(&self, home: &Home) -> Result<()> {
        let vault = self.vault()?;
        if !vacant(&vault)? {
            ensure!(folder(&vault)? == self.vault, "The archive folder changed");
            fs::remove_dir(&vault)?;
        }
        fs::remove_file(self.metadata(home))?;
        Ok(())
    }

    fn unlock(&self) -> Result<()> {
        let tree = &self.checkout;
        ensure!(
            folder(Path::new(&tree.path))? == tree.tree,
            "The checkout changed"
        );
        self.check_pointer(Path::new(&tree.path))?;
        if let Some(reason) = self.state()?.lock {
            ensure!(reason == self.reason(), "This lock belongs to someone else");
            if let Some(id) = self.reservation {
                ensure!(id == self.lock_file()?, "The reservation changed");
            }
            git(
                Path::new(&tree.project),
                &["worktree", "unlock", "--", &tree.path],
            )?;
        }
        Ok(())
    }
}

fn index(tree: &Checkout) -> Result<Option<(Identity, u64, SystemTime)>> {
    let dir = &tree.linked.as_ref().context("Not a linked checkout")?.path;
    ensure!(
        vacant(&dir.join("index.lock"))? && vacant(&dir.join("HEAD.lock"))?,
        "Git is using this worktree"
    );
    let path = dir.join("index");
    if vacant(&path)? {
        return Ok(None);
    }
    let file = regular(&path)?;
    let meta = file.metadata()?;
    Ok(Some((identity(&file)?, meta.len(), meta.modified()?)))
}

fn load(file: &Path) -> Result<Saved> {
    let mut bytes = Vec::new();
    #[cfg(windows)]
    let input = crate::private::open_read(file)?;
    #[cfg(unix)]
    let input = regular(file)?;
    input.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "Invalid archive record");
    let record: Saved = serde_json::from_slice(&bytes)?;
    record.vault()?;
    ensure!(
        file.file_stem() == Some(record.id.as_ref()),
        "Invalid archive filename"
    );
    Ok(record)
}

fn sync_record(file: &Path) -> Result<()> {
    #[cfg(windows)]
    crate::private::open_rw(file)?.sync_all()?;
    #[cfg(unix)]
    {
        regular(file)?.sync_all()?;
        fs::File::open(file.parent().context("Missing archive record folder")?)?.sync_all()?;
    }
    Ok(())
}

pub fn saved(home: &Home, project: &str) -> Result<Vec<Saved>> {
    let project = wire(&local(project)?);
    let records = home.path().join("saved-worktrees");
    if vacant(&records)? {
        return Ok(vec![]);
    }
    folder(&records)?;
    let mut out = vec![];
    for file in fs::read_dir(records)? {
        let path = file?.path();
        if path.extension().is_some_and(|s| s == "json") {
            let item = load(&path)?;
            if item.checkout.project == project {
                out.push(item);
            }
        }
    }
    out.sort_by(|a, b| a.checkout.path.cmp(&b.checkout.path));
    Ok(out)
}

/// The caller checks local terminals and active conversations with the Git
/// reservation already held. Failed checks release only our own reservation.
pub fn archive(home: &Home, tree: &Checkout, ready: impl FnOnce() -> Result<()>) -> Result<()> {
    ensure!(
        tree.linked() && !tree.locked,
        "Only an unlocked linked checkout can be archived"
    );
    let _writer = writer(home)?;
    tree.verify()?;
    let path = Path::new(&tree.path);
    let root = Path::new(&tree.project);
    ensure!(
        !Path::new(&wire(home.path())).starts_with(path),
        "This worktree contains the Native profile"
    );
    ensure!(
        vacant(&path.join(".gitmodules"))?
            && !git(path, &["ls-files", "--format=%(objectmode)"])?
                .lines()
                .any(|mode| mode == "160000"),
        "This worktree contains submodules"
    );
    let parent = path.parent().context("Missing worktree parent")?;
    let vault = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(20)
        .tempdir_in(vault_parent(tree)?)?;
    let location = Home::at(vault.path().to_path_buf())?;
    let id = location
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(PREFIX))
        .context("Invalid archive id")?
        .to_owned();
    let mut record = Saved {
        checkout: tree.clone(),
        id,
        parent: folder(parent)?,
        vault: folder(location.path())?,
        index: index(tree)?,
        pointer: (
            identity(&regular(&path.join(".git"))?)?,
            pointer(&path.join(".git"), "gitdir: ")?,
        ),
        reservation: None,
    };
    let destination = record.vault()?.join("checkout");
    ensure!(
        destination.parent().map(wire) == Some(wire(location.path())),
        "Invalid archive location"
    );
    let metadata = record.metadata(home);
    // Persist recovery information *before* touching anything in Git.
    crate::create_private(&metadata, &serde_json::to_vec(&record)?)?;
    sync_record(&metadata)?;
    // A temporary-directory destructor must never be able to delete a checkout.
    let _permanent = vault.keep();
    if let Err(e) = git(
        root,
        &[
            "worktree",
            "lock",
            "--reason",
            &record.reason(),
            "--",
            &tree.path,
        ],
    ) {
        record.forget(home)?;
        return Err(e);
    }
    let result = (|| -> Result<()> {
        record.reservation = Some(record.lock_file()?);
        crate::replace_private(&metadata, &serde_json::to_vec(&record)?)?;
        sync_record(&metadata)?;
        ready()?;
        record.check()?;
        record.check_pointer(path)?;
        let mut locked = tree.clone();
        locked.locked = true;
        locked.verify()?;
        ensure!(
            folder(location.path())? == record.vault,
            "The archive folder changed"
        );
        move_new(path, &destination)?;
        Ok(())
    })();
    if result.is_err() && vacant(&destination)? && record.unlock().is_ok() {
        record.forget(home)?;
    }
    super::super::forget(path);
    result
}

pub fn restore(home: &Home, selected: &Saved) -> Result<()> {
    let _writer = writer(home)?;
    let vault = selected.vault()?;
    ensure!(
        &load(&selected.metadata(home))? == selected,
        "The archive changed. Reopen project actions."
    );
    let original = Path::new(&selected.checkout.path);
    let stored = vault.join("checkout");
    if !vacant(&stored)? {
        ensure!(
            folder(&vault)? == selected.vault && folder(&stored)? == selected.checkout.tree,
            "The archive folder changed"
        );
        selected.check_pointer(&stored)?;
        ensure!(vacant(original)?, "The destination already exists");
        selected.check()?;
        move_new(&stored, original)?;
    }
    // A restart after acquiring the lock, or after the reverse rename, can
    // finish here too. A missing archive never grants a right to another lock.
    selected.unlock()?;
    selected.forget(home)?;
    super::super::forget(original);
    Ok(())
}
