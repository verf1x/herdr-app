use super::*;

const ID: &str = "0123456789abcdef";

struct Pair {
    _temp: tempfile::TempDir,
    home: Home,
    paths: [PathBuf; 2],
}

impl Pair {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let home = Home::at(root.join("profile"))?;
        let paths = [root.join("shop API"), root.join("сайт")];
        for path in &paths {
            fs::create_dir(path)?;
            git::run(path, &["init", "-b", "main"])?;
            git::run(path, &["config", "user.name", "Shop"])?;
            git::run(path, &["config", "user.email", "shop@example.test"])?;
            fs::write(path.join("stock.txt"), "coffee")?;
            git::run(path, &["add", "stock.txt"])?;
            git::run(path, &["commit", "-m", "Shop"])?;
        }
        Ok(Self {
            _temp: temp,
            home,
            paths,
        })
    }

    fn plan(&self) -> Result<Plan> {
        Plan::new(self.home.path(), ID, &self.paths)
    }
}

#[test]
fn the_same_branch_in_two_repositories_starts_at_each_head_and_leaves_the_original_index_alone()
-> Result<()> {
    let pair = Pair::new()?;
    let [api, site] = &pair.paths;
    fs::write(site.join("page"), "cart")?;
    git::run(site, &["add", "page"])?;
    git::run(site, &["commit", "-m", "Site"])?;
    fs::write(api.join("stock.txt"), "staged")?;
    git::run(api, &["add", "stock.txt"])?;
    fs::write(api.join("stock.txt"), "in progress")?;
    fs::write(api.join("private"), "loose")?;
    let old_index = fs::read(api.join(".git/index"))?;
    let plan = pair.plan()?;
    let heads: Vec<_> = plan.sources().map(|(_, h)| h.to_owned()).collect();
    assert_ne!(heads[0], heads[1]);
    assert!(!Path::new(plan.root()).exists());
    let paths = plan.create().unwrap();
    assert_eq!(paths.len(), 2);
    assert_eq!(members(pair.home.path(), plan.root())?, paths);
    space::check(pair.home.path(), plan.root())?;
    for (i, p) in paths.iter().enumerate() {
        let path = Path::new(p);
        assert!(path.starts_with(plan.root()));
        assert_eq!(fs::read_to_string(path.join("stock.txt"))?, "coffee");
        assert!(!path.join("private").exists());
        assert_eq!(
            git::run(path, &["branch", "--show-current"])?,
            format!("{}\n", plan.branch()).as_bytes()
        );
        assert_eq!(
            git::run(path, &["rev-parse", "HEAD"])?,
            format!("{}\n", heads[i]).as_bytes()
        );
        assert_eq!(
            git::run(&pair.paths[i], &["branch", "--show-current"])?,
            b"main\n"
        );
        assert!(git::run(path, &["status", "--porcelain"])?.is_empty());
    }
    assert_eq!(fs::read(api.join(".git/index"))?, old_index);
    assert_eq!(fs::read_to_string(api.join("stock.txt"))?, "in progress");
    let site = Path::new(&paths[1]);
    fs::write(site.join("page"), "paid")?;
    git::run(site, &["commit", "-am", "Paid"])?;
    assert_eq!(members(pair.home.path(), plan.root())?, paths);
    assert!(pair.plan().is_err());
    Ok(())
}

#[test]
fn a_new_commit_or_occupied_destination_cancels_the_confirmed_plan() -> Result<()> {
    let pair = Pair::new()?;
    let first = pair.plan()?;
    let second = &pair.paths[1];
    fs::write(second.join("stock.txt"), "new")?;
    git::run(second, &["commit", "-am", "Other"])?;
    let left = first.create().unwrap_err();
    assert!(!left.root && left.entries.is_empty());
    assert!(git::available(&pair.paths[0], first.branch())?);
    let next = pair.plan()?;
    fs::create_dir_all(next.root())?;
    let own = Path::new(next.root()).join("keep");
    fs::write(&own, "mine")?;
    assert!(!next.create().unwrap_err().root);
    assert_eq!(fs::read_to_string(own)?, "mine");
    Ok(())
}

#[test]
fn a_late_git_lock_reports_the_completed_worktree_and_leaves_it_on_disk() -> Result<()> {
    let pair = Pair::new()?;
    let plan = pair.plan()?;
    let lock = pair.paths[1]
        .join(".git/refs/heads")
        .join(format!("{}.lock", plan.branch()));
    fs::write(&lock, "occupied")?;
    let left = plan.create().unwrap_err();
    assert!(left.root);
    assert_eq!(left.entries.len(), 2);
    let first = &left.entries[0];
    assert_eq!(
        (first.files, first.branch, first.registered),
        (Some(true), Some(true), Some(true))
    );
    assert_eq!(left.entries[1].branch, Some(false));
    assert_eq!(
        fs::read_to_string(Path::new(plan.root()).join("shop API/stock.txt"))?,
        "coffee"
    );
    assert_eq!(fs::read_to_string(lock)?, "occupied");
    assert!(members(pair.home.path(), plan.root()).is_err());
    Ok(())
}

#[test]
fn a_workspace_never_checks_out_a_repository_filter_a_gitlink_or_duplicate_destinations()
-> Result<()> {
    let pair = Pair::new()?;
    let [api, site] = &pair.paths;
    let home = pair.home.path();
    assert!(Plan::new(home, ID, &[]).is_err());
    assert!(Plan::new(home, ID, &[api.clone(), api.clone()]).is_err());
    let same = site.parent().unwrap().join("other/shop API");
    fs::create_dir_all(same.parent().unwrap())?;
    fs::rename(site, &same)?;
    assert!(Plan::new(home, ID, &[api.clone(), same.clone()]).is_err());
    fs::rename(&same, site)?;
    git::run(api, &["config", "filter.shop.smudge", "false"])?;
    assert!(pair.plan().is_err());
    git::run(api, &["config", "--unset", "filter.shop.smudge"])?;
    let hash = String::from_utf8(git::run(api, &["rev-parse", "HEAD"])?)?;
    git::run(
        api,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},linked", hash.trim()),
        ],
    )?;
    git::run(api, &["commit", "-m", "Linked"])?;
    assert!(pair.plan().is_err());
    assert!(!home.join("workspaces").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_repository_hook_never_runs_and_a_replaced_member_blocks_the_group() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let pair = Pair::new()?;
    let path = pair.paths[0].join(".git/hooks/post-checkout");
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(&path, "#!/bin/sh\ntouch hook-ran\n")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    let plan = pair.plan()?;
    let paths = plan.create().unwrap();
    assert!(!Path::new(&paths[0]).join("hook-ran").exists());
    assert!(!pair.paths[0].join("hook-ran").exists());
    fs::rename(&paths[0], Path::new(plan.root()).join("retained"))?;
    symlink(&pair.paths[0], &paths[0])?;
    assert!(members(pair.home.path(), plan.root()).is_err());
    assert!(space::check(pair.home.path(), plan.root()).is_err());
    Ok(())
}
