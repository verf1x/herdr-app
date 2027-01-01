//! Create a separate checkout without changing the branch under a running agent.
use crate::{Home, repo};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Local checkout hooks may run considerably longer than a git status.
pub(crate) const ADD_TIMEOUT: Duration = Duration::from_secs(600);

fn slug(title: &str) -> String {
    let mut plain = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            plain.push(c);
        } else if let Some(n) = "абвгдеёжзийклмнопрстуфхцчшщъыьэюя"
            .chars()
            .position(|v| v == c)
        {
            plain.push_str(
                [
                    "a", "b", "v", "g", "d", "e", "e", "zh", "z", "i", "y", "k", "l", "m", "n",
                    "o", "p", "r", "s", "t", "u", "f", "h", "ts", "ch", "sh", "sch", "", "y", "",
                    "e", "yu", "ya",
                ][n],
            );
        } else {
            plain.push(' ');
        }
    }
    let mut pieces = plain.split_whitespace();
    let mut name = pieces
        .next()
        .unwrap_or("chat")
        .chars()
        .take(32)
        .collect::<String>();
    for piece in pieces {
        if name.len() + piece.len() > 32 {
            break;
        }
        name.push('-');
        name.push_str(piece);
    }
    name
}

pub(crate) fn create(home: &Home, folder: &str, title: &str, from: Option<&str>) -> Result<String> {
    let dir = parent(
        std::env::var_os("HERDR_KIT_WORKTREES").map(PathBuf::from),
        std::env::home_dir(),
        home.path(),
    );
    create_in(&dir, folder, title, from)
}

fn parent(configured: Option<PathBuf>, home: Option<PathBuf>, profile: &Path) -> PathBuf {
    configured
        .filter(|d| !d.as_os_str().is_empty())
        .or_else(|| home.map(|p| p.join("Worktrees")).filter(|p| p.is_dir()))
        .unwrap_or_else(|| profile.join("worktrees"))
}

fn create_in(parent: &Path, folder: &str, title: &str, from: Option<&str>) -> Result<String> {
    let root = Path::new(folder);
    ensure!(root.is_dir(), "The folder is gone: {folder}");
    let git = |args: &[&str]| {
        repo::run(root, args, &[0], Duration::from_secs(30)).map_err(|e| anyhow::anyhow!("{e:?}"))
    };
    let entries = git(&["worktree", "list", "--porcelain", "-z"])
        .with_context(|| format!("{folder} isn't a git repository"))?;
    let paths = entries
        .split('\0')
        .filter_map(|s| s.strip_prefix("worktree "))
        .collect::<Vec<_>>();
    let name = paths
        .first()
        .and_then(|p| Path::new(p).file_name())
        .context("No main checkout")?;
    let branches = git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let (base, branch) = match from {
        Some(b) => {
            ensure!(
                !client::place::worktree::archived_branches(&entries).any(|name| name == b),
                "Restore the archived checkout before using branch {b}"
            );
            let reference = ["heads", "remotes"]
                .map(|kind| format!("refs/{kind}/{b}"))
                .into_iter()
                .find(|full| branches.lines().any(|r| r == full))
                .with_context(|| format!("There is no branch {b}"))?;
            (reference, Some(b.to_string()))
        }
        None => ("HEAD".to_string(), client::place::branch(folder)),
    };
    let hash = git(&["rev-parse", "--verify", &format!("{base}^{{commit}}")])
        .context("The repository has no commits yet")?;
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let disk = std::fs::read_dir(&dir)?
        .flatten()
        .map(|f| f.file_name().to_string_lossy().to_lowercase())
        .collect::<Vec<_>>();
    let names = branches
        .lines()
        .filter_map(|s| s.strip_prefix("refs/heads/"))
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let group = if names.iter().any(|n| n == "chat") {
        "chat-"
    } else {
        "chat/"
    };
    let short = slug(title);
    for n in 1..=99 {
        let leaf = if n == 1 {
            short.clone()
        } else {
            format!("{short}-{n}")
        };
        let candidate = format!("{group}{leaf}");
        let path = client::place::wire(&dir.join(&leaf));
        if disk.contains(&leaf)
            || paths.iter().any(|s| s.eq_ignore_ascii_case(&path))
            || names
                .iter()
                .any(|s| s == &candidate || s.starts_with(&format!("{candidate}/")))
        {
            continue;
        }
        let args = ["worktree", "add", "-b", &candidate, &path, hash.trim()];
        match repo::run(root, &args, &[0], ADD_TIMEOUT) {
            Ok(_) => {
                if let Some(start) = &branch {
                    let _ = git(&["config", &format!("branch.{candidate}.kit-base"), start]);
                }
                return Ok(path);
            }
            // A held lock is another chat taking this name at the same moment.
            Err(talk::Trouble::Says(s))
                if s.contains("already exists")
                    || s.contains("already registered")
                    || s.contains(&format!("{candidate}.lock': File exists")) =>
            {
                continue;
            }
            Err(e) => bail!("Could not create the worktree: {e:?}"),
        }
    }
    bail!("All names for {short} are taken")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};

    #[test]
    fn the_directory_follows_the_kit_override_then_shared_then_private() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let home = Some(temp.path().to_path_buf());
        let shared = temp.path().join("Worktrees");
        let selected = temp.path().join("selected");
        assert_eq!(
            parent(None, home.clone(), &profile),
            profile.join("worktrees")
        );
        fs::create_dir(&shared).unwrap();
        assert_eq!(parent(None, home.clone(), &profile), shared);
        assert_eq!(parent(Some(selected.clone()), home, &profile), selected);
    }

    #[test]
    fn checkout_names_match_kit_for_russian_titles_marks_and_long_words() {
        assert_eq!(
            slug("Почини вход. Ёжик не заходит!"),
            "pochini-vhod-ezhik-ne-zahodit"
        );
        assert_eq!(slug("Счёт и щётка, fix 42"), "schet-i-schetka-fix-42");
        assert_eq!(slug("./?!"), "chat");
        assert_eq!(slug(&"Q".repeat(90)), "q".repeat(32));
        assert_eq!(
            slug("Fix the cart and payment calculator"),
            "fix-the-cart-and-payment"
        );
    }

    fn git(folder: &Path, args: &[&str]) -> String {
        repo::run(folder, args, &[0], Duration::from_secs(30))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn an_archived_checkout_cannot_be_chosen_until_restored() {
        use client::place::worktree;
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let home = Home::at(root.join("profile")).unwrap();
        let shop = root.join("shop");
        let dir = root.join("trees");
        fs::create_dir(&shop).unwrap();
        git(&shop, &["init", "-b", "main"]);
        git(&shop, &["config", "core.hooksPath", "/dev/null"]);
        git(
            &shop,
            &[
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "Shop",
                "--allow-empty",
            ],
        );
        let project = client::place::wire(&shop);
        let path = create_in(&dir, &project, "Cart", None).unwrap();
        let trees = worktree::list(&project).unwrap();
        let linked = &trees[1];
        assert_eq!(linked.path, path);
        let branch = linked.branch.as_ref().unwrap();
        assert!(repo::branches(&shop).unwrap().1.contains(branch));
        worktree::archive(&home, linked, || Ok(())).unwrap();
        fs::create_dir(&path).unwrap();
        let (trees, names) = repo::branches(&shop).unwrap();
        assert_eq!(trees.len(), 1);
        assert!(!names.contains(branch));
        fs::remove_dir(&path).unwrap();
        assert!(create_in(&dir, &project, "Site", Some(branch)).is_err());
        let next = create_in(&dir, &project, "Cart", None).unwrap();
        assert_ne!(next, path);
        worktree::restore(&home, &worktree::saved(&home, &project).unwrap()[0]).unwrap();
        assert!(repo::branches(&shop).unwrap().1.contains(branch));
        assert!(create_in(&dir, &project, "Site", Some(branch)).is_ok());
    }

    #[test]
    fn remote_and_local_bases_and_missing_projects() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("trees");
        let shop = t.path().join("shop");
        let start = |base| create_in(&dir, shop.to_str().unwrap(), "cart", base);
        assert!(start(None).unwrap_err().to_string().contains("gone"));
        fs::create_dir(&shop).unwrap();
        assert!(
            start(None)
                .unwrap_err()
                .to_string()
                .contains("isn't a git repository")
        );
        git(&shop, &["init", "-b", "main"]);
        git(&shop, &["config", "core.hooksPath", "/dev/null"]);
        assert!(start(None).unwrap_err().to_string().contains("no commits"));
        let commit = |subject| {
            git(
                &shop,
                &[
                    "-c",
                    "user.name=Shop",
                    "-c",
                    "user.email=shop@example.com",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-m",
                    subject,
                    "--allow-empty",
                ],
            )
        };
        commit("first");
        git(&shop, &["update-ref", "refs/remotes/origin/old", "HEAD"]);
        let first = git(&shop, &["rev-parse", "HEAD"]);
        commit("second");
        git(&shop, &["branch", "local"]);
        let second = git(&shop, &["rev-parse", "HEAD"]);
        commit("third");
        let head = git(&shop, &["rev-parse", "HEAD"]);
        assert!(
            start(Some("gone"))
                .unwrap_err()
                .to_string()
                .contains("no branch gone")
        );
        assert!(!dir.exists());
        for (base, expected) in [
            (Some("origin/old"), &first),
            (Some("local"), &second),
            (None, &head),
        ] {
            let path = start(base).unwrap();
            assert_eq!(git(Path::new(&path), &["rev-parse", "HEAD"]), *expected);
            let name = git(Path::new(&path), &["branch", "--show-current"]);
            assert_eq!(
                git(&shop, &["config", &format!("branch.{name}.kit-base")]),
                base.unwrap_or("main")
            );
        }
        assert_eq!(git(&shop, &["branch", "--show-current"]), "main");
        assert_eq!(git(&shop, &["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn concurrent_creations_avoid_registered_missing_and_case_insensitive_names() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("trees");
        let shop = t.path().join("shop");
        let create = || create_in(&dir, shop.to_str().unwrap(), "cart", None).unwrap();
        fs::create_dir(&shop).unwrap();
        git(&shop, &["init", "-b", "Chat"]);
        git(&shop, &["config", "core.hooksPath", "/dev/null"]);
        git(
            &shop,
            &[
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "first",
                "--allow-empty",
            ],
        );
        let first = create();
        git(Path::new(&first), &["branch", "-m", "first"]);
        fs::remove_dir_all(&first).unwrap();
        git(&shop, &["branch", "CHAT-Cart-2"]);
        git(&shop, &["branch", "chat-cart-3/fix"]);
        fs::create_dir_all(dir.join("shop/CART-4")).unwrap();
        let mut results = thread::scope(|s| {
            let a = s.spawn(create);
            let b = s.spawn(create);
            [a.join().unwrap(), b.join().unwrap()]
        });
        results.sort();
        assert_eq!(results, [format!("{first}-5"), format!("{first}-6")]);
        assert_eq!(repo::branches(&shop).unwrap().0.len(), 3);
        // Git gives up on a name whose lock another process keeps for 100 ms.
        fs::write(shop.join(".git/refs/heads/chat-cart-7.lock"), "").unwrap();
        assert_eq!(create(), format!("{first}-8"));
    }
}
