//! Installed as herdr-desktop. This command never modifies Herdr's own profile.
use anyhow::{Context, Result, bail, ensure};
use refresh::{Action, Layout, Phase, Problem};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "Usage: herdr-desktop
  install [--version 1.2.3] [--file package.zip] [--now]
  check                        Look for an update
  fetch                        Download the last offered update
  update [--when-idle]         Apply the last offer, or wait for idle
  cancel                       Cancel a queued update
  rollback                     Restore the last installed build
  status                       Show the installed and available versions
  --engine desk                Attach a Native window over SSH stdio
  wsl NAME | wsl --windows     Pick the agent machine for an empty Windows profile
  wsl --check NAME             Check a connection from Linux
  remove [--all] [--now]       Remove only Herdr Desktop. Keep its data unless --all
  --version                    Show the installed version and protocol

Close all windows before removing. An incompatible update needs idle agents and closed windows.
Use --now on install for a compatible live handover or on remove to keep busy hosts with their data.";

#[derive(Debug, PartialEq, Eq)]
enum Operation {
    Launch,
    Install {
        tag: Option<String>,
        local: Option<PathBuf>,
        now: bool,
    },
    Remove {
        all: bool,
        now: bool,
    },
    Check,
    Fetch,
    Update {
        idle: bool,
    },
    Cancel,
    Rollback,
    Status,
    Version,
    Wsl,
    RemoteDesk,
    Help,
    Probe,
}

fn parse(args: &[&str]) -> Result<Operation> {
    Ok(match args {
        [] => Operation::Launch,
        ["--help" | "-h" | "help"] => Operation::Help,
        ["--version" | "-V"] => Operation::Version,
        ["--check", wire] if wire.parse::<u32>().ok() == Some(talk::wire::VERSION) => {
            Operation::Probe
        }
        ["install", rest @ ..] => {
            let mut options = rest.iter().copied();
            let (mut tag, mut now, mut local) = (None, false, None);
            while let Some(arg) = options.next() {
                match arg {
                    "--version" if tag.is_none() => {
                        let number = options.next().context("missing version")?;
                        let number = number.strip_prefix('v').unwrap_or(number);
                        semver::Version::parse(number).context("expected a version like 1.2.3")?;
                        tag = Some(format!("v{number}"));
                    }
                    "--file" if local.is_none() => {
                        let file = options
                            .next()
                            .filter(|s| !s.starts_with('-') && !s.is_empty())
                            .context("missing file")?;
                        local = Some(PathBuf::from(file));
                    }
                    "--now" if !now => now = true,
                    _ => bail!("{HELP}"),
                }
            }
            Operation::Install { tag, local, now }
        }
        ["check"] => Operation::Check,
        ["fetch"] => Operation::Fetch,
        ["update"] => Operation::Update { idle: false },
        ["update", "--when-idle"] => Operation::Update { idle: true },
        ["cancel"] => Operation::Cancel,
        ["rollback"] => Operation::Rollback,
        ["status"] => Operation::Status,
        ["--engine", "desk"] => Operation::RemoteDesk,
        ["wsl", "--windows"] => Operation::Wsl,
        ["wsl", name] | ["wsl", "--check", name] if client::wsl::distribution(name) => {
            Operation::Wsl
        }
        ["remove", rest @ ..]
            if matches!(
                rest,
                [] | ["--all"] | ["--now"] | ["--all", "--now"] | ["--now", "--all"]
            ) =>
        {
            Operation::Remove {
                all: rest.contains(&"--all"),
                now: rest.contains(&"--now"),
            }
        }
        _ => bail!("{HELP}"),
    })
}
fn time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn progress(phase: Phase) {
    eprintln!(
        "{}",
        match phase {
            Phase::Checking => "Checking for a build…",
            Phase::Fetching => "Downloading…",
            Phase::Verifying => "Verifying provenance…",
            Phase::Installing => "Installing…",
        }
    );
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let op = parse(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if op == Operation::Probe {
        return Ok(());
    }
    if op == Operation::Help {
        println!("{HELP}");
        return Ok(());
    }
    let home = std::env::home_dir()
        .context("no home directory")?
        .canonicalize()?;
    if let Operation::Install { tag, local, now } = op {
        let result = Layout::install(&home, tag, now, local, time(), progress);
        if matches!(result, Err(Problem::Busy(_))) {
            eprintln!(
                "Wait for these agents to finish or repeat with --now for a compatible handover."
            );
        }
        let build = result?.state.installed.context("no installed build")?;
        let launcher = if cfg!(windows) {
            "herdr-desktop.ps1"
        } else {
            "herdr-desktop"
        };
        println!(
            "Herdr Desktop {}. Open ~/.local/bin/{launcher}. Terminals use Herdr Core (hc).",
            build.tag
        );
        return Ok(());
    }
    let layout = Layout::installed(&home)
        .context("Install Herdr Desktop first. It runs independently of Herdr.")?;
    if op == Operation::RemoteDesk {
        #[cfg(unix)]
        return Err(layout.remote_desk()?.exec().into());
        #[cfg(windows)]
        {
            ensure!(
                layout.remote_desk()?.status()?.success(),
                "SSH connection closed"
            );
            return Ok(());
        }
    }
    if op == Operation::Wsl {
        ensure!(
            cfg!(windows),
            "Open the Windows command herdr-desktop.ps1 for WSL"
        );
        let engine = layout.programs()?.join("herdr-native-engine.exe");
        let status = std::process::Command::new(engine)
            .env("HERDR_NATIVE_HOME", layout.data().join("engine"))
            .env("HERDR_APP_HOME", layout.data().join("profile"))
            .args(&args)
            .status()?;
        ensure!(status.success(), "The agent machine was not changed");
        return Ok(());
    }
    if op == Operation::Launch {
        #[cfg(unix)]
        return Err(layout.window()?.exec().into());
        #[cfg(windows)]
        {
            layout.window()?.spawn()?;
            return Ok(());
        }
    }
    let state = layout.state()?;
    ensure!(state.installed.is_some(), "Install Herdr Desktop first.");
    let offer = || {
        state
            .offer()
            .cloned()
            .context("no offer, run herdr-desktop check first")
    };
    let action = match op {
        Operation::Status | Operation::Version => {
            let current = state.installed.as_ref().unwrap();
            println!(
                "Herdr Desktop {} (wire {})",
                current.tag,
                talk::wire::VERSION
            );
            if op == Operation::Status {
                if let Some(build) = state.offer() {
                    println!("Available {}", build.tag);
                }
                if let Some(build) = state.pending {
                    println!("Waiting for idle {}", build.tag);
                }
            }
            return Ok(());
        }
        Operation::Check => Action::Check,
        Operation::Fetch => Action::Fetch(offer()?),
        Operation::Update { idle: true } => Action::Queue(offer()?),
        Operation::Update { idle: false } => Action::Install(offer()?),
        Operation::Cancel => Action::Cancel(state.pending.clone().context("no queued update")?),
        Operation::Rollback => Action::Restore(
            state
                .backups
                .first()
                .cloned()
                .context("no previous version")?,
        ),
        Operation::Remove { all, now } => {
            layout.remove(&home, all, now)?;
            println!("Herdr Desktop removed.");
            return Ok(());
        }
        _ => unreachable!(),
    };
    let report = layout.run(action, time(), progress)?;
    if op == Operation::Check {
        if let Some(next) = report.state.available {
            println!("{}\n{}", next.build.tag, next.notes);
        } else {
            println!("Herdr Desktop is up to date.");
        }
    } else if let Some(build) = report.state.pending {
        println!(
            "{} will install on the first idle check in an open window.",
            build.tag
        );
    } else {
        println!("Done.");
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

#[test]
fn the_ssh_entry_point_never_forwards_an_arbitrary_command() {
    assert_eq!(parse(&["--engine", "desk"]).unwrap(), Operation::RemoteDesk);
    for args in [
        &["--engine"][..],
        &["desk"],
        &["--engine", "stop"],
        &["--engine", "desk", "shop"],
    ] {
        assert!(parse(args).is_err());
    }
}

#[test]
fn wsl_selection_requires_one_explicit_distribution_or_windows() {
    for args in [
        &["wsl", "Shop Linux"][..],
        &["wsl", "--check", "Shop"],
        &["wsl", "--windows"],
    ] {
        assert_eq!(parse(args).unwrap(), Operation::Wsl);
    }
    for args in [
        &["wsl"][..],
        &["wsl", "--check"],
        &["wsl", "--"],
        &["wsl", "Shop", "Site"],
        &["wsl", "../Shop"],
    ] {
        assert!(parse(args).is_err());
    }
}

#[test]
fn mistakes_never_fall_through_to_removal_installation_or_launch() {
    assert_eq!(
        parse(&["remove", "--now", "--all"]).unwrap(),
        Operation::Remove {
            all: true,
            now: true
        }
    );
    for bad in [
        &["remov"][..],
        &["remove", "-all"],
        &["remove", "--all", "any"],
        &["remove", "--now", "--now"],
        &["install", "--version"],
        &["install", "--version", "../1.2.3"],
        &["install", "--file", "--now"],
        &["install", "--now", "--now"],
        &["update", "--now"],
        &["--check", "99999"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(
        parse(&["install", "--version", "1.2.3", "--now"]).unwrap(),
        Operation::Install {
            tag: Some("v1.2.3".into()),
            local: None,
            now: true
        }
    );
}

#[test]
fn the_instructions_use_accepted_commands_and_leave_busy_agents_alone() {
    let instructions = include_str!("../../../docs/native/updates.md");
    let mut examples = vec![];
    for example in instructions.split('`').skip(1).step_by(2) {
        let short = example.strip_prefix("~/.local/bin/").unwrap_or(example);
        let Some(args) = short.strip_prefix("herdr-desktop ") else {
            continue;
        };
        let op = parse(&args.split_ascii_whitespace().collect::<Vec<_>>()).unwrap();
        assert!(!matches!(
            op,
            Operation::Install { now: true, .. } | Operation::Remove { now: true, .. }
        ));
        examples.push(op);
    }
    for command in [
        "status",
        "check",
        "fetch",
        "update",
        "update --when-idle",
        "cancel",
        "rollback",
        "remove",
        "remove --all",
    ] {
        let op = parse(&command.split_whitespace().collect::<Vec<_>>()).unwrap();
        assert!(examples.contains(&op), "{command}");
    }
}
