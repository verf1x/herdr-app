//! A terminal gets the agent's own CLI. On resume the engine must first
//! journal the handoff and reap the old host. The terminal owns the lock,
//! including across restarts of the engine.
use crate::{Home, programs};
use agents::Agent;
use anyhow::{Context, Result, bail, ensure};
use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};
use talk::wire::{Call, News, Refusal, Request, VERSION};
use talk::{Access, Settings};
use uuid::Uuid;

fn args(agent: Agent, settings: &Settings, session: Option<&str>) -> Result<Vec<String>> {
    let mut out = vec![];
    if agent == Agent::Codex {
        out.push("--no-daemon".into());
    }
    if let Some(id) = session {
        ensure!(
            !id.trim().is_empty() && !id.starts_with('-') && !id.contains(char::is_control),
            "Invalid session"
        );
        let template: &[&str] = match agent {
            Agent::Claude => &["--resume", "{}"],
            Agent::Codex => &["resume", "{}"],
            Agent::Acp(a) => a.profile().again,
        };
        ensure!(
            !template.is_empty(),
            "{} can't open a conversation by its number in a terminal",
            agent.name()
        );
        out.extend(template.iter().map(|word| word.replace("{}", id)));
    }
    if agent.acp().is_some() {
        return Ok(out);
    }
    let claude = agent == Agent::Claude;
    let mut pair = |flag: &str, value: &str| {
        out.extend([flag.to_owned(), value.to_owned()]);
    };
    if let Some(model) = settings.model.as_deref().filter(|s| !s.is_empty()) {
        ensure!(
            !model.starts_with('-') && !model.contains(char::is_control),
            "Invalid model"
        );
        pair(if claude { "--model" } else { "-m" }, model);
    }
    if let Some(effort) = settings.effort.as_deref().filter(|s| !s.is_empty()) {
        ensure!(
            !effort.starts_with('-') && !effort.contains(char::is_control),
            "Invalid effort"
        );
        if claude {
            pair("--effort", effort);
        } else {
            pair(
                "-c",
                &format!("model_reasoning_effort={}", serde_json::to_string(effort)?),
            );
        }
    }
    if let Some(speed) = settings.speed.as_deref().filter(|s| !s.is_empty()) {
        if !claude {
            pair(
                "-c",
                &format!("service_tier={}", serde_json::to_string(speed)?),
            );
        } else if speed == "fast" {
            pair("--settings", r#"{"fastMode":true}"#);
        }
    }
    if let Some(access) = settings.access {
        let (mode, approval, sandbox) = match access {
            Access::Plan => ("plan", "on-request", "read-only"),
            Access::Ask => ("default", "untrusted", "workspace-write"),
            Access::Edits => ("acceptEdits", "on-request", "workspace-write"),
            Access::Full => ("bypassPermissions", "never", "danger-full-access"),
        };
        if claude {
            pair("--permission-mode", mode);
        } else {
            pair("-a", approval);
            pair("-s", sandbox);
        }
    }
    Ok(out)
}

fn path(home: &Home, lease: Uuid) -> std::path::PathBuf {
    home.path().join(format!("terminal-{lease}"))
}

pub(crate) fn held(home: &Home, lease: Uuid) -> Result<bool> {
    let file = match File::options().write(true).open(path(home, lease)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

struct Lease(File, std::path::PathBuf);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.1);
    }
}

fn acquire(home: &Home, chat: &str, agent: Agent, session: &str, id: Uuid) -> Result<Lease> {
    let path = path(home, id);
    let lock = Lease(File::create_new(&path)?, path);
    lock.0.try_lock()?;
    let request = Request::Terminal {
        version: VERSION,
        chat: chat.into(),
        agent: agent.id().into(),
        session: session.into(),
        lease: id.to_string(),
    };
    let line = serde_json::to_string(&Call { id: 1, request })?;
    // The host gives the agent four seconds to stop and its children
    // another second, in addition to draining pipes and closing the session.
    let start = Instant::now();
    let drain = start + Duration::from_secs(7);
    // A question or a queued message needs a decision in the window.
    // Do not spend the extra time reserved for process cleanup waiting on it.
    let decision = start + Duration::from_secs(5);
    let mut end = drain;
    let mut stream = BufReader::new(client::connect(home.engine()?)?);
    loop {
        let remaining = end.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "The conversation is still busy");
        stream.get_ref().set_read_timeout(Some(remaining))?;
        stream.get_ref().set_write_timeout(Some(remaining))?;
        writeln!(stream.get_mut(), "{line}")?;
        let mut reply = String::new();
        ensure!(stream.read_line(&mut reply)? > 0, "No answer from engine");
        match serde_json::from_str::<News>(&reply)? {
            News::Reply { to: 1, error: None } => return Ok(lock),
            News::Reply {
                to: 1,
                error: Some(reason @ (Refusal::InUse | Refusal::PendingWork)),
            } => {
                end = if reason == Refusal::PendingWork {
                    decision
                } else {
                    drain
                };
                std::thread::sleep(
                    end.saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50)),
                );
            }
            News::Reply {
                error: Some(reason),
                ..
            } => bail!("Cannot resume: {reason:?}"),
            _ => bail!("Unexpected reply to terminal request"),
        }
    }
}

pub fn worktree(base: Option<&str>) -> Result<String> {
    let cwd = std::env::current_dir()?;
    crate::engine::trees::create(&Home::find()?, &client::place::wire(&cwd), "terminal", base)
}

pub fn run(argv: &[&str]) -> Result<()> {
    ensure!(
        std::env::var_os("HERDR_NATIVE_PREVIEW").is_none(),
        "Unavailable in demo"
    );
    let [base, name, json, rest @ ..] = argv else {
        bail!("Missing terminal arguments")
    };
    let resume = match rest {
        [] => None,
        ["resume", chat, session, lease] => Some((*chat, *session, Uuid::parse_str(lease)?)),
        ["tree"] | ["tree", _] => None,
        _ => bail!("Expected a worktree or a chat, a session and a lease"),
    };
    let agent = Agent::find(name).context("Unknown agent")?;
    let settings = serde_json::from_str(json)?;
    let args = args(agent, &settings, resume.map(|(_, id, _)| id))?;
    let home = Home::at(base.into())?;
    crate::wsl::activate(&home)?;
    programs::reload(&home);
    let program = programs::executable(agent.id()).context("Agent not installed")?;
    let mut command =
        crate::host::configured(&program).map_err(|why| anyhow::anyhow!("{why:?}"))?;
    let _lease = resume
        .map(|(chat, session, id)| acquire(&home, chat, agent, session, id))
        .transpose()?;
    if let ["tree", from @ ..] = rest {
        let cwd = std::env::current_dir()?;
        let path = crate::engine::trees::create(
            &home,
            &client::place::wire(&cwd),
            "terminal",
            from.first().copied(),
        )?;
        command.current_dir(path);
    }
    command.envs(crate::kit::agent_env(
        &home,
        resume.map(|(chat, _, _)| chat),
    ));
    crate::host::include_program_dir(&mut command, std::path::Path::new(&program.path));
    command.args(args);
    if client::wsl::current().is_some() {
        let cwd = match command.get_current_dir() {
            Some(folder) => folder.to_owned(),
            None => std::env::current_dir()?,
        };
        command = crate::wsl::command(command, Some(&client::place::wire(&cwd)))?;
    }
    // Without a lease the launcher has no further work. Keep the PID Core
    // sees as the actual agent PID, including after a shell-free first turn.
    #[cfg(unix)]
    if resume.is_none() {
        use std::os::unix::process::CommandExt;
        return Err(command.exec().into());
    }
    let mut child = command.spawn()?;
    // The terminal sends these to its whole foreground process group. Only
    // the agent should react to them. Keep waiting until it actually exits.
    // SAFETY: this command is single threaded and the child already spawned.
    #[cfg(unix)]
    unsafe {
        for sig in [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTERM] {
            libc::signal(sig, libc::SIG_IGN);
        }
    }
    let status = child.wait()?;
    ensure!(status.success(), "Agent exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_arguments_follow_the_selected_profile() {
        let defaults = Settings {
            usual: Some(Access::Full),
            ..Default::default()
        };
        assert_eq!(
            args(Agent::Codex, &defaults, None).unwrap(),
            ["--no-daemon"]
        );
        assert!(args(Agent::Claude, &defaults, None).unwrap().is_empty());
        let chosen = Settings {
            model: Some("big".into()),
            effort: Some("high".into()),
            speed: Some("fast".into()),
            access: Some(Access::Plan),
            usual: None,
        };
        assert_eq!(
            args(Agent::Codex, &chosen, Some("shop")).unwrap(),
            [
                "--no-daemon",
                "resume",
                "shop",
                "-m",
                "big",
                "-c",
                r#"model_reasoning_effort="high""#,
                "-c",
                r#"service_tier="fast""#,
                "-a",
                "on-request",
                "-s",
                "read-only"
            ]
        );
        assert_eq!(
            args(Agent::Claude, &chosen, Some("shop")).unwrap(),
            [
                "--resume",
                "shop",
                "--model",
                "big",
                "--effort",
                "high",
                "--settings",
                r#"{"fastMode":true}"#,
                "--permission-mode",
                "plan"
            ]
        );
        for agent in Agent::ALL {
            assert!(args(agent, &chosen, Some("--full")).is_err());
            if let Some(row) = agent.acp() {
                assert!(args(agent, &chosen, None).unwrap().is_empty());
                let resumed = args(agent, &chosen, Some("shop $(id)"));
                if row.again.is_empty() {
                    assert!(resumed.is_err());
                } else {
                    let words = resumed.unwrap();
                    assert_eq!(words.len(), row.again.len());
                    assert!(words.iter().any(|w| w.ends_with("shop $(id)")));
                }
            }
        }
    }
}
