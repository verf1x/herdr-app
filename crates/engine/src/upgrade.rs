//! Interactive updates of known CLIs. The window names an agent, never a
//! command. An updater is selected by the installation on disk and checked
//! again after the person at this terminal agrees.
use agents::Agent;
use anyhow::{Context, Result, ensure};
use client::{Home, agent_profile::Profile, place::wire};
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

mod detect;
use detect::{Machine, Method, Plan};
#[cfg(test)]
mod tests;

pub fn run(folder: &str, id: &str, russian: bool) -> Result<()> {
    let say = Words(russian);
    ensure!(
        std::env::var_os("HERDR_NATIVE_PREVIEW").is_none()
            && io::stdin().is_terminal()
            && io::stdout().is_terminal(),
        "{}",
        say.pick(
            "Open a local terminal to confirm an update.",
            "Откройте локальный терминал для подтверждения обновления."
        )
    );
    let result = interactive(folder, id, say);
    if let Err(reason) = &result {
        eprintln!("{reason:#}");
    }
    // Core removes a finished side terminal immediately. Keep diagnostics
    // and the update result readable until the person dismisses them.
    if !matches!(result, Ok(false)) {
        println!(
            "{}",
            say.pick(
                "Press Enter to close.",
                "Нажмите Enter, чтобы закрыть терминал."
            )
        );
        let _ = io::stdin().read_line(&mut String::new());
    }
    result.map(|_| ())
}

fn interactive(folder: &str, id: &str, say: Words) -> Result<bool> {
    let folder = Path::new(folder);
    // Home::at also creates new profiles. An updater can only use an
    // existing, private directory. Never change permissions for a CLI arg.
    ensure!(folder.is_absolute() && folder.is_dir(), "Invalid home");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = folder.symlink_metadata()?;
        ensure!(info.is_dir() && info.mode() & 0o077 == 0, "Invalid home");
    }
    #[cfg(windows)]
    client::private::verify_directory(folder)?;
    let home = Home::at(folder.to_owned())?;
    crate::wsl::activate(&home)?;
    let agent = Agent::find(id).context("Unknown agent")?;
    let machine = Machine::current().context("No home directory")?;
    let find = || {
        let path = crate::programs::find(agent.id())?;
        path.to_str()?;
        #[cfg(unix)]
        if let Ok(relative) = path.strip_prefix(std::env::home_dir()?) {
            return Some(wire(&Path::new(&machine.home).join(relative)));
        }
        Some(wire(&path))
    };
    let lookup = || {
        if let Some(guest) = machine.guest {
            let selected = client::wsl::assigned(&home).ok().flatten();
            let own = guest.paths.name();
            if !matches!((selected, own), (Some(name), Some(own)) if name.eq_ignore_ascii_case(own))
            {
                return Ok(None);
            }
            guest.refresh(&crate::wsl::names())?;
        }
        Ok(find())
    };
    update(&home, &machine, agent, lookup, say, |prompt| {
        print!("{prompt}");
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok(approved(&line))
    })
}

#[derive(Clone, Copy)]
struct Words(bool);
impl Words {
    fn pick(self, english: &'static str, russian: &'static str) -> &'static str {
        if self.0 { russian } else { english }
    }
}

fn approved(answer: &str) -> bool {
    matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "д" | "да"
    )
}

fn lists_update(help: &str) -> bool {
    help.lines()
        .skip_while(|line| line.trim_end() != "Commands:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.strip_prefix("  "))
        .any(|command| command == "update" || command.starts_with("update  "))
}

/// What a command says about itself. A failed one or a flood says nothing.
fn printed(command: &mut Command) -> Result<Vec<u8>> {
    const LIMIT: u64 = 128 * 1024;
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut body = Vec::new();
    let pipe = child.stdout.take().expect("piped");
    let read = pipe.take(LIMIT + 1).read_to_end(&mut body);
    if !child.wait()?.success() || read? as u64 > LIMIT {
        body.clear();
    }
    Ok(body)
}

fn update(
    home: &Home,
    machine: &Machine,
    agent: Agent,
    lookup: impl Fn() -> Result<Option<String>>,
    say: Words,
    confirm: impl FnOnce(&str) -> Result<bool>,
) -> Result<bool> {
    let inspect = || -> Result<Plan> {
        let profile = Profile::load(home.path(), agent.id()).ok();
        ensure!(
            profile.is_some_and(|p| p.command.is_empty() && p.arguments.is_empty() && p.variables.is_empty()),
            "{}", say.pick("This agent has a custom or unreadable profile. Update it with its original installer.", "У агента свой профиль запуска или его не удалось прочитать. Обновите программу исходным установщиком.")
        );
        let path =
            lookup()?.context(say.pick("Agent not found.", "Программа агента не найдена."))?;
        machine.inspect(agent, &path).with_context(|| {
            format!(
                "{}\n{}",
                say.pick(
                    "Cannot verify how this copy was installed. Use its original installer.",
                    "Не удалось подтвердить способ установки. Используйте исходный установщик."
                ),
                path.escape_debug()
            )
        })
    };
    let plan = inspect()?;
    let mut command = plan.display(machine.windows);
    if plan.method == Method::Codex {
        command.push_str(say.pick(
            "\nCodex may restart its background service, interrupting active and queued work.",
            "\nCodex может перезапустить фоновую службу и прервать активные задания и очередь.",
        ));
    }
    let prompt = format!(
        "{} · {}\n{} → {}\n{}\n{} ",
        agent.name(),
        plan.method.label(),
        plan.path,
        plan.target,
        command,
        say.pick("Update this copy? [y/N]", "Обновить эту копию? [д/Н]")
    );
    if !confirm(&prompt)? {
        println!("{}", say.pick("Cancelled.", "Отменено."));
        return Ok(false);
    }
    let unchanged = || -> Result<()> {
        ensure!(
            inspect()? == plan,
            "{}",
            say.pick(
                "The installation changed. Open the update menu again.",
                "Установка изменилась. Откройте меню обновления ещё раз."
            )
        );
        Ok(())
    };
    let work = tempfile::Builder::new()
        .prefix("update-")
        .tempdir_in(home.path())?;
    unchanged()?;
    if plan.method == Method::Codex {
        // Older versions can treat a positional 'update' as a prompt.
        // Never feed help text to a shell or use it to select arguments.
        let mut help = machine.command(&plan, work.path(), &["--help".into()])?;
        let body = match machine.guest {
            // Help changes nothing, so a refusal of wsl.exe may repeat it.
            Some(_) => match client::wsl::ask(&mut help, Duration::from_secs(60)) {
                Err(why) if why.is::<client::wsl::Refused>() => return Err(why),
                said => said.unwrap_or_default(),
            },
            None => printed(&mut help)?,
        };
        ensure!(
            lists_update(&String::from_utf8_lossy(&body)),
            "{}",
            say.pick(
                "This Codex version does not advertise an update command.",
                "У этой версии Codex нет команды обновления."
            )
        );
        unchanged()?;
    }
    let status = machine
        .command(&plan, work.path(), &plan.argv[1..])?
        .status()?;
    ensure!(
        status.success(),
        "{}",
        say.pick("Update failed.", "Обновление не удалось.")
    );
    println!("{}", say.pick("Update finished.", "Обновление завершено."));
    Ok(true)
}

impl Machine {
    fn command(&self, plan: &Plan, directory: &Path, args: &[String]) -> Result<Command> {
        // Keep project and shell startup files, node options, prefix overrides
        // and the caller's search path out of package manager execution.
        let path = if self.windows {
            format!("{}/System32", self.system)
        } else {
            "/usr/bin:/bin:/usr/sbin:/sbin".into()
        };
        let path = match plan.method {
            Method::Npm | Method::Brew => {
                let (bin, _) = plan.argv[0]
                    .rsplit_once('/')
                    .context("Missing program folder")?;
                format!("{bin}{}{path}", if self.windows { ';' } else { ':' })
            }
            _ => path,
        };
        if let Some(guest) = self.guest {
            let mut env = Command::new("/usr/bin/env");
            env.args(["-i", "TERM=xterm-256color", "LANG=C.UTF-8"])
                .arg(format!("HOME={}", self.home))
                .arg(format!("PATH={path}"))
                .arg(&plan.argv[0])
                .args(args);
            return guest.command(&env, Some(&wire(directory)));
        }
        let mut child = Command::new(&plan.argv[0]);
        child
            .current_dir(directory)
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("TERM", "xterm-256color");
        if self.windows {
            child
                .env("USERPROFILE", &self.home)
                .env("SystemRoot", &self.system)
                .env("APPDATA", &self.roaming)
                .env("LOCALAPPDATA", &self.local)
                .env("ProgramFiles", &self.programs)
                .env("TEMP", directory)
                .env("TMP", directory);
        } else {
            child.env(
                "LANG",
                if cfg!(target_os = "macos") {
                    "en_US.UTF-8"
                } else {
                    "C.UTF-8"
                },
            );
        }
        Ok(child)
    }
}
