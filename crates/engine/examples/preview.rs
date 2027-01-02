//! Entry point of the temporary Mac preview, including Finder relaunches.
//! See scripts/preview-native. Verify the private home and stand-ins before starting the window.
use anyhow::{Context, Result, ensure};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn agents(home: &Path, binary: &Path, prepare: bool) -> Result<()> {
    for profile in agents::Agent::ALL {
        let (sub, name) = match profile.acp() {
            Some(row) => (
                row.dirs
                    .iter()
                    .find_map(|dir| dir.strip_prefix("~/"))
                    .context("no home directory for this profile")?,
                row.bin,
            ),
            None => (".local/bin", profile.id()),
        };
        let dir = home.join(sub);
        let link = dir.join(name);
        if prepare {
            fs::create_dir_all(&dir)?;
            symlink(binary, &link)?;
        }
        ensure!(
            link.canonicalize().ok().as_deref() == Some(binary),
            "missing preview agent: {name}"
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let bin = exe.parent().context("missing MacOS directory")?;
    let root = bin.ancestors().nth(3).context("missing preview home")?;
    let session = root
        .file_name()
        .and_then(|p| p.to_str())
        .and_then(|s| s.strip_prefix("hn-demo."))
        .context("run scripts/preview-native")?;
    ensure!(session.len() == 8 && session.bytes().all(|c| c.is_ascii_alphanumeric()));
    ensure!(root.parent() == Some(Path::new("/tmp").canonicalize()?.as_path()));
    ensure!(
        fs::read_to_string(root.join("session"))? == session,
        "the preview has moved"
    );
    let home = root.join("home");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let prepare = args.first().is_some_and(|s| s == "--prepare");
    agents(&home, &bin.join("stand-in"), prepare)?;
    let mut launch = Command::new(bin.join("window"));
    launch
        .env_clear()
        .env("HOME", &home)
        .env("SHELL", "/bin/sh")
        .env(
            "PATH",
            std::env::join_paths([
                home.join(".local/bin"),
                "/usr/bin".into(),
                "/bin".into(),
                "/usr/sbin".into(),
                "/sbin".into(),
            ])?,
        )
        .env("HERDR_APP_HOME", root.join("profile"))
        .env("HERDR_NATIVE_HOME", root.join("engine"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("HC_SESSION", format!("native-{session}"))
        .env("HERDR_NATIVE_PREVIEW", bin.join("stand-in"))
        .env("STAND_IN_HOME", root.join("agents"))
        .current_dir(home.join("shop"))
        .arg("--native");
    for key in ["LANG", "USER", "LOGNAME", "HERDR_NATIVE_BACKGROUND"] {
        if let Some(value) = std::env::var_os(key) {
            launch.env(key, value);
        }
    }
    if prepare {
        if let Some(profile) = args.get(1) {
            ensure!(Path::new(profile).is_absolute());
            ensure!(
                launch.arg("--import").arg(profile).status()?.success(),
                "profile import failed"
            );
        }
        return Ok(());
    }
    ensure!(launch.status()?.success(), "preview window exited early");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_or_replaced_preview_agent_stops_launch() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("preview-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir)?;
        let dir = dir.canonicalize()?;
        let binary = dir.join("stand-in");
        fs::write(&binary, "")?;
        agents(&dir, &binary, true)?;
        agents(&dir, &binary, false)?;
        let link = dir.join(".local/bin/claude");
        fs::remove_file(&link)?;
        assert!(agents(&dir, &binary, false).is_err());
        fs::write(link, "")?;
        assert!(agents(&dir, &binary, false).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
