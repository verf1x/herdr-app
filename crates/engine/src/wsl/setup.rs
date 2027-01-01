//! Select a distribution only while no Windows or WSL journal is in use.
use super::Home;
use anyhow::{Context, Result, bail, ensure};
use client::wsl::{Machine, assigned, check_settings, distribution, marker};
use std::path::Path;
use talk::wire::Projects;

pub(super) fn run(args: &[&str]) -> Result<()> {
    ensure!(
        cfg!(windows),
        "Open the Windows command herdr-desktop.ps1 for WSL"
    );
    let profile = std::env::var_os("HERDR_APP_HOME").context("Missing Windows profile")?;
    let selected = configure(&Home::find()?, Path::new(&profile), args, |name| {
        let guest = Machine::connect(name, &[])?;
        Ok(guest
            .paths
            .name()
            .context("Unknown WSL distribution")?
            .into())
    })?;
    match selected {
        Some(name) => println!("Herdr Desktop runs its agents in WSL ({name})."),
        None => println!("Herdr Desktop runs its agents in Windows."),
    }
    Ok(())
}

fn empty(home: &Home) -> Result<bool> {
    if home.first_projects().try_exists()? {
        let list: Projects = serde_json::from_slice(&std::fs::read(home.first_projects())?)?;
        if list != Projects::default() {
            return Ok(false);
        }
    }
    if !home.journal().try_exists()? {
        return Ok(true);
    }
    let journal = crate::journal::Journal::open(&home.journal())?;
    Ok(!journal.has_chats()?
        && journal.fact::<Projects>("projects")?.unwrap_or_default() == Projects::default())
}

struct SelectionLock(std::fs::File);

impl Drop for SelectionLock {
    fn drop(&mut self) {
        // A concurrent fork can still hold a duplicate until exec.
        let _ = self.0.unlock();
    }
}

fn configure(
    home: &Home,
    profile: &Path,
    args: &[&str],
    probe: impl FnOnce(&str) -> Result<String>,
) -> Result<Option<String>> {
    let (to, check) = match args {
        ["--windows"] => (None, false),
        [name] if distribution(name) => (Some(*name), false),
        ["--check", name] if distribution(name) => (Some(*name), true),
        _ => bail!("Expected wsl NAME, wsl --check NAME or wsl --windows"),
    };
    let _locked = if check {
        None
    } else {
        let lock = home.open_lock()?;
        lock.try_lock()
            .context("Close the windows and stop the running engine first")?;
        Some(SelectionLock(lock))
    };
    let previous = assigned(home)?;
    let same = match (&previous, to) {
        (Some(old), Some(name)) => old.eq_ignore_ascii_case(name),
        (None, None) => true,
        _ => false,
    };
    if check && !same {
        let selected = previous.as_deref().unwrap_or("Windows");
        let here = to.expect("check requires a distribution");
        bail!(
            "Herdr Desktop uses {selected}, but this is {here}. In Windows choose herdr-desktop.ps1 wsl \"{here}\" on an empty profile."
        );
    }
    check_settings(profile, to)?;
    if !same {
        ensure!(
            empty(home)?,
            "The profile already has chats or projects. Keep its current machine and use an empty profile."
        );
    }
    let next = to.map(probe).transpose()?;
    if !same {
        if let Some(name) = &next {
            client::replace_private(&marker(home), name.as_bytes())?;
        } else {
            std::fs::remove_file(marker(home))?;
        }
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn wsl_switch_checks_both_names_conflicts_running_agents_and_existing_projects() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = Home::at(root.path().join("engine"))?;
        let set = |args: &[&str]| configure(&home, root.path(), args, |name| Ok(name.into()));
        let no = set(&["--check", "Shop"]).unwrap_err().to_string();
        assert!(
            no.contains("Windows") && no.contains("Shop") && no.contains("herdr-desktop.ps1 wsl")
        );
        assert!(!marker(&home).exists());
        assert_eq!(set(&["Shop"])?.as_deref(), Some("Shop"));
        let error = set(&["--check", "Site"]).unwrap_err().to_string();
        assert!(
            error.contains("Shop")
                && error.contains("Site")
                && error.contains("herdr-desktop.ps1 wsl")
        );
        let lock = home.open_lock()?;
        lock.try_lock()?;
        assert!(set(&["--check", "shop"]).is_ok());
        assert!(set(&["--windows"]).is_err());
        lock.unlock()?;
        drop(lock);
        let settings = root.path().join("settings.json");
        fs::write(&settings, r#"{"wsl":"Site"}"#)?;
        assert!(set(&["--check", "Shop"]).is_err());
        fs::remove_file(settings)?;
        assert!(configure(&home, root.path(), &["Site"], |_| bail!("not installed")).is_err());
        assert_eq!(assigned(&home)?.as_deref(), Some("Shop"));
        assert_eq!(set(&["--windows"])?, None);
        let journal = crate::journal::Journal::open(&home.journal())?;
        drop(journal);
        set(&["Shop"])?;
        let journal = crate::journal::Journal::open(&home.journal())?;
        journal.learn(
            "projects",
            &Projects {
                pinned: vec!["C:/shop".into()],
                ..Default::default()
            },
        )?;
        drop(journal);
        assert!(set(&["--windows"]).is_err() && set(&["Site"]).is_err());
        assert_eq!(assigned(&home)?.as_deref(), Some("Shop"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wsl_connect_finds_the_windows_command_under_a_unicode_profile() -> Result<()> {
        use std::process::Command;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let launch = root.join("Чай с мятой/.local/bin/herdr-desktop.ps1");
        fs::create_dir_all(launch.parent().unwrap())?;
        let shell = |name, contents: &str| {
            let body = format!("#!/bin/sh\nset -eu\n{contents}\n");
            crate::test_script::write(&root.join(name), &body);
        };
        shell(
            "powershell.exe",
            r#"
[ "$1" = -NoProfile ] && [ "$2" = -NonInteractive ] || exit 1
if IFS= read -r line; then echo 'PowerShell consumed script input' >&2; exit 1; fi
case "$3" in
  -Command) printf '%s' 'C:\Users\Чай с мятой' ;;
  -File)
    [ "$#" = 7 ] && [ "$4" = 'C:\Users\Чай с мятой\.local\bin\herdr-desktop.ps1' ] || exit 1
    [ "$5" = wsl ] && [ "$6" = --check ] && [ "$7" = 'Shop Linux' ] || exit 1
    printf '%s' "$7" ;;
  *) exit 1 ;;
esac
"#,
        );
        shell(
            "wslpath",
            r#"
[ "$1" = -a ] && [ "$2" = -u ] && [ "$3" = 'C:\Users\Чай с мятой\.local\bin\herdr-desktop.ps1' ] || exit 1
printf '%s' "$HOME/Чай с мятой/.local/bin/herdr-desktop.ps1"
"#,
        );
        let mut command = Command::new("/bin/sh");
        command
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../scripts/connect-native-wsl"
            ))
            .env_clear()
            .env("HOME", root)
            .env("PATH", root)
            .env("WSL_DISTRO_NAME", "Shop Linux");
        let absent = command.output()?;
        assert!(
            !absent.status.success()
                && String::from_utf8_lossy(&absent.stderr).contains("same user")
        );
        fs::write(launch, "")?;
        let ready = command.output()?;
        assert!(ready.status.success(), "{ready:?}");
        assert_eq!(ready.stdout, b"Shop Linux");
        // Interop can drain the script pipe even for -NonInteractive.
        // Leave the next line available to the invoking shell.
        let input = fs::File::open(root.join("wslpath"))?;
        let guarded = command.stdin(input).output()?;
        assert!(guarded.status.success(), "{guarded:?}");
        assert_eq!(guarded.stdout, b"Shop Linux");
        Ok(())
    }
}
