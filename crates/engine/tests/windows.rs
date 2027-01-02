//! Exercise the real Windows engine and its private CLI. The outer jobs
//! collect only this test's processes, including on an assertion failure.
#![cfg(windows)]

#[path = "windows/wsl.rs"]
mod wsl;

use client::job as jobs;

use anyhow::{Context, Result, ensure};
use client::local::Stream;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use talk::wire::{Call, News, Refusal, Request, VERSION};
use talk::{Message, Settings};

const ENGINE: &str = env!("CARGO_BIN_EXE_herdr-native-engine");
const WAIT: Duration = Duration::from_secs(20);

fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> Result<T> {
    let end = Instant::now() + WAIT;
    loop {
        if let Some(result) = check() {
            return Ok(result);
        }
        ensure!(Instant::now() < end, "Timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Without this answer the chat would only say that the host is silent.
#[test]
fn a_host_names_the_linux_it_cannot_reach() -> Result<()> {
    let trial = Trial::new()?;
    let home = client::Home::at(trial.state.clone())?;
    client::create_private(&client::wsl::marker(&home), b"Missing-shop")?;
    let mut command = trial.program(ENGINE);
    command
        .args(["host", "c1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut host = jobs::spawn(&mut command)?;
    // More than a pipe holds: the engine must not be left writing.
    let mut request = host.stdin.take().context("stdin")?;
    request.write_all(&vec![b' '; 256 * 1024])?;
    drop(request);
    let mut told = String::new();
    BufReader::new(host.stdout.take().context("stdout")?).read_line(&mut told)?;
    ensure!(
        told.contains("Cannot reach WSL distribution Missing-shop"),
        "{told}"
    );
    ensure!(!host.wait()?.success());
    Ok(())
}

struct Trial {
    root: tempfile::TempDir,
    state: PathBuf,
    work: PathBuf,
    session: String,
}

impl Trial {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("отдельный профиль ".repeat(6).trim_end());
        let work = root.path().join("магазин shop");
        fs::create_dir(&work)?;
        for path in ["home/.local/bin", "agent", "local", "roaming", "tmp"] {
            fs::create_dir_all(root.path().join(path))?;
        }
        let stand_in = Path::new(ENGINE).with_file_name("examples/stand-in.exe");
        for name in ["claude", "codex"] {
            fs::copy(
                &stand_in,
                root.path().join(format!("home/.local/bin/{name}.exe")),
            )
            .context("Build the stand-in example before the Windows test")?;
        }
        let session = format!("test-{}", uuid::Uuid::new_v4().simple());
        Ok(Self {
            root,
            state,
            work,
            session,
        })
    }

    fn program(&self, path: impl AsRef<Path>) -> Command {
        let mut command = Command::new(path.as_ref());
        client::background(&mut command).env_clear();
        for key in ["SystemRoot", "SystemDrive", "ComSpec", "PATHEXT", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let root = self.root.path();
        command
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .env("USERPROFILE", root.join("home"))
            .env("HOME", root.join("home"))
            .env("LOCALAPPDATA", root.join("local"))
            .env("APPDATA", root.join("roaming"))
            .env("ProgramFiles", root.join("programs"))
            .env("TEMP", root.join("tmp"))
            .env("TMP", root.join("tmp"))
            .env("PATH", root.join("home/.local/bin"))
            .env("HERDR_NATIVE_HOME", &self.state)
            .env("HERDR_APP_HOME", root.join("profile"))
            .env("HC_SESSION", &self.session)
            .env("HERDR_NATIVE_LIMITS", "5000,600000,600000")
            .env("HERDR_NATIVE_DEFER_PROBES", "1")
            .env("STAND_IN_HOME", root.join("agent"));
        command
    }

    fn launch(&self) -> Result<(jobs::Child, Window)> {
        let child = jobs::spawn(self.program(ENGINE).arg("engine"))?;
        let socket = until("private engine socket", || {
            // The profile is deliberately too long for a socket address.
            // Its fallback is in the test's own LOCALAPPDATA.
            let folder = fs::read_dir(self.root.path().join("local"))
                .ok()?
                .flatten()
                .find(|f| f.file_name().to_string_lossy().starts_with(".hn-"))?;
            client::connect(folder.path().join("engine")).ok()
        })?;
        socket.set_read_timeout(Some(WAIT))?;
        socket.set_write_timeout(Some(WAIT))?;
        let mut window = Window(BufReader::new(socket), 0, Vec::new());
        let old = window.request(Request::Hello {
            version: VERSION - 1,
        })?;
        ensure!(old == Some(Refusal::Version));
        window.ask(Request::Hello { version: VERSION })?;
        Ok((child, window))
    }

    fn kit(&self, args: &[&str]) -> Result<String> {
        let out = self
            .program(self.state.join("bin/kit.exe"))
            .args(args)
            .output()?;
        ensure!(
            out.status.success(),
            "kit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?)
    }

    fn read(&self, expected: &str) -> Result<()> {
        until(expected, || {
            self.kit(&["read", "c1", "--all"])
                .ok()?
                .contains(expected)
                .then_some(())
        })
    }

    fn pid(&self, name: &str) -> Result<u32> {
        until(name, || {
            fs::read_to_string(self.root.path().join("agent").join(name))
                .ok()?
                .parse()
                .ok()
        })
    }
}

struct Window(BufReader<Stream>, u64, Vec<News>);

impl Window {
    fn request(&mut self, request: Request) -> Result<Option<Refusal>> {
        self.1 += 1;
        let call = Call {
            id: self.1,
            request,
        };
        writeln!(self.0.get_mut(), "{}", serde_json::to_string(&call)?)?;
        let id = self.1;
        self.till("reply", |news| match news {
            News::Reply { to, error } if *to == id => Some(*error),
            _ => None,
        })
    }

    fn till<T>(&mut self, what: &str, check: impl Fn(&News) -> Option<T>) -> Result<T> {
        let end = Instant::now() + WAIT;
        loop {
            if let Some((at, value)) = self
                .2
                .iter()
                .enumerate()
                .find_map(|(at, n)| Some((at, check(n)?)))
            {
                self.2.remove(at);
                return Ok(value);
            }
            let mut line = String::new();
            ensure!(
                Instant::now() < end && self.0.read_line(&mut line)? > 0,
                "missing {what}"
            );
            self.2.push(serde_json::from_str(&line)?);
        }
    }

    fn ports(&mut self, turn: u64, tag: u64) -> Result<Option<Vec<u16>>> {
        self.ask(Request::Ports {
            chat: "c1".into(),
            turn,
            tag,
        })?;
        self.till("private listener result", |news| match news {
            News::Ports(reply) if reply.tag == tag && reply.chat == "c1" && !reply.partial => {
                Some(reply.listeners.clone())
            }
            _ => None,
        })
    }

    fn ask(&mut self, request: Request) -> Result<()> {
        let error = self.request(request)?;
        ensure!(error.is_none(), "request failed: {error:?}");
        Ok(())
    }

    fn send(&mut self, id: &str, text: &str) -> Result<()> {
        self.ask(Request::Send {
            chat: "c1".into(),
            message: Message {
                id: id.into(),
                text: text.into(),
                ..Default::default()
            },
            now: true,
        })
    }
}

#[test]
fn windows_hosts_survive_engine_restart_and_reap_their_own_children() -> Result<()> {
    let trial = Trial::new()?;
    let consoles = trial.root.path().join("agent/no-console");
    fs::create_dir(&consoles)?;
    ensure!(
        trial
            .program(ENGINE)
            .args(["--check", &VERSION.to_string()])
            .status()?
            .success()
    );
    let (mut original, mut window) = trial.launch()?;
    let folder = client::place::wire(&trial.work.canonicalize()?);
    trial.kit(&["project", "add", &folder])?;
    ensure!(trial.kit(&["projects"])?.contains(&folder));
    window.ask(Request::New {
        chat: "c1".into(),
        agent: "claude".into(),
        folder,
        settings: Settings::default(),
    })?;
    window.ask(Request::Watch { chat: "c1".into() })?;
    window.send("one", "shell")?;
    trial.read("Done: shell")?;
    let agent = trial.pid("pid")?;
    let plugin = trial.pid("shell")?;
    // Both programs check their own Win32 window as soon as they start.
    // The parent may publish the helper's PID before the helper ever runs.
    for pid in [agent, plugin] {
        until("agent and helper without visible consoles", || {
            (fs::read(consoles.join(pid.to_string())).ok()? == b"hidden").then_some(())
        })?;
    }
    window.send("two", "hold stream")?;
    trial.read("Working")?;
    // Kill only the engine, keeping its outer test job and the host alive.
    Child::kill(&mut original)?;
    original.wait()?;
    drop(window);
    ensure!(jobs::alive(agent) && jobs::alive(plugin));
    let (mut replacement, resumed) = trial.launch()?;
    fs::write(trial.root.path().join("agent/retry-go"), "")?;
    trial.read("Done: hold stream")?;
    ensure!(trial.pid("pid")? == agent);
    let history = trial.kit(&["read", "c1", "--all"])?;
    ensure!(history.matches("Done: hold stream").count() == 1);
    drop(resumed);
    ensure!(trial.program(ENGINE).arg("stop").status()?.success());
    let status = until("engine shutdown", || replacement.try_wait().ok().flatten())?;
    ensure!(status.success());
    until("agent and plugin exit", || {
        (!jobs::alive(agent) && !jobs::alive(plugin)).then_some(())
    })?;
    original.kill()?;
    replacement.kill()?;
    Ok(())
}

#[test]
fn only_the_current_job_reports_a_listener_and_allows_one_confirmed_stop() -> Result<()> {
    use talk::wire::WorkSettings;
    let trial = Trial::new()?;
    let (mut owner, mut window) = trial.launch()?;
    let fixtures = trial.root.path().join("agent");
    let gate = fixtures.join("hold-step");
    let listening = fixtures.join("listening");
    fs::write(&gate, "")?;
    fs::write(&listening, "")?;
    // This test also owns a separate listener outside the agent job.
    let outside = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    window.ask(Request::New {
        chat: "c1".into(),
        agent: "claude".into(),
        folder: client::place::wire(&trial.work.canonicalize()?),
        settings: Settings::default(),
    })?;
    window.ask(Request::Watch { chat: "c1".into() })?;
    window.send("one", "local-listener large-command hold-step")?;
    let port = u16::try_from(trial.pid("listener")?)?;
    ensure!(port != outside.local_addr()?.port());
    let agent = trial.pid("pid")?;
    let command = trial.pid("large-pid")?;
    let turn = window.till("active chat", |news| match news {
        News::Rows { rows, .. } => rows
            .iter()
            .find(|row| row.chat == "c1" && row.status == talk::Status::Working && row.turn > 0)
            .map(|row| row.turn),
        _ => None,
    })?;
    let before = WorkSettings::default();
    window.ask(Request::WorkSettings {
        before,
        after: WorkSettings {
            guard_mib: Some(10),
            ..before
        },
    })?;
    let warning = window.till("memory warning", |news| match news {
        News::Work(work) if work.can_guard => work.warning.clone(),
        _ => None,
    })?;
    ensure!(warning.chat == "c1" && warning.mib >= 10);
    ensure!(warning.name.eq_ignore_ascii_case("claude.exe"));
    let stop = |chat: &str, token: &str| Request::StopLarge {
        chat: chat.into(),
        token: token.into(),
    };
    ensure!(window.request(stop("c2", &warning.token))? == Some(Refusal::Over));
    ensure!(window.request(stop("c1", "expired"))? == Some(Refusal::Over));
    ensure!(jobs::alive(agent) && jobs::alive(command));
    window.ask(stop("c1", &warning.token))?;
    until("only the chosen command exits", || {
        (!jobs::alive(command)).then_some(())
    })?;
    ensure!(window.request(stop("c1", &warning.token))? == Some(Refusal::Over));
    ensure!(jobs::alive(agent));
    ensure!(window.ports(turn + 1, 1)?.is_none());
    ensure!(
        window.ports(turn, 2)? == Some(vec![port]),
        "missing active listener"
    );
    fs::remove_file(gate)?;
    window.till("idle agent with listener", |news| match news {
        News::Rows { rows, .. } if rows.iter().any(|r| r.chat == "c1" && r.idle_host) => Some(()),
        _ => None,
    })?;
    ensure!(
        window.ports(turn, 3)? == Some(vec![port]),
        "missing idle listener"
    );

    // The replacement talks to the old host but never acquired its handle.
    Child::kill(&mut owner)?;
    owner.wait()?;
    drop(window);
    let (mut replacement, mut window) = trial.launch()?;
    window.ask(Request::Watch { chat: "c1".into() })?;
    ensure!(window.ports(turn, 4)?.is_none());
    ensure!(jobs::alive(agent));
    fs::remove_file(listening)?;
    until("listener exited without any connection", || {
        fixtures.join("closed").exists().then_some(())
    })?;
    drop(window);
    ensure!(trial.program(ENGINE).arg("stop").status()?.success());
    ensure!(until("engine shutdown", || replacement.try_wait().ok().flatten())?.success());
    until("agent exit", || (!jobs::alive(agent)).then_some(()))?;
    Ok(())
}
