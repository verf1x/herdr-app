//! The host: a process that holds one agent and outlives the engine.
//!
//! It numbers every line that went between the app and the agent, in both
//! directions and in one row, and keeps those the engine has not saved yet. An
//! engine that comes after a crash asks for the rest and misses nothing. The
//! host knows nothing of what the lines say.
//!
//! The engine writes to it: `after <n>` first, then `write <line>`, `ack <n>`
//! and `end`. It writes to the engine a [`Frame`] a line.

use crate::Home;
use crate::kin;
#[cfg(windows)]
use crate::kin::Child;
#[cfg(unix)]
use crate::kin::Who;
use crate::now;
use anyhow::{Context, Result};
use client::local::{Listener as UnixListener, Stream as UnixStream};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
#[cfg(unix)]
use std::process::Child;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
pub(crate) mod codex;

/// Lines the engine has not saved. More of them, and the agent waits.
const KEPT: usize = 32 << 20;
/// One write to the engine, and what a host that lives for days keeps for the next lines.
const MUCH: usize = 256 << 10;
/// Do not keep whole burst-sized buffers around between turns.
const WARM: usize = 32 << 10;
/// The agent's last complaints that are kept.
const WORDS: usize = 4096;
/// How long one is asked to end before it is made to.
const PATIENCE: Duration = Duration::from_secs(4);
/// No engine and not a word of the agent for so long: nobody will come.
const FORGOTTEN: Duration = Duration::from_secs(3600);

/// What to start.
#[derive(Clone, Serialize, Deserialize)]
pub struct Spec {
    pub(crate) program: Option<crate::programs::Executable>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub folder: String,
}

/// Why an agent was not started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoStart {
    NoFolder,
    NoProgram,
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame<'a> {
    /// The agent said this.
    In { n: u64, at: u64, line: &'a [u8] },
    /// This was written to it.
    Out { n: u64, at: u64, line: &'a [u8] },
    /// It ended, with these last complaints.
    Gone { n: u64, at: u64, words: String },
    /// All that was kept is told, from here on it is news.
    Now,
}

const IN: u8 = b'<';
const OUT: u8 = b'>';
const GONE: u8 = b'x';

impl<'a> Frame<'a> {
    /// `<number> <time> <kind> <line>`.
    pub fn read(line: &'a [u8]) -> Option<Self> {
        if line == b"now" {
            return Some(Self::Now);
        }
        let mut parts = line.splitn(4, |b| *b == b' ');
        let mut number = || std::str::from_utf8(parts.next()?).ok()?.parse().ok();
        let (n, at) = (number()?, number()?);
        let (kind, line) = (parts.next()?, parts.next()?);
        Some(match kind {
            [IN] => Self::In { n, at, line },
            [OUT] => Self::Out { n, at, line },
            [GONE] => Self::Gone {
                n,
                at,
                words: serde_json::from_slice(line).ok()?,
            },
            _ => return None,
        })
    }
}

/// The lines the engine has not saved, end to end: a long answer is tens of
/// thousands of them, and an allocator keeps what was freed in small pieces.
#[derive(Default)]
struct Row {
    bytes: VecDeque<u8>,
    /// How long each of them is. The last one has the number `last`.
    lens: VecDeque<usize>,
    last: u64,
    acked: u64,
    /// Complete writes from the engine waiting for the agent writer to
    /// give them a number. A new engine must replay them before "now".
    pending: usize,
    /// The agent's end is one of them.
    gone: bool,
}

impl Row {
    fn push(&mut self, kind: u8, line: &[u8]) {
        self.last += 1;
        let head = format!("{} {} {} ", self.last, now(), kind as char);
        self.bytes.extend(head.as_bytes());
        self.bytes.extend(line);
        self.bytes.push_back(b'\n');
        self.lens.push_back(head.len() + line.len() + 1);
        self.gone |= kind == GONE;
    }

    /// How many of the lines have a number up to `n`.
    fn up_to(&self, n: u64) -> usize {
        self.lens
            .len()
            .saturating_sub(self.last.saturating_sub(n) as usize)
    }

    fn forget(&mut self, n: u64) {
        self.acked = self.acked.max(n);
        let size: usize = self.lens.drain(..self.up_to(n)).sum();
        self.bytes.drain(..size);
        if self.bytes.capacity() > WARM && self.bytes.len() < WARM / 2 {
            self.bytes.shrink_to(WARM);
        }
        if self.lens.capacity() > 512 && self.lens.len() < 256 {
            self.lens.shrink_to(512);
        }
    }

    /// The lines after `n`, about as many as go in one write, and the number of the last.
    fn after(&self, n: u64, lines: &mut Vec<u8>) -> u64 {
        let from = self.up_to(n);
        let (mut size, mut count) = (0, 0);
        for len in self.lens.range(from..) {
            if size > 0 && size + len > MUCH {
                break;
            }
            (size, count) = (size + len, count + 1);
        }
        let left: usize = self.lens.range(from..).sum();
        let start = self.bytes.len() - left;
        lines.clear();
        lines.reserve(size);
        let (one, two) = self.bytes.as_slices();
        lines.extend_from_slice(&one[start.min(one.len())..(start + size).min(one.len())]);
        let at = |n: usize| n.saturating_sub(one.len());
        lines.extend_from_slice(&two[at(start)..at(start + size)]);
        let first = self.last - (self.lens.len() - from) as u64;
        first + count
    }
}

const STOP: u8 = 1;
const DRAIN: u8 = 2;

struct Shared {
    row: Mutex<Row>,
    news: Condvar,
    /// The last word of the agent, or the last time the engine was here.
    seen: Mutex<Instant>,
    here: AtomicBool,
    /// Something may have been started since the tree was looked at.
    stirred: AtomicBool,
    ending: AtomicU8,
}

impl Shared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            row: Mutex::default(),
            news: Condvar::new(),
            seen: Mutex::new(Instant::now()),
            here: AtomicBool::new(false),
            stirred: AtomicBool::new(true),
            ending: AtomicU8::new(0),
        })
    }

    fn row(&self) -> MutexGuard<'_, Row> {
        self.row.lock().expect("no panic with it held")
    }

    fn add(&self, kind: u8, line: &[u8]) {
        let mut row = self.row();
        // One larger than all that may be kept still goes, alone.
        while kind == IN && row.bytes.len() + line.len() > KEPT && !row.lens.is_empty() {
            row = self.news.wait(row).expect("no panic with it held");
        }
        if kind == OUT {
            row.pending -= 1;
        }
        row.push(kind, line);
        drop(row);
        self.news.notify_all();
    }

    fn ack(&self, n: u64) {
        self.row().forget(n);
        self.news.notify_all();
    }

    fn touch(&self) {
        *self.seen.lock().expect("no panic with it held") = Instant::now();
        self.stirred.store(true, Relaxed);
    }
}

/// Runs until the agent has ended and the engine knows of it.
pub fn run(home: &Home, id: &str) -> Result<()> {
    listen(home, id, |listener| {
        let spec: Spec = serde_json::from_reader(std::io::stdin().lock())?;
        let started = start(&spec);
        #[cfg(unix)]
        report(started.as_ref().map(|_| ()));
        #[cfg(windows)]
        {
            // Only our launching engine owns this private pipe and a
            // process handle for this host. The values never enter replay.
            let result = started
                .as_ref()
                .map(|child| client::wsl::current().is_none().then(|| child.started()));
            report(result);
        }
        if let Ok(child) = started {
            hold(child, listener);
        }
        Ok(())
    })
}

#[cfg(unix)]
pub fn channel(home: &Home, id: &str) -> Result<()> {
    listen(home, id, |listener| {
        let started = codex::Channel::inherited();
        report(started.as_ref().map(|_| ()));
        if let Ok(channel) = started {
            channel.hold(listener);
        }
        Ok(())
    })
}

fn listen(home: &Home, id: &str, serve: impl FnOnce(UnixListener) -> Result<()>) -> Result<()> {
    // The engine may end, its terminal may close: that is not about the agent.
    #[cfg(unix)]
    kin::orphan::begin()?;
    // Before WSL, which may take seconds: a recovering engine looks for the
    // socket for one, then starts another agent.
    let socket = home.host(id)?;
    let listener = UnixListener::bind(&socket).with_context(|| format!("{}", socket.display()))?;
    let result = match client::wsl::activate(home, &[]) {
        Ok(()) => serve(listener),
        Err(why) => {
            // Take the whole request first, the engine reads after writing it.
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            report::<()>(Err(&NoStart::Other(format!("{why:#}"))));
            Err(why)
        }
    };
    let _ = std::fs::remove_file(&socket);
    result
}

fn report<T: Serialize>(told: Result<T, &NoStart>) {
    // A replacement engine may already be waiting on the socket. A
    // broken startup pipe must not strand the child or discard its host.
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        serde_json::to_string(&told).expect("a start result")
    );
}

// A preview must never fall back to a real agent on PATH. Resolve again
// at launch, then execute the stand-in directly with the requested argv[0].
fn agent_command(program: &str) -> Result<Command, NoStart> {
    // A missing stand-in must stay missing even when PATH includes an
    // installation outside the throwaway home.
    if std::env::var_os("STAND_IN_HOME").is_some()
        && client::wsl::current().is_none()
        && !Path::new(program).is_absolute()
    {
        return Err(NoStart::NoProgram);
    }
    let Some(preview) = std::env::var_os("HERDR_NATIVE_PREVIEW") else {
        return Ok(Command::new(program));
    };
    preview_command(Path::new(program), Path::new(&preview))
}

fn preview_command(program: &Path, binary: &Path) -> Result<Command, NoStart> {
    if !program.is_absolute() || program.canonicalize().ok().as_deref() != Some(binary) {
        return Err(NoStart::NoProgram);
    }
    #[cfg(windows)]
    return Ok(Command::new(binary));
    #[cfg(unix)]
    {
        let mut command = Command::new(binary);
        command.arg0(program);
        Ok(command)
    }
}

/// A CLI can be a script whose interpreter is installed next to it. Keep
/// the private kit and the person's own choices ahead of that fallback.
pub(crate) fn include_program_dir(cmd: &mut Command, program: &Path) {
    let Some(dir) = program.parent().filter(|dir| dir.is_absolute()) else {
        return;
    };
    let path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v.map(ToOwned::to_owned))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let mut dirs = std::env::split_paths(&path)
        .filter(|p| !p.as_os_str().is_empty())
        .collect::<Vec<_>>();
    if !dirs.iter().any(|d| d == dir) {
        dirs.push(dir.to_owned());
    }
    if let Ok(path) = std::env::join_paths(dirs) {
        cmd.env("PATH", path);
    }
}

pub(crate) fn configured(program: &crate::programs::Executable) -> Result<Command, NoStart> {
    if client::wsl::current().is_some() && !program.path.starts_with('/') {
        return Err(NoStart::NoProgram);
    }
    let mut command = agent_command(&program.path)?;
    command.args(&program.prefix);
    for (key, _) in std::env::vars_os() {
        if is_others(&key.to_string_lossy()) {
            command.env_remove(key);
        }
    }
    for (target, source) in &program.variables {
        if is_others(target) || is_others(source) {
            return Err(NoStart::Other("Reserved agent environment variable".into()));
        }
        let value = std::env::var_os(source)
            .ok_or_else(|| NoStart::Other(format!("Missing environment variable {source}")))?;
        command.env(target, value);
    }
    Ok(command)
}

#[cfg(unix)]
fn agent_niceness(inherited: i32) -> i32 {
    // A window can itself have been launched with nice. Never promote a
    // process at the bottom of the range, even on a system that allows +20.
    inherited.max(inherited.saturating_add(5).clamp(5, 19))
}

pub(crate) fn start(spec: &Spec) -> Result<Child, NoStart> {
    let program = spec.program.as_ref().ok_or(NoStart::NoProgram)?;
    if let Err(why) = crate::engine::folders::directory(&spec.folder) {
        return Err(if why == talk::wire::Refusal::MissingFolder {
            NoStart::NoFolder
        } else {
            NoStart::Other(format!("Cannot open the folder {}", spec.folder))
        });
    }
    let mut command = configured(program)?;
    command.args(&spec.args).current_dir(&spec.folder);
    #[cfg(unix)]
    command.process_group(0);
    command.envs(spec.env.iter().map(|(k, v)| (k, v)));
    include_program_dir(&mut command, Path::new(&program.path));
    if let Some(row) = agents::ACP.iter().find(|row| row.id == program.agent) {
        setup_acp(&mut command, spec, program, row)?;
    }
    let mut command = crate::wsl::command(command, Some(&spec.folder))
        .map_err(|why| NoStart::Other(why.to_string()))?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // An arbitrary wrapper can echo a forwarded value before the protocol
        // starts. Raw startup diagnostics normally end up in the journal.
        .stderr(if program.variables.is_empty() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    // Keep an agent's build below the window even if the launcher
    // already runs at reduced priority. Sandboxes can disallow changes.
    #[cfg(unix)]
    {
        // SAFETY: zero selects the calling process only. The child adjusts
        // itself after fork and before exec without allocating.
        unsafe {
            let priority = agent_niceness(libc::getpriority(libc::PRIO_PROCESS, 0));
            command.pre_exec(move || {
                libc::setpriority(libc::PRIO_PROCESS, 0, priority);
                Ok(())
            });
        }
    }
    kin::spawn(&mut command).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => NoStart::NoProgram,
        _ => NoStart::Other(e.to_string()),
    })
}

/// Only OpenCode needs a version check before initialize. Its permission
/// setting has a different name and format starting in version 2.
fn opencode_version(program: &crate::programs::Executable) -> Result<String, NoStart> {
    const FAIL: &str = "Could not determine OpenCode version for permission rules";
    let fail = || NoStart::Other(FAIL.into());
    let mut command = crate::wsl::command(configured(program)?, None)
        .map_err(|why| NoStart::Other(why.to_string()))?;
    command.arg("--version");
    if client::wsl::current().is_some() {
        let said = client::wsl::ask(&mut command, Duration::from_secs(5))
            .map_err(|why| NoStart::Other(format!("{FAIL}: {why:#}")))?;
        return version_in(&said).ok_or_else(fail);
    }
    let mut child = kin::spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            NoStart::NoProgram
        } else {
            fail()
        }
    })?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail());
            }
        }
    }
    let mut bytes = [0; 4096];
    let mut stdout = child.stdout.take().unwrap();
    // A launcher may leave a descendant holding the pipe open.
    #[cfg(windows)]
    child.kill().map_err(|_| fail())?;
    #[cfg(unix)]
    use std::os::fd::AsRawFd;
    #[cfg(unix)]
    if unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(fail());
    }
    let len = stdout.read(&mut bytes).map_err(|_| fail())?;
    version_in(&bytes[..len]).ok_or_else(fail)
}

fn version_in(said: &[u8]) -> Option<String> {
    String::from_utf8_lossy(said)
        .split_whitespace()
        .rev()
        .find(|v| {
            v.trim_start_matches('v')
                .split_once('.')
                .is_some_and(|(major, _)| major.parse::<u32>().is_ok())
        })
        .map(str::to_owned)
}

fn setup_acp(
    cmd: &mut Command,
    spec: &Spec,
    program: &crate::programs::Executable,
    row: &agents::AcpRow,
) -> Result<(), NoStart> {
    use serde_json::{Value, json};
    cmd.env_remove("HERDR_ACP_RULES");
    for key in row.unset {
        cmd.env_remove(key);
    }
    if !spec
        .env
        .iter()
        .any(|(k, v)| k == "HERDR_ACP_RULES" && v == row.id)
    {
        return Ok(());
    }
    if row.id == "kilo" {
        cmd.env(
            "KILO_PERMISSION",
            json!({"edit":"ask","bash":"ask","question":"deny"}).to_string(),
        );
    } else if agents::older(&opencode_version(program)?, "2.0.0") {
        cmd.env(
            "OPENCODE_PERMISSION",
            json!({"edit":"ask","bash":"ask"}).to_string(),
        );
    } else {
        let mut config = client::wsl::current()
            .is_none()
            .then(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok())
            .flatten()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(Value::is_object)
            .unwrap_or(json!({}));
        let mut rules = config["permissions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for action in ["shell", "edit"] {
            rules.push(json!({"action":action,"resource":"*","effect":"ask"}));
        }
        config["permissions"] = rules.into();
        cmd.env("OPENCODE_CONFIG_CONTENT", config.to_string());
    }
    Ok(())
}

/// The agent must not think it runs inside the terminal or the app that started the engine.
pub(crate) fn is_others(key: &str) -> bool {
    const OWN: [&str; 9] = [
        "HERDR_NATIVE_CHAT",
        crate::THRIFT,
        "HERDR_KIT_CHAT",
        "CODEX_THREAD_ID",
        "CLAUDECODE",
        "CLAUDE_PID",
        "CLAUDE_EFFORT",
        "CLAUDE_AGENT_SDK_VERSION",
        "CLAUDE_CODE_ENTRYPOINT",
    ];
    const FAMILIES: [&str; 9] = [
        "HC_",
        "ORCA_",
        "CLAUDE_CODE_SESSION",
        "CLAUDE_CODE_CHILD",
        "CLAUDE_CODE_MESSAGING",
        "CLAUDE_CODE_EXECPATH",
        "CLAUDE_CODE_STARTER",
        "CLAUDE_CODE_ARTIFACT",
        "CLAUDE_CODE_EMIT",
    ];
    OWN.contains(&key) || FAMILIES.iter().any(|f| key.starts_with(f))
}

fn expose(listener: UnixListener, input: impl Fn(Option<Vec<u8>>) + Send + 'static) -> Arc<Shared> {
    let shared = Shared::new();
    let serves = shared.clone();
    thread::spawn(move || {
        for engine in listener.incoming().flatten() {
            // One after another: what the last one wrote before its end comes first.
            serve(&serves, engine, &input);
        }
    });
    shared
}

fn hold(mut child: Child, listener: UnixListener) {
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (to_agent, lines) = mpsc::channel::<Option<Vec<u8>>>();
    let close = to_agent.clone();
    let shared = expose(listener, move |line| {
        // The supervisor decides when to close stdin after recording children.
        if line.is_some() {
            let _ = to_agent.send(line);
        }
    });
    let feeds = shared.clone();
    thread::spawn(move || feed(&feeds, stdin.expect("piped"), lines));
    let hears = shared.clone();
    let (said, all_said) = mpsc::channel::<()>();
    thread::spawn(move || {
        hear(&hears, stdout.expect("piped"));
        drop(said);
    });
    let complaints = thread::spawn(move || stderr.map(complaints).unwrap_or_default());

    #[cfg(unix)]
    {
        let me = child.id() as i32;
        let mut kin = BTreeSet::new();
        watch(&shared, &mut child, me, &mut kin, close);
        kin::orphan::remaining(&mut kin);
        kin::end(&kin, Duration::from_secs(1));
        #[cfg(target_os = "linux")]
        kin::orphan::reap(me);
    }
    #[cfg(windows)]
    watch(&shared, &mut child, close);
    // What it said just before the end is still to be read. A command it left
    // behind may hold its output open: its own end counts.
    let _ = all_said.recv_timeout(Duration::from_secs(1));
    let till = Instant::now() + Duration::from_millis(300);
    while !complaints.is_finished() && Instant::now() < till {
        thread::sleep(Duration::from_millis(5));
    }
    let words = if complaints.is_finished() {
        complaints.join().unwrap_or_default()
    } else {
        String::new()
    };
    finish(&shared, &words);
}

fn finish(shared: &Shared, words: &str) {
    let words = serde_json::to_vec(words.trim()).expect("a string");
    shared.add(GONE, &words);
    shared.touch();
    let mut row = shared.row();
    while row.acked < row.last && !forgotten(shared) {
        let wait = shared.news.wait_timeout(row, Duration::from_secs(10));
        row = wait.expect("no panic with it held").0;
    }
}

fn forgotten(shared: &Shared) -> bool {
    let seen = *shared.seen.lock().expect("no panic with it held");
    !shared.here.load(Relaxed) && seen.elapsed() > FORGOTTEN
}

/// Replacing a complete observation with an empty scan of a dead agent
/// would lose the processes that were reparented during the scan. Until
/// Child::try_wait reaps the agent its PID cannot belong to another process.
#[cfg(unix)]
fn refresh_children(me: i32, known: &mut BTreeSet<Who>, scan: impl FnOnce(i32) -> BTreeSet<Who>) {
    let found = scan(me);
    if Who::of(me).is_some() {
        *known = found;
    } else {
        known.extend(found);
    }
}

/// Until the agent ends, by itself or not.
#[cfg(unix)]
fn watch(
    shared: &Shared,
    child: &mut Child,
    me: i32,
    kin: &mut BTreeSet<Who>,
    close: mpsc::Sender<Option<Vec<u8>>>,
) {
    let agent = Who::of(me);
    let mut looked = Instant::now();
    let mut asked: Option<Instant> = None;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        let wait = match asked {
            None if shared.ending.load(Relaxed) != 0 || forgotten(shared) => {
                refresh_children(me, kin, kin::under);
                if shared.ending.load(Relaxed) == DRAIN {
                    // Record children before closing stdin. Final requests
                    // get a bounded chance to arrive ahead of the signal.
                    let _ = close.send(None);
                    let till = Instant::now() + Duration::from_millis(150);
                    while Instant::now() < till {
                        if let Ok(Some(_)) = child.try_wait() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                }
                // A detached nohup can share the agent's process group.
                // Ask only the agent. Its surviving commands are identified
                // individually once it has stopped.
                if let Some(agent) = agent {
                    agent.signal(libc::SIGTERM);
                }
                asked = Some(Instant::now());
                continue;
            }
            Some(at) if at.elapsed() > PATIENCE => {
                kin.extend(kin::under(me));
                // This directly owned child is still unreaped. Its pid
                // cannot have been assigned to a different process.
                let _ = child.kill();
                Duration::from_millis(20)
            }
            Some(_) => Duration::from_millis(20),
            None => Duration::from_millis(250),
        };
        // One that ends by itself takes the way to its children with it. An
        // agent that says nothing seldom starts anything.
        let rest = kin::interval(shared.stirred.load(Relaxed));
        if asked.is_none() && looked.elapsed() > rest {
            shared.stirred.store(false, Relaxed);
            #[cfg(target_os = "linux")]
            kin::orphan::reap(me);
            refresh_children(me, kin, kin::under);
            looked = Instant::now();
        }
        let row = shared.row();
        drop(shared.news.wait_timeout(row, wait));
    }
}

/// Closing stdin gives a cooperative agent time to finish. A plugin that
/// outlives the launcher is still part of this host's job.
#[cfg(windows)]
fn watch(shared: &Shared, child: &mut Child, close: mpsc::Sender<Option<Vec<u8>>>) {
    let mut asked = None;
    while let Ok(None) = child.try_wait() {
        let wait = match asked {
            None if shared.ending.load(Relaxed) != 0 || forgotten(shared) => {
                let _ = close.send(None);
                asked = Some(Instant::now() + PATIENCE);
                continue;
            }
            Some(end) if Instant::now() >= end => break,
            Some(_) => Duration::from_millis(20),
            None => Duration::from_millis(250),
        };
        drop(shared.news.wait_timeout(shared.row(), wait));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn feed(shared: &Shared, mut stdin: ChildStdin, lines: mpsc::Receiver<Option<Vec<u8>>>) {
    while let Ok(Some(mut line)) = lines.recv() {
        // It has its number before the agent can answer it.
        shared.add(OUT, &line);
        line.push(b'\n');
        if stdin.write_all(&line).is_err() {
            // The end of the agent is told by the end of the agent.
            return;
        }
        shared.touch();
    }
}

fn hear(shared: &Shared, stdout: ChildStdout) {
    let mut stdout = BufReader::with_capacity(1 << 16, stdout);
    let mut line = vec![];
    while matches!(stdout.read_until(b'\n', &mut line), Ok(1..)) {
        while line.last().is_some_and(u8::is_ascii_whitespace) {
            line.pop();
        }
        // Whatever is not a message is noise.
        if line.first() == Some(&b'{') {
            shared.add(IN, &line);
            shared.touch();
        }
        line.clear();
        line.shrink_to(1 << 16);
    }
}

fn complaints(mut stderr: impl Read) -> String {
    // A read can end halfway through a character. Decode only once after
    // draining the pipe, retaining the last 4 KiB even for an unbroken line.
    let mut tail = VecDeque::with_capacity(WORDS);
    let mut piece = [0u8; WORDS];
    loop {
        match stderr.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => {
                tail.drain(..(tail.len() + n).saturating_sub(WORDS));
                tail.extend(&piece[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let bytes = tail.make_contiguous();
    let first = bytes
        .iter()
        .position(|b| b & 0xc0 != 0x80)
        .unwrap_or(bytes.len());
    let mut words = String::from_utf8_lossy(&bytes[first..]).into_owned();
    talk::keep_end(&mut words, WORDS);
    words
}

fn serve(shared: &Arc<Shared>, engine: UnixStream, to_agent: &impl Fn(Option<Vec<u8>>)) {
    let Ok(out) = engine.try_clone() else { return };
    let mut commands = BufReader::new(&engine);
    let mut line = vec![];
    let mut teller = None;
    shared.here.store(true, Relaxed);
    let left = Arc::new(AtomicBool::new(false));
    while matches!(commands.read_until(b'\n', &mut line), Ok(1..)) {
        if line.pop() != Some(b'\n') {
            // Cut off in the middle: it was never said.
            break;
        }
        let (command, rest) = match line.iter().position(|b| *b == b' ') {
            Some(at) => (&line[..at], &line[at + 1..]),
            None => (&line[..], &[][..]),
        };
        let number = || std::str::from_utf8(rest).ok()?.parse::<u64>().ok();
        match (command, number()) {
            (b"after", Some(n)) if teller.is_none() => {
                shared.ack(n);
                let (shared, left) = (shared.clone(), left.clone());
                let Ok(out) = out.try_clone() else { break };
                teller = Some(thread::spawn(move || tell(&shared, out, n, &left)));
            }
            (b"ack", Some(n)) => shared.ack(n),
            (b"write", _) => {
                shared.row().pending += 1;
                to_agent(Some(rest.to_vec()));
            }
            (b"end", _) => {
                let kind = if rest == b"drain" { DRAIN } else { STOP };
                shared.ending.store(kind, Relaxed);
                to_agent(None);
                shared.news.notify_all();
            }
            _ => {}
        }
        line.clear();
        line.shrink_to(1 << 16);
    }
    left.store(true, Relaxed);
    let _ = out.shutdown(std::net::Shutdown::Both);
    // Taken and let go, so the teller either waits already or sees that the engine left.
    drop(shared.row());
    shared.news.notify_all();
    if let Some(teller) = teller {
        let _ = teller.join();
    }
    shared.touch();
    shared.here.store(false, Relaxed);
}

/// Tells the engine every line after `n`, in their order.
fn tell(shared: &Shared, mut engine: UnixStream, mut n: u64, left: &AtomicBool) {
    let mut news = false;
    let mut lines = Vec::new();
    loop {
        let all = {
            let mut row = shared.row();
            loop {
                if left.load(Relaxed) {
                    return;
                }
                if row.last > n || !news && (row.pending == 0 || row.gone) {
                    break;
                }
                row = shared.news.wait(row).expect("no panic with it held");
            }
            n = row.after(n, &mut lines);
            n == row.last && (row.pending == 0 || row.gone)
        };
        if engine.write_all(&lines).is_err() {
            return;
        }
        if !all {
            continue;
        }
        lines.clear();
        if lines.capacity() > WARM {
            lines.shrink_to(WARM);
        }
        if !std::mem::replace(&mut news, true) && engine.write_all(b"now\n").is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn replay_includes_a_write_waiting_for_the_host_writer() {
        let shared = Shared::new();
        let (send, input) = mpsc::channel();
        let connect = || {
            let (mut link, other) = UnixStream::pair().unwrap();
            let (serving, send) = (shared.clone(), send.clone());
            let task =
                thread::spawn(move || serve(&serving, other, &|line| send.send(line).unwrap()));
            writeln!(link, "after 0").unwrap();
            (BufReader::new(link), task)
        };
        let (mut first, old) = connect();
        let mut line = String::new();
        first.read_line(&mut line).unwrap();
        assert_eq!(line, "now\n");
        writeln!(first.get_mut(), "write approval").unwrap();
        drop(first);
        old.join().unwrap();
        let waiting = input.recv().unwrap().unwrap();

        // The writer consumed the packet but has not numbered it yet.
        let (mut second, current) = connect();
        second
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        line.clear();
        let before = second.read_line(&mut line);
        shared.add(OUT, &waiting);
        assert!(
            matches!(before, Err(ref e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "{line}"
        );
        second
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        second.read_line(&mut line).unwrap();
        assert!(
            line.starts_with("1 ") && line.ends_with(" > approval\n"),
            "{line}"
        );
        line.clear();
        second.read_line(&mut line).unwrap();
        assert_eq!(line, "now\n");
        drop(second);
        current.join().unwrap();
    }

    #[test]
    fn long_stderr_keeps_only_the_end_and_preserves_split_utf8() {
        let marker = "🛒 ошибка";
        let bytes = format!("{}{}", "x".repeat(256 * WORDS - 1), marker);
        let got = complaints(bytes.as_bytes());
        assert_eq!(got.len(), WORDS);
        assert!(got.ends_with(marker));
        let words = "€".repeat(6000);
        let tail = complaints(words.as_bytes());
        assert_eq!(tail, "€".repeat(WORDS / 3));
        assert!(complaints(&[0xff; 9000][..]).len() <= WORDS);
    }

    #[cfg(unix)]
    #[test]
    fn a_background_launcher_never_promotes_its_agent() {
        for inherited in -20..=20 {
            let expected = agent_niceness(inherited);
            assert!(expected >= 5 && expected >= inherited);
            if inherited < 19 {
                assert!(expected > inherited && expected <= 19);
            }
        }
        assert_eq!(agent_niceness(0), 5);
        assert_eq!(agent_niceness(10), 15);
    }

    #[test]
    #[cfg(unix)]
    #[ignore = "a measurement of the release build"]
    fn cost_of_watching_an_agent_and_its_children() {
        fn cpu() -> Duration {
            let mut t = std::mem::MaybeUninit::uninit();
            let error =
                unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, t.as_mut_ptr()) };
            assert_eq!(error, 0);
            let t = unsafe { t.assume_init() };
            Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
        }

        // Only this shell knows its four children. Closing its input makes
        // it reap them, even if a measurement fails in the middle.
        let mut agent = Command::new("/bin/sh")
            .args([
                "-c",
                r#"
                jobs=
                for i in 1 2 3 4; do /bin/sleep 60 & jobs="$jobs $!"; done
                echo ready
                read -r done
                exec 2>/dev/null
                kill $jobs
                wait
            "#,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let id = agent.id() as i32;
        let mut ready = String::new();
        BufReader::new(agent.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let mut children = BTreeSet::new();
        let mut samples = [Duration::ZERO; 7];
        for sample in &mut samples {
            let began = cpu();
            for _ in 0..64 {
                refresh_children(id, &mut children, kin::under);
                assert_eq!(children.len(), 4);
            }
            *sample = (cpu() - began) / 64;
        }
        assert!(agent.wait().unwrap().success());
        assert!(children.iter().all(|who| !who.alive()));
        samples.sort_unstable();
        let scan = samples[samples.len() / 2];
        let busy = scan.div_duration_f64(kin::interval(true)) * 1000.;
        let idle = scan.div_duration_f64(kin::interval(false)) * 1000.;
        println!(
            "one agent with four children, median of 7 sets of 64 scans: {scan:?} CPU per scan, {busy:.3} ms/s busy, {idle:.3} ms/s quiet"
        );
        assert!(busy <= 1.0 && idle <= 0.1);
    }

    #[test]
    #[cfg(unix)]
    fn stopping_during_a_scan_keeps_the_last_known_children() {
        let mut parent = Command::new("sleep").arg("20").spawn().unwrap();
        let me = parent.id() as i32;
        let marker = Who::of(std::process::id() as i32).unwrap();
        let mut seen = BTreeSet::from([marker]);
        refresh_children(me, &mut seen, |_| BTreeSet::new());
        assert!(seen.is_empty());
        seen.insert(marker);
        refresh_children(me, &mut seen, |_| {
            parent.kill().unwrap();
            parent.wait().unwrap();
            BTreeSet::new()
        });
        assert_eq!(seen, BTreeSet::from([marker]));
    }

    #[test]
    fn preview_will_not_launch_a_system_or_substituted_agent() {
        let binary = std::env::current_exe().unwrap().canonicalize().unwrap();
        let other = Path::new("/bin/sh");
        assert!(preview_command(Path::new("codex"), &binary).is_err());
        assert!(preview_command(other, &binary).is_err());
        let cmd = preview_command(&binary, &binary).unwrap();
        assert_eq!(Path::new(cmd.get_program()), binary);
    }

    #[test]
    fn the_cli_directory_comes_last_and_the_parent_session_stays_out() {
        for key in [
            "HERDR_NATIVE_CHAT",
            "HERDR_KIT_CHAT",
            "HC_SESSION",
            "ORCA_AGENT",
            "CODEX_THREAD_ID",
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_AGENT_SDK_VERSION",
        ] {
            assert!(is_others(key), "{key}");
        }
        for key in [
            "HOME",
            "SHELL",
            "USER",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "HERDR_NATIVE_HOME",
        ] {
            assert!(!is_others(key), "{key}");
        }
        let base = std::env::temp_dir();
        let program = base.join("shop/tools/bin/agent");
        let mut cmd = Command::new(&program);
        let mut before = vec![
            base.join("shop/private/bin"),
            base.join("usr/bin"),
            Path::new("").to_owned(),
            base.join("bin"),
        ];
        cmd.env("PATH", std::env::join_paths(&before).unwrap());
        for _ in 0..2 {
            include_program_dir(&mut cmd, &program);
        }
        let value = cmd
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .unwrap()
            .1
            .unwrap();
        before.remove(2);
        before.push(base.join("shop/tools/bin"));
        assert_eq!(value, std::env::join_paths(&before).unwrap());
    }

    #[test]
    fn lines_go_out_in_order_and_in_parts() {
        let mut row = Row::default();
        let line = vec![b'a'; MUCH / 3];
        let (mut n, mut told) = (0, 0);
        let mut lines = Vec::new();
        for round in 0..50 {
            for _ in 0..round % 5 {
                row.push(IN, &line);
            }
            while n < row.last {
                let last = row.after(n, &mut lines);
                let numbers: Vec<u64> = lines
                    .split_inclusive(|b| *b == b'\n')
                    .map(|l| match Frame::read(l.strip_suffix(b"\n").unwrap()) {
                        Some(Frame::In { n, line: l, .. }) if l == line => n,
                        other => panic!("{other:?}"),
                    })
                    .collect();
                assert_eq!(numbers, (n + 1..=last).collect::<Vec<_>>());
                assert!(numbers.len() <= 3);
                (n, told) = (last, told + numbers.len());
            }
            // The engine saves later than it hears.
            row.forget(n.saturating_sub(2));
            assert_eq!(row.lens.len() as u64, row.last.min(2));
        }
        assert_eq!(told, 100);
        row.forget(row.last);
        assert_eq!((row.bytes.len(), row.lens.len()), (0, 0));
        assert!(row.bytes.capacity() <= WARM);
        // Said before the engine asked, and asked for once more.
        assert_eq!(row.after(row.last, &mut lines), row.last);
        assert!(lines.is_empty());
        assert_eq!(row.after(row.last + 7, &mut lines), row.last);
        assert!(lines.is_empty());
    }

    #[test]
    fn a_line_larger_than_a_write_goes_alone() {
        let mut row = Row::default();
        row.push(IN, &vec![b'b'; 2 * MUCH]);
        row.push(IN, b"{}");
        let mut lines = Vec::new();
        let last = row.after(0, &mut lines);
        assert_eq!((lines.len() > 2 * MUCH, last), (true, 1));
        assert_eq!(row.after(1, &mut lines), 2);
        assert!(lines.len() < MUCH);
    }
}
