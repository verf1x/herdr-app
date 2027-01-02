//! Time the same operations as the window. See scripts/measure-native.
//! Only counts and durations are printed. No prompts are sent.
use anyhow::{Context, Result, bail, ensure};
use client::{Home, local::Stream};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use talk::wire::{Call, News, Request, VERSION};

/// A diagnostic client never starts or restarts an existing engine.
struct Probe {
    socket: BufReader<Stream>,
    next: u64,
}

impl Probe {
    fn open(socket: Stream) -> Result<Self> {
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        Ok(Self {
            socket: BufReader::new(socket),
            next: 0,
        })
    }

    fn measure(
        &mut self,
        request: Request,
        mut done: impl FnMut(News) -> Option<Value>,
    ) -> Result<Value> {
        let start = Instant::now();
        self.next += 1;
        let call = Call {
            id: self.next,
            request,
        };
        writeln!(self.socket.get_mut(), "{}", serde_json::to_string(&call)?)?;
        let mut bytes = Vec::new();
        loop {
            let remaining = Duration::from_secs(40)
                .checked_sub(start.elapsed())
                .context("engine query timed out")?;
            self.socket.get_ref().set_read_timeout(Some(remaining))?;
            bytes.clear();
            ensure!(
                self.socket.read_until(b'\n', &mut bytes)? > 0,
                "engine disconnected"
            );
            let news: News = serde_json::from_slice(&bytes)?;
            if let News::Reply {
                to,
                error: Some(reason),
            } = &news
                && *to == self.next
            {
                bail!("engine refused the diagnostic request: {reason:?}");
            }
            if let Some(value) = done(news) {
                return Ok(json!({"ms":ms(start),"result":value}));
            }
        }
    }

    fn folder(&mut self, path: &Path) -> Result<Value> {
        let path = path.canonicalize()?;
        ensure!(path.is_dir(), "expected a project folder");
        let project = client::place::wire(&path);
        let status = self.measure(
            Request::Changes {
                folder: project.clone(),
            },
            |event| match event {
                News::Changes { folder, changes } if folder == project => Some(match changes {
                    Ok(changes) => json!(changes.work.len()),
                    Err(talk::Trouble::NoRepository) => json!("outside_git"),
                    Err(_) => json!("unavailable"),
                }),
                _ => None,
            },
        )?;
        let start = Instant::now();
        let mut entries = papers::folder(&path, "")?.len();
        let docs = path.join("docs");
        if docs.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            entries += papers::folder(&path, "docs")?.len();
        }
        let tree = json!({"ms":ms(start),"result":entries});
        let mut find = |term: &str| {
            self.measure(
                Request::Find {
                    folder: project.clone(),
                    words: term.into(),
                },
                |event| match event {
                    News::Found {
                        folder,
                        words,
                        files,
                    } if folder == project && words == term => Some(json!(files.len())),
                    _ => None,
                },
            )
        };
        let cold = find("readme")?;
        let warm = find("cart")?;
        let grep = self.measure(
            Request::Grep {
                folder: project.clone(),
                words: "cart".into(),
            },
            |event| match event {
                News::Lines {
                    folder,
                    words,
                    lines,
                    more,
                } if folder == project && words == "cart" => {
                    Some(json!({"lines":lines.len(),"more":more}))
                }
                _ => None,
            },
        )?;
        Ok(json!({"status":status,"tree":tree,"find_first":cold,"find_next":warm,"grep":grep}))
    }

    fn report(mut self, paths: Vec<PathBuf>, pid: u32, fixture: bool) -> Result<Value> {
        let threads = self.measure(Request::Hello { version: VERSION }, |event| match event {
            News::Rows { rows, .. } => Some(json!(rows.len())),
            _ => None,
        })?;
        let mut folders = Vec::new();
        for path in &paths {
            folders.push(self.folder(path)?);
        }
        let mut sessions = |term: &str| {
            self.measure(Request::Past { words: term.into() }, |event| match event {
                News::Past {
                    words,
                    found,
                    looking: false,
                } if words == term => Some(json!(found.len())),
                _ => None,
            })
        };
        let recent = sessions("")?;
        let search = sessions("discount")?;
        let limits=self.measure(Request::Plans,|event|match event{
            News::Plans{plans,asking:false}=>Some(json!({"agents":plans.len(),"errors":plans.iter().filter(|(_,p)|p.error.is_some()).count()})),
            _=>None,
        })?;
        let rss = rss_kib(pid)?;
        Ok(
            json!({"stand_ins":fixture,"threads":threads,"folders":folders,"recent":recent,"search":search,"limits":limits,"engine_rss_kib":rss}),
        )
    }
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_micros() as f64 / 1000.
}

fn rss_kib(pid: u32) -> Result<u64> {
    #[cfg(unix)]
    let output = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "rss="])
        .output()?;
    #[cfg(windows)]
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("[int64]((Get-Process -Id {pid}).WorkingSet64 / 1KB)"),
        ])
        .output()?;
    ensure!(output.status.success(), "unable to read engine memory");
    Ok(std::str::from_utf8(&output.stdout)?.trim().parse()?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn peer(socket: &Stream) -> Result<u32> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    let (level, option, mut value) = (
        libc::SOL_SOCKET,
        libc::SO_PEERCRED,
        libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        },
    );
    #[cfg(target_os = "macos")]
    let (level, option, mut value) = (libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0i32);
    let mut len = size_of_val(&value) as libc::socklen_t;
    // SAFETY: this connected stream and the storage for this platform's
    // peer credentials both remain live for the duration of getsockopt.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            level,
            option,
            (&raw mut value).cast(),
            &mut len,
        )
    };
    ensure!(
        result == 0 && len as usize == size_of_val(&value),
        "cannot identify the engine process"
    );
    #[cfg(target_os = "linux")]
    let value = value.pid;
    ensure!(value > 0, "invalid engine process");
    Ok(value as u32)
}

struct StandIns {
    engine: Child,
    program: PathBuf,
    root: tempfile::TempDir,
}

impl StandIns {
    fn command(root: &Path, binary: &Path) -> Command {
        let mut cmd = Command::new(binary);
        cmd.env_clear()
            .current_dir(root)
            .env("HOME", root.join("home"))
            .env("USERPROFILE", root.join("home"))
            .env("HERDR_APP_HOME", root.join("profile"))
            .env("HERDR_NATIVE_HOME", root.join("state"))
            .env("STAND_IN_HOME", root.join("agent"))
            .env("HC_SESSION", format!("test-measure-{}", std::process::id()))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("HERDR_NATIVE_DEFER_PROBES", "1")
            .env("LANG", "en_US.UTF-8")
            .stdin(Stdio::null());
        for key in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd
    }

    fn run(mut folders: Vec<PathBuf>) -> Result<Value> {
        let seed = std::env::current_exe()?
            .with_file_name(format!("seed{}", std::env::consts::EXE_SUFFIX));
        let program = seed
            .parent()
            .and_then(Path::parent)
            .context("missing build folder")?
            .join(format!(
                "herdr-native-engine{}",
                std::env::consts::EXE_SUFFIX
            ));
        let root = tempfile::Builder::new()
            .prefix("native-measure-")
            .tempdir()?;
        let new = root.path().join("bench");
        let made = Self::command(root.path(), &seed).arg(&new).output()?;
        ensure!(
            made.status.success(),
            "could not create measurement home: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        let fixture: Value = serde_json::from_slice(&made.stdout)?;
        if folders.is_empty() {
            folders.push(new.join("work/shop"));
        }
        let home = Home::at(new.join("state"))?;
        let socket = home.engine()?;
        let engine = Self::command(&new, &program).arg("engine").spawn()?;
        let mut owner = Self {
            engine,
            program,
            root,
        };
        let start = Instant::now();
        let link = loop {
            if let Ok(stream) = client::connect(&socket) {
                break stream;
            }
            ensure!(
                owner.engine.try_wait()?.is_none(),
                "measurement engine exited"
            );
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "engine failed to open the measurement home"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let value = Probe::open(link)?.report(folders, owner.engine.id(), true)?;
        ensure!(
            value["threads"]["result"] == fixture["sessions"],
            "some saved conversations were lost"
        );
        ensure!(
            value["limits"]["result"]["errors"] == 0 && value["limits"]["result"]["agents"] == 2,
            "stand-ins did not supply both account limits"
        );
        Ok(value)
    }
}

impl Drop for StandIns {
    fn drop(&mut self) {
        if self.engine.try_wait().ok().flatten().is_none() {
            let dir = self.root.path().join("bench");
            let stopped = Self::command(&dir, &self.program)
                .arg("stop")
                .status()
                .is_ok_and(|s| s.success());
            let start = Instant::now();
            while stopped && start.elapsed() < Duration::from_secs(5) {
                if self.engine.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.engine.kill();
            let _ = self.engine.wait();
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let attached = args.next_if(|s| s == "--running").is_some();
    let folders: Vec<_> = args.map(PathBuf::from).collect();
    let value = if attached {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            ensure!(!folders.is_empty(), "name at least one folder to measure");
            let state = std::env::var_os("HERDR_NATIVE_HOME")
                .map(PathBuf::from)
                .context("set HERDR_NATIVE_HOME to a running Native profile")?;
            ensure!(
                state.is_absolute() && state.is_dir(),
                "the profile must already exist"
            );
            let socket = client::connect(Home::at(state)?.engine()?)?;
            let pid = peer(&socket)?;
            Probe::open(socket)?.report(folders, pid, false)?
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        bail!("--running requires Linux or macOS");
    } else {
        StandIns::run(folders)?
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
