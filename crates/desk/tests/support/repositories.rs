//! A pair of local repositories, isolated from the user’s Git settings.
use std::{fs, path::PathBuf};

pub fn pair(home: &client::Home) -> [PathBuf; 2] {
    let base = home.path().parent().unwrap();
    let paths = [base.join("api"), base.join("pages/site")];
    for path in &paths {
        fs::create_dir_all(path).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            for (key, _) in std::env::vars_os() {
                if key
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("GIT_")
                {
                    cmd.env_remove(key);
                }
            }
            let result = client::background(&mut cmd)
                .current_dir(path)
                .env("HOME", base)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", base.join("empty.gitconfig"))
                .args([
                    "-c",
                    "user.name=Shop",
                    "-c",
                    "user.email=shop@example.test",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "git {args:?}");
        };
        git(&["init", "-b", "main"]);
        fs::write(path.join("stock.txt"), "coffee").unwrap();
        git(&["add", "stock.txt"]);
        git(&["commit", "-m", "Shop"]);
    }
    paths
}
