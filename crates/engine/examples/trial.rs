//! Entry point of scripts/try-native's disposable macOS bundle.
//! Real CLI programs, a new HOME, and no credentials from the launching shell.
#[path = "trial/sessions.rs"]
mod sessions;

use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

fn check(root: &Path) -> Result<&str> {
    let id = root
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("hn-trial."))
        .context("run scripts/try-native")?;
    ensure!(
        id.len() == 8 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid trial directory"
    );
    ensure!(
        root.parent() == Some(Path::new("/tmp").canonicalize()?.as_path()),
        "the trial has moved"
    );
    let metadata = root.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0,
        "expected a private directory"
    );
    let session = sessions::regular(&root.join("session"))?;
    let mut name = String::new();
    use std::io::Read;
    session.take(9).read_to_string(&mut name)?;
    ensure!(name == id, "the trial has moved");
    for name in [
        "home",
        "home/.local",
        "home/.local/bin",
        "profile",
        "engine",
        "state",
    ] {
        ensure!(
            root.join(name).symlink_metadata()?.is_dir(),
            "missing or redirected {name}"
        );
    }
    Ok(id)
}

fn binary(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::home_dir()?;
    let own = [
        ".local/bin",
        ".bun/bin",
        ".volta/bin",
        ".npm-global/bin",
        ".cargo/bin",
    ];
    let paths = own
        .iter()
        .map(|d| home.join(d))
        .chain(std::env::split_paths(&path));
    paths
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|f| {
            f.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn programs(root: &Path) -> Result<()> {
    // Finder has a minimal PATH. Link the requested executables rather
    // than passing the build shell's entire search path to the window.
    let bins = root.join("home/.local/bin");
    let profiles = agents::Agent::ALL
        .into_iter()
        .map(|a| a.acp().map_or(a.id(), |p| p.bin));
    let names = profiles
        .chain([
            "hc", "node", "bun", "deno", "uv", "uvx", "npm", "npx", "gh", "skl", "task-kit",
            "wiki-kit",
        ])
        .collect::<std::collections::BTreeSet<_>>();
    for name in names {
        if let Some(path) = binary(name) {
            symlink(path, bins.join(name))?;
        }
    }
    Ok(())
}

// Task Kit locates the thread command relative to HERDR_KIT_STATE.
// Keep it local to this bundle, including for commands issued by a panel.
fn panel_command(root: &Path, bin: &Path) -> Result<()> {
    check(root)?;
    let dir = root.join("state/agent");
    fs::create_dir(&dir)?;
    fs::create_dir(dir.join("bin"))?;
    symlink(bin.join("herdr-native-engine"), dir.join("bin/kit"))?;
    Ok(())
}

fn check_panel_command(root: &Path, bin: &Path) -> Result<()> {
    for name in ["state/agent", "state/agent/bin"] {
        ensure!(
            root.join(name).symlink_metadata()?.is_dir(),
            "missing or redirected {name}"
        );
    }
    ensure!(
        fs::read_link(root.join("state/agent/bin/kit"))? == bin.join("herdr-native-engine"),
        "missing or redirected trial command"
    );
    Ok(())
}

fn launch(root: &Path, bin: &Path, engine: bool) -> Result<Command> {
    let id = check(root)?;
    let home = root.join("home");
    let path = std::env::join_paths([
        home.join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
        "/usr/sbin".into(),
        "/sbin".into(),
    ])?;
    let mut cmd = Command::new(bin.join(if engine {
        "herdr-native-engine"
    } else {
        "window"
    }));
    cmd.env_clear()
        .env("HOME", &home)
        .env("SHELL", "/bin/zsh")
        .env("PATH", path)
        .env("HERDR_APP_HOME", root.join("profile"))
        .env("HERDR_NATIVE_HOME", root.join("engine"))
        .env("HERDR_KIT_STATE", root.join("state"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", root.join("state"))
        // Core repeats the session name in the path, including a suffix for
        // its temporary socket. macOS resolves /tmp through /private/tmp.
        .env("HC_SESSION", format!("native-{id}"))
        .env("HERDR_CORE_SESSION", format!("native-{id}"))
        .current_dir(&home);
    for key in ["LANG", "USER", "LOGNAME", "HERDR_NATIVE_BACKGROUND"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    // A previous opening may have created an empty journal. A trial
    // remains a trial on relaunch. Only explicit actions can start probes.
    cmd.env("HERDR_NATIVE_DEFER_PROBES", "1");
    if !engine {
        cmd.arg("--native");
    }
    Ok(cmd)
}

fn panel(root: &Path, window: &Command, name: &std::ffi::OsStr, off: bool) -> Result<Command> {
    let program = match name.to_str() {
        Some("tasks") => "task-kit",
        Some("knowledge") => "wiki-kit",
        Some("skills") => "skl",
        _ => bail!("choose tasks, knowledge or skills"),
    };
    let path = root.join("home/.local/bin").join(program);
    ensure!(path.is_file(), "{program} is not available in this trial");
    let layouts = root.join("profile/layouts");
    ensure!(
        layouts.symlink_metadata().is_ok_and(|m| m.is_dir())
            && sessions::regular(&layouts.join("kit.json")).is_ok(),
        "expected the trial layout before adding panels"
    );
    let mut command = Command::new(path);
    command
        .env_clear()
        .envs(window.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .current_dir(root.join("home"))
        .arg("herdr");
    if off {
        command.arg("off");
    }
    if program == "skl" {
        command.arg("--apply");
    }
    Ok(command)
}

fn main() -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let bin = exe.parent().context("missing MacOS directory")?;
    let root = bin.ancestors().nth(3).context("missing private trial")?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    run(root, bin, &args)
}

fn run(root: &Path, bin: &Path, args: &[std::ffi::OsString]) -> Result<()> {
    let mut window = launch(root, bin, false)?;
    match args {
        [op, rest @ ..]
            if (op == "--prepare" && rest.len() <= 1)
                || ((op == "--prepare-projects" || op == "--prepare-sessions")
                    && rest.len() == 1) =>
        {
            programs(root)?;
            panel_command(root, bin)?;
            if let Some(profile) = rest.first() {
                ensure!(Path::new(profile).is_absolute(), "expected absolute path");
                ensure!(
                    window
                        .arg(if op != "--prepare" {
                            "--import-projects"
                        } else {
                            "--import"
                        })
                        .arg(profile)
                        .status()?
                        .success(),
                    "profile import failed"
                );
                if op == "--prepare-sessions" {
                    let source = std::env::home_dir().context("missing home")?;
                    let target = client::Home::at(root.join("engine"))?;
                    let total = sessions::import(&source, Path::new(profile), &target)?;
                    println!(
                        "Read-only Kit snapshot: {} threads, {} with messages, {} open",
                        total.rows, total.loaded, total.open
                    );
                }
            }
        }
        [op, name, rest @ ..] if op == "--panel" && (rest.is_empty() || rest == ["off"]) => {
            check_panel_command(root, bin)?;
            let mut action = panel(root, &window, name, !rest.is_empty())?;
            ensure!(action.status()?.success(), "panel command failed");
        }
        [op, rest @ ..] if op == "--engine" => {
            let status = launch(root, bin, true)?.args(rest).status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        [] => {
            check_panel_command(root, bin)?;
            ensure!(window.status()?.success(), "native window exited early");
        }
        _ => bail!("usage: herdr-native [--engine COMMAND | --panel tasks|knowledge|skills [off]]"),
    }
    Ok(())
}

#[cfg(test)]
#[path = "trial/isolated.rs"]
mod isolated;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trial_launch_is_separate_and_rejects_redirected_state() -> Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        let id = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
        let root = Path::new("/tmp")
            .canonicalize()?
            .join(format!("hn-trial.{id}"));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        for dir in ["home/.local/bin", "profile", "engine", "state"] {
            fs::create_dir_all(root.join(dir))?;
        }
        fs::write(root.join("session"), &id)?;
        let bin = root.join("bin");
        let window = launch(&root, &bin, false)?;
        assert_eq!(window.get_program(), bin.join("window"));
        assert_eq!(window.get_args().collect::<Vec<_>>(), ["--native"]);
        let env = |name: &str| {
            window
                .get_envs()
                .find(|(k, _)| *k == name)
                .and_then(|(_, v)| v)
                .map(PathBuf::from)
        };
        assert_eq!(env("HOME"), Some(root.join("home")));
        assert_eq!(env("HERDR_NATIVE_HOME"), Some(root.join("engine")));
        assert_eq!(env("HERDR_APP_HOME"), Some(root.join("profile")));
        assert_eq!(env("HERDR_KIT_STATE"), Some(root.join("state")));
        panel_command(&root, &bin)?;
        let cmd = env("HERDR_KIT_STATE").unwrap().join("agent/bin/kit");
        assert_eq!(fs::read_link(cmd)?, bin.join("herdr-native-engine"));
        assert!(panel_command(&root, &bin).is_err());
        assert_eq!(env("HC_SESSION"), Some(format!("native-{id}").into()));
        assert_eq!(env("HERDR_CORE_SESSION"), env("HC_SESSION"));
        assert!(env("HERDR_NATIVE_PREVIEW").is_none());
        assert_eq!(env("HERDR_NATIVE_DEFER_PROBES"), Some("1".into()));
        fs::write(root.join("engine/journal.db"), "")?;
        assert!(
            launch(&root, &bin, false)?
                .get_envs()
                .any(|(k, v)| k == "HERDR_NATIVE_DEFER_PROBES" && v == Some("1".as_ref()))
        );
        assert_eq!(
            launch(&root, &bin, true)?.get_program(),
            bin.join("herdr-native-engine")
        );
        fs::create_dir(root.join("profile/layouts"))?;
        fs::write(root.join("profile/layouts/kit.json"), "{}")?;
        fs::write(root.join("home/.local/bin/task-kit"), "")?;
        let tasks = panel(&root, &window, "tasks".as_ref(), false)?;
        assert!(tasks.get_envs().eq(window.get_envs()));
        assert_eq!(tasks.get_args().collect::<Vec<_>>(), ["herdr"]);
        fs::write(root.join("home/.local/bin/skl"), "")?;
        let skills = panel(&root, &window, "skills".as_ref(), true)?;
        assert_eq!(
            skills.get_args().collect::<Vec<_>>(),
            ["herdr", "off", "--apply"]
        );
        assert!(skills.get_envs().eq(window.get_envs()));
        assert!(panel(&root, &window, "unknown".as_ref(), false).is_err());
        fs::rename(root.join("profile"), root.join("other"))?;
        symlink(root.join("other"), root.join("profile"))?;
        assert!(launch(&root, &bin, false).is_err());
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    #[ignore = "uses the installed hc in an isolated trial"]
    fn terminal_in_the_bundle_home() -> Result<()> {
        let parent = Path::new("/tmp").canonicalize()?;
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .prefix("hn-trial.")
            .rand_bytes(8)
            .tempdir_in(parent)?;
        let root = root.path();
        let id = root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("hn-trial.")
            .unwrap();
        for dir in ["home/.local/bin", "profile", "engine", "state"] {
            fs::create_dir_all(root.join(dir))?;
        }
        fs::write(root.join("session"), id)?;
        let hc = binary("hc").context("install hc to test a real terminal")?;
        symlink(hc, root.join("home/.local/bin/hc"))?;
        let window = launch(root, &root.join("bin"), false)?;
        let run = |args: &[&str]| {
            Command::new(root.join("home/.local/bin/hc"))
                .env_clear()
                .envs(window.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
                .current_dir(root.join("home"))
                .args(args)
                .output()
        };
        let reply = run(&["exec", "printf shop"])?;
        ensure!(
            reply.status.success(),
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
        let stop = run(&["server", "stop"])?;
        ensure!(stop.status.success(), "could not stop trial core");
        assert_eq!(reply.stdout, b"shop");
        Ok(())
    }
}
