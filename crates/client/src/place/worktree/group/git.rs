//! Git plumbing for a confirmed local workspace. No hooks, network
//! protocols, custom filters, submodules, shell, or parent Git environment.
use super::*;
use std::io::Read;
use std::time::{Duration, Instant};

const OUTPUT: u64 = 8 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(60);

/// Limit both the metadata kept for one repo and an unresponsive reader.
/// All calls run off the window and engine threads.
pub(super) fn run(at: &Path, args: &[&str]) -> Result<Vec<u8>> {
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
    let mut job = crate::background(&mut command)
        .current_dir(at)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.protectHFS=true",
            "-c",
            "core.protectNTFS=true",
            "-c",
            "submodule.recurse=false",
            "-c",
            "protocol.allow=never",
            "-c",
            "worktree.guessRemote=false",
            "-c",
            "maintenance.auto=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pipe = job.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(OUTPUT + 1).read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    });
    let started = Instant::now();
    loop {
        match job.try_wait() {
            Ok(Some(status)) => {
                ensure!(
                    status.success(),
                    "Git could not inspect or prepare this checkout"
                );
                break;
            }
            Ok(None) if started.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(8)),
            _ => {
                let _ = job.kill();
                let _ = job.wait();
                bail!("Git did not respond")
            }
        }
    }
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Git output unavailable"))??;
    ensure!(bytes.len() as u64 <= OUTPUT, "Repository listing too large");
    Ok(bytes)
}

pub(super) fn settings(at: &Path) -> Result<()> {
    // Includes can change their meaning in a new branch or a linked tree.
    // Read names only, never repository configuration values.
    let keys = run(
        at,
        &["config", "--no-includes", "--name-only", "--null", "--list"],
    )?;
    for key in std::str::from_utf8(&keys)?.split('\0') {
        let key = key.to_ascii_lowercase();
        ensure!(
            !key.starts_with("filter.")
                && !key.starts_with("include.")
                && !key.starts_with("includeif.")
                && !key.starts_with("core.sparsecheckout")
                && !matches!(key.as_str(), "core.worktree" | "extensions.partialclone"),
            "Unsupported local checkout configuration"
        );
    }
    Ok(())
}

pub(super) fn regular_files(at: &Path, head: &str) -> Result<()> {
    let list = run(at, &["ls-tree", "-r", "-z", "--full-tree", head])?;
    for entry in list.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        ensure!(
            entry.starts_with(b"100644 blob ") || entry.starts_with(b"100755 blob "),
            "Linked files and submodules cannot be checked out here"
        );
    }
    Ok(())
}

pub(super) fn available(at: &Path, branch: &str) -> Result<bool> {
    let refs = run(
        at,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    Ok(refs.is_empty())
}
