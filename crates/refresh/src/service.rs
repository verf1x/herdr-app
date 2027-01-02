//! Coordinate an exchange of engines with the running window's reconnect
//! loop. A health probe never sends Hello, so it cannot start history probes.
use crate::{
    Layout, Problem, Result,
    layout::{BIN, Guard, executable, lock},
    network::run,
};
use client::Home;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use talk::wire::{Call, Maintenance, News, Request, Transition};

fn ask(home: &Home, transition: Option<Transition>) -> Result<Maintenance> {
    let path = home.engine().map_err(|_| Problem::Engine)?;
    let socket = client::connect(path).map_err(|_| Problem::Engine)?;
    let timeout = Some(Duration::from_secs(3));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    let mut socket = BufReader::new(socket.take(4 << 20));
    let out = socket.get_mut().get_mut();
    let call = Call {
        id: 1,
        request: Request::Maintenance { transition },
    };
    serde_json::to_writer(&mut *out, &call).map_err(|_| Problem::Engine)?;
    out.write_all(b"\n")?;
    let mut line = String::new();
    socket.read_line(&mut line).map_err(|_| Problem::Engine)?;
    match serde_json::from_str(&line) {
        Ok(News::Maintenance(report)) => Ok(report),
        _ => Err(Problem::Engine),
    }
}

#[test]
fn an_engine_launch_reservation_prevents_an_idle_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at(dir.path().join("engine")).unwrap();
    let launching = home.open_start_lock().unwrap();
    launching.try_lock().unwrap();
    assert!(running(&home).unwrap());
    launching.unlock().unwrap();
    assert!(!running(&home).unwrap());

    // A detached or older engine can hold only the original lock.
    let active = home.open_lock().unwrap();
    active.try_lock().unwrap();
    assert!(running(&home).unwrap());
    active.unlock().unwrap();
    assert!(!running(&home).unwrap());
}

fn running(home: &Home) -> Result<bool> {
    // Check the launching client first. Its engine may not yet have
    // reached the normal ownership lock, or may outlive that client.
    if held(home.open_start_lock().map_err(|_| Problem::Engine)?)? {
        return Ok(true);
    }
    held(home.open_lock().map_err(|_| Problem::Engine)?)
}

fn held(lock: std::fs::File) -> Result<bool> {
    match lock.try_lock() {
        Ok(()) => {
            lock.unlock().map_err(|_| Problem::Engine)?;
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(_) => Err(Problem::Engine),
    }
}

// An engine starts holding its lock before it binds the socket and still
// holds the lock briefly after the final reply. A closed socket alone
// never establishes that it is safe to remove a version.
fn contact(home: &Home, transition: Option<Transition>) -> Result<Option<Maintenance>> {
    let end = Instant::now() + Duration::from_secs(2);
    while running(home)? {
        match ask(home, transition) {
            Ok(report) => return Ok(Some(report)),
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(Problem::Engine),
        }
    }
    Ok(None)
}

pub(crate) fn report(layout: &Layout) -> Result<Option<Maintenance>> {
    contact(&layout.engine_home()?, None)
}

pub(crate) fn ready(layout: &Layout, change: Transition) -> Result<()> {
    if let Some(report) = report(layout)? {
        allowed(&report, change)?;
    }
    Ok(())
}

fn allowed(report: &Maintenance, change: Transition) -> Result<()> {
    let compatible = change.next == Some(report.version);
    if report.preparing {
        return Err(Problem::Preparing);
    }
    if !report.busy.is_empty() && (change.idle || !compatible && change.next.is_some()) {
        return Err(Problem::Busy(report.busy.join(", ")));
    }
    if !compatible && report.windows != 0 {
        return Err(Problem::Window);
    }
    Ok(())
}

/// Test all three binaries before retiring even an idle engine. Isolate
/// self-checks from the actual profile and from inherited session variables.
pub(crate) fn check(root: &Path, wire: u32) -> Result<()> {
    let scratch = tempfile::Builder::new()
        .prefix("hn-check-")
        .tempdir_in(root)?;
    for (name, args) in [
        ("window", &["--native", "--check"][..]),
        ("herdr-native-engine", &["--check"][..]),
        ("herdr-desktop", &["--check"][..]),
    ] {
        let home = scratch.path();
        let mut command = Command::new(root.join(BIN).join(executable(name)));
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .current_dir(home)
            .env("HERDR_APP_HOME", home.join("profile"))
            .env("HERDR_NATIVE_HOME", home.join("engine"))
            .env("HERDR_KIT_STATE", home.join("state"))
            .env("HC_SESSION", format!("test-{}", std::process::id()))
            .env("HERDR_NATIVE_DEFER_PROBES", "1")
            .args(args)
            .arg(wire.to_string());
        #[cfg(windows)]
        crate::windows::check_environment(&mut command, home)?;
        if !run(&mut command, 10).unwrap_or_default() {
            return Err(Problem::Startup);
        }
    }
    Ok(())
}

pub(crate) struct Exchange<'a> {
    layout: &'a Layout,
    _guard: Guard,
    home: Home,
    running: bool,
}

impl<'a> Exchange<'a> {
    /// Only the last, atomic check can ask the engine to finish.
    pub(crate) fn begin(layout: &'a Layout, change: Transition) -> Result<Self> {
        let guard = lock(&layout.path().join("switch.lock"))?;
        let home = layout.engine_home()?;
        let report = contact(&home, Some(change))?;
        let was_running = report.is_some();
        if let Some(report) = report {
            if !report.leaving {
                allowed(&report, change)?;
                return Err(Problem::Engine);
            }
            let until = Instant::now() + Duration::from_secs(5);
            while running(&home)? {
                if Instant::now() >= until {
                    return Err(Problem::Engine);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(Self {
            layout,
            _guard: guard,
            home,
            running: was_running,
        })
    }

    pub(crate) fn resume(&self, wire: u32, commit: impl FnOnce() -> Result<()>) -> Result<()> {
        if !self.running {
            return commit();
        }
        let mut cmd = Command::new(
            self.layout
                .programs()?
                .join(executable("herdr-native-engine")),
        );
        self.layout.environment(&mut cmd)?;
        let mut child = cmd
            .arg("engine")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Problem::Startup)?;
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if child.try_wait()?.is_some() {
                return Err(Problem::Startup);
            }
            if ask(&self.home, None).is_ok_and(|report| report.version == wire) {
                if let Err(problem) = commit() {
                    // This is the exact replacement we just spawned. Retire
                    // it before returning the startup path to the old engine.
                    let _ = ask(
                        &self.home,
                        Some(Transition {
                            next: Some(wire),
                            idle: false,
                        }),
                    );
                    let till = Instant::now() + Duration::from_secs(3);
                    while child.try_wait()?.is_none() && Instant::now() < till {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if child.try_wait()?.is_none() {
                        let _ = child.kill();
                    }
                    let _ = child.wait();
                    return Err(problem);
                }
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(Problem::Startup)
    }
}

fn core_session(path: &std::path::Path, distribution: Option<&str>) -> String {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(path.as_os_str().as_encoded_bytes());
    if let Some(name) = distribution {
        digest.update([0]);
        digest.update(name.to_ascii_lowercase());
    }
    let key = format!("{:x}", digest.finalize());
    format!("desk-{}", &key[..8])
}

#[test]
fn wsl_core_sessions_follow_the_selected_machine_without_changing_the_default() {
    use sha2::Digest;
    let at = std::path::Path::new("shop");
    let old = format!(
        "{:x}",
        sha2::Sha256::digest(at.as_os_str().as_encoded_bytes())
    );
    assert_eq!(core_session(at, None), format!("desk-{}", &old[..8]));
    let guest = |name| core_session(at, Some(name));
    assert_ne!(guest("Shop"), core_session(at, None));
    assert_ne!(guest("Shop"), guest("Site"));
    assert_eq!(guest("Shop"), guest("shop"));
}

impl Layout {
    pub fn engine_home(&self) -> Result<Home> {
        Home::at(self.data().join("engine")).map_err(|_| Problem::Installation)
    }

    /// Attach only to this installation. The transport must not start a
    /// second engine or inherit the profile of a different window.
    pub fn remote_desk(&self) -> Result<Command> {
        let mut cmd = Command::new(self.programs()?.join(executable("herdr-native-engine")));
        self.environment(&mut cmd)?;
        cmd.arg("desk");
        Ok(cmd)
    }

    pub(crate) fn environment(&self, cmd: &mut Command) -> Result<()> {
        client::background(cmd);
        let data = self.data();
        let selected = if cfg!(windows) {
            client::wsl::assigned(&self.engine_home()?).map_err(|_| Problem::Installation)?
        } else {
            None
        };
        let session = core_session(self.path(), selected.as_deref());
        cmd.env("HC_SESSION", &session)
            .env("HERDR_CORE_SESSION", &session)
            .env_remove("HERDR_NATIVE_CHAT")
            .env_remove("HERDR_NATIVE_PREVIEW")
            .env("HERDR_DESKTOP_INSTALL", self.path())
            .env("HERDR_NATIVE_HOME", data.join("engine"))
            .env("HERDR_APP_HOME", data.join("profile"))
            .env("HERDR_KIT_STATE", data.join("state"));
        Ok(())
    }

    /// The window can stay alive across a compatible switch. It must start
    /// the current binary on a later reconnect, even after several updates.
    pub fn start_engine(&self, home: &Home) -> anyhow::Result<()> {
        let guard = lock(&self.path().join("switch.lock"))?;
        anyhow::ensure!(
            home.path() == self.data().join("engine"),
            "wrong engine home"
        );
        if !running(home)? {
            client::start_engine(
                &self.programs()?.join(executable("herdr-native-engine")),
                home,
            )?;
        }
        drop(guard);
        Ok(())
    }
}
