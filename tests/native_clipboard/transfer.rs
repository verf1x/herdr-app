//! The hosted Windows clipboard producer and its one WSL consumer must
//! agree on a single directory without accepting arbitrary input paths.
use anyhow::{Context, Result, ensure};
use std::env;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

pub const LIST: &str = "paths.json";
pub const BITMAP: &str = "Из буфера & $HOME.png";

pub fn distribution() -> Result<String> {
    let name = env::var("HERDR_TEST_WSL").context("Missing the test WSL distribution")?;
    ensure!(
        cfg!(target_arch = "x86_64")
            && env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && env::var("RUNNER_OS").as_deref() == Ok("Windows")
            && name.strip_prefix("hn-wsl-").is_some_and(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            }),
        "Expected the disposable Alpine distribution on a GitHub-hosted Windows x64 runner"
    );
    Ok(name)
}

pub fn directory() -> Result<Option<PathBuf>> {
    let Some(path) = env::var_os("HERDR_TEST_WSL_CLIPBOARD") else {
        return Ok(None);
    };
    distribution()?;
    let temp = PathBuf::from(env::var_os("TEMP").context("Missing the test TEMP")?);
    ensure!(
        matches!(temp.components().next(), Some(Component::Prefix(d)) if matches!(d.kind(), Prefix::Disk(_)))
            && temp.is_absolute()
            && temp.file_name().is_some()
            && !temp.components().any(|c| c == Component::ParentDir)
            && env::var_os("TMP").map(PathBuf::from).as_ref() == Some(&temp)
            && env::temp_dir() == temp
            && path == temp.join("clipboard").as_os_str(),
        "Expected the clipboard directory directly below the private TEMP and TMP"
    );
    for parent in temp.ancestors() {
        let meta = parent.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & 0x400 == 0,
            "The clipboard transfer cannot cross a reparse point"
        );
    }
    Ok(Some(path.into()))
}

pub fn originals(dir: &Path) -> [PathBuf; 2] {
    [dir.join("Shop tools.txt"), dir.join("Чай с мятой.png")]
}
