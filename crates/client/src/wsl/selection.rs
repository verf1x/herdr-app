//! The installed command, the Windows window and its engine must agree
//! about the machine before opening a project or starting an agent.
use super::distribution;
use crate::Home;
use anyhow::{Context, Result, ensure};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

pub fn marker(home: &Home) -> PathBuf {
    home.path().join("wsl-distribution")
}

pub fn assigned(home: &Home) -> Result<Option<String>> {
    let path = marker(home);
    #[cfg(windows)]
    let opened = crate::private::open_read(&path);
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
    };
    let file = match opened {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        file => file.context("Cannot read the selected WSL distribution")?,
    };
    ensure!(file.metadata()?.is_file(), "Invalid WSL selection");
    let mut name = String::new();
    file.take(1025).read_to_string(&mut name)?;
    ensure!(
        name.len() <= 1024 && distribution(&name),
        "Invalid WSL distribution"
    );
    Ok(Some(name))
}

pub fn check_settings(profile: &Path, selected: Option<&str>) -> Result<()> {
    let data = match std::fs::read_to_string(profile.join("settings.json")) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        data => data?,
    };
    let settings: serde_json::Value = serde_json::from_str(data.trim_start_matches('\u{feff}'))?;
    let Some(choice) = settings.get("wsl").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let configured = choice
        .as_str()
        .context("Expected a WSL name in settings.json")?
        .trim();
    ensure!(
        configured.is_empty() || distribution(configured),
        "Invalid wsl setting in settings.json"
    );
    ensure!(
        configured.is_empty() || selected.is_some_and(|s| s.eq_ignore_ascii_case(configured)),
        "Herdr Desktop selects {}, but settings.json selects {configured}. Change the wsl setting or run herdr-desktop.ps1 wsl \"{configured}\" on an empty profile.",
        selected.unwrap_or("Windows")
    );
    Ok(())
}

pub fn active(home: &Home, profile: &Path) -> Result<Option<String>> {
    let name = assigned(home)?;
    check_settings(profile, name.as_deref())?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_requires_an_explicit_choice_that_agrees_with_the_windows_profile() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let home = Home::at(profile.join("engine"))?;
        assert_eq!(active(&home, profile)?, None);
        let settings = profile.join("settings.json");
        std::fs::write(&settings, "\u{feff}{\"wsl\":\"Shop\"}")?;
        assert!(active(&home, profile).is_err());
        crate::create_private(&marker(&home), b"shop")?;
        assert_eq!(active(&home, profile)?.as_deref(), Some("shop"));
        std::fs::write(&settings, r#"{"wsl":"Site"}"#)?;
        let error = active(&home, profile).unwrap_err().to_string();
        for word in ["Site", "shop", "settings.json", "herdr-desktop.ps1 wsl"] {
            assert!(error.contains(word), "{error}");
        }
        crate::replace_private(&marker(&home), b"../site")?;
        assert!(assigned(&home).is_err());
        Ok(())
    }
}
