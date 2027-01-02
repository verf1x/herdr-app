//! Windows owns the journal, file reads and Core. Only the typed paths
//! passed into an agent (or returned by it) cross the WSL boundary.
mod setup;

use crate::Home;
use agents::Agent;
use anyhow::{Context, Result};
use client::wsl::{Paths, current};
use std::borrow::Cow;
use std::path::PathBuf;
use std::process::Command;
use talk::{Act, AskWhat, Edit, Event, InnerWhat, Message};

pub fn run(args: &[&str]) -> Result<()> {
    setup::run(args)
}

#[cfg(any(windows, test))]
pub(crate) fn private_cli(directory: &std::path::Path) -> Result<()> {
    let path = directory.join("kit");
    let script = include_str!("wsl/kit.sh").replace("\r\n", "\n");
    match client::create_private(&path, script.as_bytes()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            #[cfg(windows)]
            let mut file = client::private::open_read(&path)?;
            #[cfg(unix)]
            let mut file = std::fs::File::open(&path)?;
            let mut actual = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut actual)?;
            anyhow::ensure!(
                actual == script.as_bytes(),
                "The private WSL command is occupied"
            );
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn names() -> [&'static str; Agent::ALL.len()] {
    Agent::ALL.map(|agent| agent.acp().map_or_else(|| agent.id(), |row| row.bin))
}

pub(crate) fn activate(home: &Home) -> Result<()> {
    client::wsl::activate(home, &names())?;
    if current().is_some() {
        let location = agent_home().context("Cannot access the WSL home from Windows")?;
        anyhow::ensure!(
            agents::use_linux_home(location),
            "Cannot select the WSL agent home"
        );
    }
    Ok(())
}

pub(crate) fn agent_home() -> Option<PathBuf> {
    match current() {
        Some(guest) => guest.paths.windows(&guest.home).map(PathBuf::from),
        None => std::env::home_dir(),
    }
}

pub(crate) fn folder(host: &str) -> Result<Cow<'_, str>> {
    match current() {
        Some(guest) => guest
            .paths
            .from_windows(host)
            .map(Cow::Owned)
            .context("Folder is outside the selected WSL distribution"),
        None => Ok(Cow::Borrowed(host)),
    }
}

pub(crate) fn command(cmd: Command, folder: Option<&str>) -> Result<Command> {
    match current() {
        Some(guest) => guest.command(&cmd, folder),
        None => Ok(cmd),
    }
}

pub(crate) fn accepts(paths: &Paths, request: &talk::wire::Request) -> bool {
    use talk::wire::Request::*;
    let path = match request {
        AnswerFiles { .. } => return false,
        Branches { folder }
        | Kit { folder, .. }
        | New { folder, .. }
        | Ahead { folder, .. }
        | Find { folder, .. }
        | Grep { folder, .. }
        | Changes { folder }
        | Commit { folder, .. }
        | Diffs { folder, .. }
        | Follow {
            folder: Some(folder),
        }
        | Open { folder, .. } => folder,
        Commands { folder, .. } if !folder.is_empty() => folder,
        Remember { past, .. } | Recover { past } => &past.folder,
        Project { path, .. } => path,
        Send { message, .. }
        | Schedule { message, .. }
        | Pass { message, .. }
        | Rewrite { message, .. } => {
            return message
                .files
                .iter()
                .all(|f| paths.from_windows(f).is_some());
        }
        _ => return true,
    };
    paths.from_windows(path).is_some()
}

pub(crate) fn message(original: &Message) -> Result<Cow<'_, Message>> {
    match current() {
        Some(guest) if !original.files.is_empty() => {
            translate(original, &guest.paths).map(Cow::Owned)
        }
        _ => Ok(Cow::Borrowed(original)),
    }
}

fn translate(original: &Message, paths: &Paths) -> Result<Message> {
    let files = original
        .files
        .iter()
        .map(|name| {
            paths
                .from_windows(name)
                .context("Attachment is outside the selected WSL distribution")
        })
        .collect::<Result<_>>()?;
    Ok(Message {
        files,
        ..original.clone()
    })
}

pub(crate) fn receive(paths: &Paths, event: &mut Event) {
    let file = |path: &mut String| {
        if path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':') {
            *path = paths.in_window(path).unwrap_or_default();
        }
    };
    let images = |files: &mut Vec<String>| {
        files.iter_mut().for_each(file);
        files.retain(|p| !p.is_empty());
    };
    let action = |act: &mut Act| match act {
        Act::Read { path } | Act::Edit { path } | Act::Write { path } => file(path),
        Act::Search { place, .. } => file(place),
        _ => {}
    };
    let changes = |edits: &mut Vec<Edit>| {
        edits.iter_mut().for_each(|edit| file(&mut edit.path));
    };
    match event {
        Event::Sent(m) | Event::Steered(m) => images(&mut m.files),
        Event::Step { act, edits, .. } => {
            action(act);
            changes(edits);
        }
        Event::StepUpdate {
            act,
            edits,
            pictures,
            ..
        } => {
            if let Some(act) = act {
                action(act);
            }
            changes(edits);
            images(pictures);
        }
        Event::StepEnded {
            edits, pictures, ..
        } => {
            if let Some(edits) = edits {
                changes(edits);
            }
            images(pictures);
        }
        Event::Inner { inner, .. } => {
            if let InnerWhat::Does(act) = &mut inner.what {
                action(act);
            }
        }
        Event::Asked(ask) => {
            if let AskWhat::Leave { act, edits, .. } = &mut ask.what {
                action(act);
                changes(edits);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wsl_keeps_its_own_kit_command_and_never_replaces_an_existing_one() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = Home::at(temp.path().join("engine"))?;
        let root = home.path();
        private_cli(root)?;
        private_cli(root)?;
        let at = root.join("kit");
        client::replace_private(&at, b"keep")?;
        assert!(private_cli(root).is_err());
        assert_eq!(std::fs::read(at)?, b"keep");
        Ok(())
    }
    #[test]
    fn wsl_keeps_the_windows_journal_and_converts_only_typed_paths() -> Result<()> {
        let paths = Paths::new("Shop", "[automount]\nroot=/disks");
        let before = Message {
            id: "one".into(),
            text: "Do not replace C:/site.png in this text".into(),
            files: vec![
                "C:/site.png".into(),
                "//wsl.localhost/Shop/work/order.txt".into(),
            ],
            ..Default::default()
        };
        let agent = translate(&before, &paths)?;
        assert_eq!(agent.files, ["/disks/c/site.png", "/work/order.txt"]);
        assert_eq!(agent.text, before.text);
        let mut sent = Event::Sent(agent);
        receive(&paths, &mut sent);
        assert_eq!(sent, Event::Sent(before.clone()));
        receive(&paths, &mut sent);
        assert_eq!(sent, Event::Sent(before.clone()));
        let mut wrong = before;
        wrong.files[1] = "//wsl$/Site/work/order.txt".into();
        assert!(translate(&wrong, &paths).is_err());
        let mut foreign = Event::Sent(wrong);
        receive(&paths, &mut foreign);
        assert!(matches!(foreign, Event::Sent(m) if m.files == ["C:/site.png"]));
        let mut step = Event::Step {
            id: "read".into(),
            act: Act::Read {
                path: "/work/shop".into(),
            },
            edits: vec![],
        };
        receive(&paths, &mut step);
        assert!(
            matches!(step, Event::Step { act: Act::Read { path }, .. } if path == "//wsl.localhost/Shop/work/shop")
        );
        Ok(())
    }
}
