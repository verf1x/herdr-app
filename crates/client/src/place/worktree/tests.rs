use super::*;

fn archive(home: &Home, tree: &Checkout) -> Result<()> {
    super::archive(home, tree, || Ok(()))
}

struct Shop {
    _temp: tempfile::TempDir,
    root: PathBuf,
    primary: PathBuf,
    path: PathBuf,
    home: Home,
}

impl Shop {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let primary = root.join("shop");
        let path = root.join("cart tree");
        fs::create_dir(&primary)?;
        fs::create_dir(root.join("no-hooks"))?;
        let home = Home::at(root.join("profile"))?;
        let shop = Self {
            _temp: temp,
            root,
            primary,
            path,
            home,
        };
        shop.git(&shop.primary, &["init", "-b", "main"])?;
        fs::write(shop.primary.join("cart"), b"before")?;
        fs::write(shop.primary.join(".gitignore"), b".env\n")?;
        shop.git(&shop.primary, &["add", "."])?;
        shop.git(&shop.primary, &["commit", "-m", "Shop"])?;
        shop.git(
            &shop.primary,
            &[
                "worktree",
                "add",
                "-b",
                "chat/cart",
                "--",
                &wire(&shop.path),
            ],
        )?;
        Ok(shop)
    }

    fn git(&self, at: &Path, args: &[&str]) -> Result<()> {
        let mut cmd = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                cmd.env_remove(name);
            }
        }
        let output = crate::background(&mut cmd)
            .current_dir(at)
            .env("HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("empty.gitconfig"))
            .args([
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args([
                "-c",
                &format!("core.hooksPath={}", wire(&self.root.join("no-hooks"))),
            ])
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        ensure!(
            output.status.success(),
            "Git {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    fn tree(&self) -> Result<Checkout> {
        let mut checkouts = list(&wire(&self.primary))?;
        ensure!(
            checkouts.len() == 2 && !checkouts[0].linked(),
            "Unexpected worktrees: {checkouts:?}"
        );
        Ok(checkouts.remove(1))
    }

    fn records(&self) -> Result<Vec<Saved>> {
        saved(
            &Home::at(self.home.path().to_path_buf())?,
            &wire(&self.primary),
        )
    }
}

#[test]
fn the_archive_holds_the_branch_index_and_every_local_file_across_a_restart() -> Result<()> {
    let shop = Shop::new()?;
    let path = &shop.path;
    let tree = shop.tree()?;
    let gitdir = &tree.linked.as_ref().unwrap().path;
    fs::write(path.join("cart"), b"staged")?;
    shop.git(path, &["add", "cart"])?;
    fs::write(path.join("cart"), b"unstaged")?;
    fs::write(path.join("new"), b"untracked")?;
    fs::write(path.join(".env"), b"ignored")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("new", path.join("pointer"))?;
    let index = fs::read(gitdir.join("index"))?;
    let head = fs::read(gitdir.join("HEAD"))?;
    archive(&shop.home, &tree)?;
    assert!(!path.exists());
    assert_eq!(list(&tree.project)?.len(), 1);
    let records = shop.records()?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].checkout, tree);
    let location = PathBuf::from(records[0].location().unwrap());
    assert_eq!(fs::read(location.join(".env"))?, b"ignored");
    let other = Home::at(shop.root.join("other"))?;
    assert!(saved(&other, &tree.project)?.is_empty());
    assert!(restore(&other, &records[0]).is_err());
    shop.git(&shop.primary, &["worktree", "prune", "--expire", "now"])?;
    assert!(
        shop.git(
            &shop.primary,
            &["worktree", "add", "--", "../other tree", "chat/cart"]
        )
        .is_err()
    );
    assert!(
        shop.git(&shop.primary, &["branch", "-f", "chat/cart", "main"])
            .is_err()
    );
    fs::create_dir(path)?;
    assert!(restore(&shop.home, &records[0]).is_err());
    assert!(path.read_dir()?.next().is_none());
    fs::remove_dir(path)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("absent", path)?;
        assert!(restore(&shop.home, &records[0]).is_err());
        assert_eq!(fs::read_link(path)?, Path::new("absent"));
        fs::remove_file(path)?;
    }
    restore(&shop.home, &records[0])?;
    assert_eq!(shop.tree()?, tree);
    assert_eq!(fs::read(gitdir.join("index"))?, index);
    assert_eq!(fs::read(gitdir.join("HEAD"))?, head);
    assert_eq!(fs::read(path.join("cart"))?, b"unstaged");
    assert_eq!(fs::read(path.join("new"))?, b"untracked");
    assert_eq!(fs::read(path.join(".env"))?, b"ignored");
    #[cfg(unix)]
    assert_eq!(fs::read_link(path.join("pointer"))?, Path::new("new"));
    assert!(shop.records()?.is_empty());
    assert!(!location.exists());
    assert!(restore(&shop.home, &records[0]).is_err());
    Ok(())
}

#[test]
fn another_lock_an_active_index_or_a_submodule_prevents_archiving() -> Result<()> {
    let shop = Shop::new()?;
    let tree = shop.tree()?;
    let admin = &tree.linked.as_ref().unwrap().path;
    assert!(archive(&shop.home, &list(&tree.project)?[0]).is_err());
    assert!(
        super::archive(&shop.home, &tree, || {
            ensure!(shop.tree()?.locked, "Expected the Git reservation");
            bail!("A terminal is still using this checkout")
        })
        .is_err()
    );
    assert_eq!(shop.tree()?, tree);
    assert!(shop.records()?.is_empty());
    shop.git(
        &shop.primary,
        &[
            "worktree",
            "lock",
            "--reason",
            "another owner",
            "--",
            &tree.path,
        ],
    )?;
    assert!(archive(&shop.home, &tree).is_err());
    assert!(archive(&shop.home, &shop.tree()?).is_err());
    assert_eq!(
        fs::read_to_string(admin.join("locked"))?.trim(),
        "another owner"
    );
    shop.git(&shop.primary, &["worktree", "unlock", "--", &tree.path])?;
    for marker in ["index.lock", "HEAD.lock"] {
        fs::write(admin.join(marker), b"held")?;
        assert!(archive(&shop.home, &tree).is_err());
        assert_eq!(fs::read(admin.join(marker))?, b"held");
        fs::remove_file(admin.join(marker))?;
    }
    fs::write(shop.path.join(".gitmodules"), b"")?;
    assert!(archive(&shop.home, &tree).is_err());
    fs::remove_file(shop.path.join(".gitmodules"))?;
    shop.git(
        &shop.path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},part", tree.head),
        ],
    )?;
    assert!(archive(&shop.home, &tree).is_err());
    assert_eq!(shop.tree()?, tree);
    assert!(shop.records()?.is_empty());
    Ok(())
}

#[test]
fn nested_worktrees_move_outside_the_repository_and_recover_an_interrupted_return() -> Result<()> {
    let shop = Shop::new()?;
    let nested = shop.primary.join("more trees/cart");
    shop.git(
        &shop.primary,
        &["worktree", "add", "-b", "inside", "--", &wire(&nested)],
    )?;
    let tree = list(&wire(&shop.primary))?
        .into_iter()
        .find(|t| t.path == wire(&nested))
        .unwrap();
    fs::write(nested.join(".env"), b"local")?;
    archive(&shop.home, &tree)?;
    let vault = fs::read_dir(&shop.root)?
        .flatten()
        .find(|f| {
            f.file_name()
                .to_string_lossy()
                .starts_with(".herdr-worktree-")
        })
        .unwrap();
    assert!(!vault.path().starts_with(&shop.primary));
    assert!(!nested.exists());
    // Simulate process exit after the reverse rename, before unlocking.
    disk::move_new(&vault.path().join("checkout"), &nested)?;
    let saved = shop.records()?;
    restore(&shop.home, &saved[0])?;
    assert_eq!(fs::read(nested.join(".env"))?, b"local");
    assert!(shop.records()?.is_empty());
    assert!(tree.verify().is_ok());
    Ok(())
}

#[test]
fn changing_the_lock_head_or_index_cannot_restore_an_old_archive() -> Result<()> {
    let shop = Shop::new()?;
    let tree = shop.tree()?;
    let admin = &tree.linked.as_ref().unwrap().path;
    archive(&shop.home, &tree)?;
    let records = shop.records()?;
    let selected = &records[0];
    let lock = admin.join("locked");
    let original_lock = fs::read(&lock)?;
    let elsewhere = admin.join("old");
    fs::rename(&lock, &elsewhere)?;
    fs::write(&lock, original_lock)?;
    assert!(restore(&shop.home, selected).is_err());
    fs::remove_file(&lock)?;
    fs::rename(&elsewhere, &lock)?;
    let vault = fs::read_dir(&shop.root)?
        .flatten()
        .find(|f| {
            f.file_name()
                .to_string_lossy()
                .starts_with(".herdr-worktree-")
        })
        .unwrap();
    let gitfile = vault.path().join("checkout/.git");
    let original = fs::read(&gitfile)?;
    fs::write(&gitfile, b"gitdir: ../other\n")?;
    assert!(restore(&shop.home, selected).is_err());
    assert!(!shop.path.exists());
    fs::write(&gitfile, original)?;
    for (file, value) in [
        ("locked", "another owner\n"),
        ("HEAD", "ref: refs/heads/main\n"),
    ] {
        let path = admin.join(file);
        let ours = fs::read(&path)?;
        fs::write(&path, value)?;
        assert!(restore(&shop.home, selected).is_err());
        assert_eq!(fs::read_to_string(&path)?, value);
        assert!(!shop.path.exists());
        fs::write(&path, ours)?;
    }
    fs::write(admin.join("index.lock"), b"held")?;
    assert!(restore(&shop.home, selected).is_err());
    fs::remove_file(admin.join("index.lock"))?;
    restore(&shop.home, selected)?;
    assert_eq!(shop.tree()?, tree);
    Ok(())
}

fn action(files: &[&str]) -> Action {
    Action {
        name: "Shop".into(),
        command: "echo unexpected > ran".into(),
        files: files.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn prepare_copies_independent_files_and_folders_without_running_any_scripts() -> Result<()> {
    let shop = Shop::new()?;
    let tree = shop.tree()?;
    fs::create_dir_all(shop.primary.join("assets/icons"))?;
    fs::create_dir_all(shop.primary.join("site"))?;
    fs::write(shop.primary.join("assets/icons/cart"), b"original")?;
    fs::write(shop.primary.join("site/sample data"), b"shop")?;
    fs::write(shop.primary.join(".env"), b"local")?;
    fs::write(shop.primary.join(".orca.yaml"), b"setup: echo wrong > ran")?;
    let setup = action(&["assets", "site/sample data", ".env"]);
    assert!(prepare(&shop.home, &list(&tree.project)?[0], &setup).is_err());
    let lock = writer(&shop.home)?;
    assert!(prepare(&shop.home, &tree, &setup).is_err());
    drop(lock);
    assert!(prepare(&shop.home, &tree, &action(&["assets", ".env", "cart"])).is_err());
    assert!(!shop.path.join("assets").exists() && !shop.path.join(".env").exists());
    prepare(&shop.home, &tree, &setup)?;
    assert_eq!(fs::read(shop.path.join(".env"))?, b"local");
    assert_eq!(fs::read(shop.path.join("site/sample data"))?, b"shop");
    assert_eq!(fs::read(shop.path.join("assets/icons/cart"))?, b"original");
    fs::write(shop.path.join("assets/icons/cart"), b"changed")?;
    assert!(prepare(&shop.home, &tree, &setup).is_err());
    assert_eq!(
        fs::read(shop.primary.join("assets/icons/cart"))?,
        b"original"
    );
    assert_eq!(fs::read(shop.path.join("assets/icons/cart"))?, b"changed");
    assert!(!shop.path.join("ran").exists() && !shop.primary.join("ran").exists());
    shop.git(&shop.path, &["switch", "-c", "chat/other"])?;
    assert!(prepare(&shop.home, &tree, &action(&[])).is_err());
    assert!(archive(&shop.home, &tree).is_err());
    Ok(())
}

#[test]
fn only_literal_distinct_paths_under_the_project_are_accepted() {
    for path in [
        "",
        ".",
        "../shop",
        "shop/./cart",
        "shop/../cart",
        ".git/hooks/a",
        "x/.GIT/index",
        "/shop",
        "C:/shop",
        r"shop\cart",
        "file:attr",
        "a\nb",
        "a//b",
        "a/",
        "shop.",
    ] {
        assert!(!action(&[path]).valid(), "{path}");
    }
    assert!(!action(&["a", "a/b"]).valid());
    assert!(!action(&["a/b", "a"]).valid());
    assert!(!action(&["a/b", "a/b"]).valid());
    assert!(action(&[".env", "a/b", "a/c"]).valid());
    assert!(action(&[".herdr-local"]).valid());
    assert!(!action(&[".herdr-prepare-buffer"]).valid());
    assert!(!Action::default().valid());
}

#[cfg(unix)]
#[test]
fn copies_cannot_leave_either_checkout_or_follow_hard_links() -> Result<()> {
    use std::os::unix::fs::symlink;
    let shop = Shop::new()?;
    let tree = shop.tree()?;
    let source = shop.primary.join("assets");
    fs::create_dir(&source)?;
    fs::write(source.join("cart"), b"contents")?;
    let other = shop.root.join("other");
    fs::create_dir(&other)?;
    symlink(&other, shop.path.join("assets"))?;
    assert!(prepare(&shop.home, &tree, &action(&["assets/cart"])).is_err());
    assert!(!other.join("cart").exists());
    fs::remove_file(shop.path.join("assets"))?;
    symlink(&other, source.join("other"))?;
    assert!(prepare(&shop.home, &tree, &action(&["assets"])).is_err());
    assert!(prepare(&shop.home, &tree, &action(&["assets/other/cart"])).is_err());
    assert!(!shop.path.join("assets").exists());
    fs::remove_file(source.join("other"))?;
    fs::hard_link(source.join("cart"), other.join("shared"))?;
    assert!(prepare(&shop.home, &tree, &action(&["assets/cart"])).is_err());
    assert!(!shop.path.join("assets").exists());
    Ok(())
}
