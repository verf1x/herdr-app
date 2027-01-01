//! One short-lived Codex app-server for the engine's read-only requests.
//! Working conversations keep their own hosts and journals. On Unix they
//! may opt into the same server as the helper connections.

use crate::aside::{Aside, PATIENCE};
use agents::{Agent, Asks};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Let a burst share the same process. A stalled read must not hold up the
/// other two uses of the server (the list, one conversation, the limits).
const GRACE: Duration = Duration::from_millis(350);
const SERVERS: usize = 3;
const WAITING: usize = 64;

#[derive(Clone, Default)]
pub(crate) struct Reads(Arc<Pool>);

#[derive(Default)]
struct Pool {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    next: u64,
    servers: usize,
    started: Option<Instant>,
    queue: VecDeque<Job>,
}

struct Job {
    id: u64,
    line: Value,
    till: Instant,
    reply: mpsc::Sender<Result<Value>>,
}

/// All pages of a list have one deadline, including time spent in the queue.
pub(crate) struct Read<'a> {
    pool: &'a Arc<Pool>,
    till: Instant,
}

impl Reads {
    pub fn begin(&self) -> Read<'_> {
        Read {
            pool: &self.0,
            till: Instant::now() + PATIENCE,
        }
    }
}

impl Read<'_> {
    pub fn first(&self, mut asks: Asks) -> Result<Value> {
        self.send(asks.lines.pop().context("missing Codex query")?)
    }

    pub fn send(&self, line: Value) -> Result<Value> {
        ensure!(
            matches!(
                line["method"].as_str(),
                Some("thread/list" | "thread/read" | "account/rateLimits/read")
            ),
            "expected a Codex read"
        );
        let (reply, result) = mpsc::channel();
        let id = {
            let mut state = self.pool.state.lock().unwrap();
            ensure!(state.queue.len() < WAITING, "too many queued Codex reads");
            if state.servers == 0 {
                self.pool.start(&mut state)?;
            }
            state.next += 1;
            let id = state.next;
            let job = Job {
                id,
                line,
                till: self.till,
                reply,
            };
            if job.line["method"] == "account/rateLimits/read" {
                state.queue.push_front(job);
            } else {
                state.queue.push_back(job);
            }
            self.pool.ready.notify_one();
            id
        };
        let mut queued = true;
        loop {
            let left = self.till.saturating_duration_since(Instant::now());
            let wait = if queued { left.min(GRACE) } else { left };
            match result.recv_timeout(wait) {
                Ok(answer) => return answer,
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Codex reader closed"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let mut state = self.pool.state.lock().unwrap();
            if Instant::now() >= self.till {
                state.queue.retain(|job| job.id != id);
                bail!("Codex read timed out")
            }
            // Only work that has never been sent can move to another server.
            // Taking it off the queue and deciding whether to help use one lock.
            queued = state.servers < SERVERS && state.queue.iter().any(|job| job.id == id);
            if queued && state.started.is_none_or(|at| at.elapsed() >= GRACE) {
                let _ = self.pool.start(&mut state);
            }
        }
    }
}

impl Pool {
    fn start(self: &Arc<Self>, state: &mut State) -> Result<()> {
        let pool = self.clone();
        thread::Builder::new().spawn(move || {
            let mut server = None;
            while let Some(job) = pool.next() {
                let answer = job.run(&mut server);
                let failed = answer.is_err();
                let _ = job.reply.send(answer);
                if failed {
                    server = None;
                }
            }
        })?;
        state.servers += 1;
        state.started = Some(Instant::now());
        Ok(())
    }

    fn next(&self) -> Option<Job> {
        let state = self.state.lock().unwrap();
        let (mut state, _) = self
            .ready
            .wait_timeout_while(state, GRACE, |s| s.queue.is_empty())
            .unwrap();
        if let Some(job) = state.queue.pop_front() {
            return Some(job);
        }
        state.servers -= 1;
        None
    }
}

impl Job {
    fn run(&self, server: &mut Option<Reader>) -> Result<Value> {
        ensure!(Instant::now() < self.till, "Codex read timed out");
        if server.is_none() {
            let asks = Agent::Codex.asks_limits();
            let home = crate::wsl::agent_home().unwrap_or_default();
            let mut child = Reader::start(asks.program, &home.to_string_lossy())?;
            child.until(self.till);
            let hello = call(&mut child, &asks.lines[0])?;
            if let Some(error) = hello.get("error") {
                bail!(
                    "{}",
                    error["message"]
                        .as_str()
                        .unwrap_or("Codex initialization failed")
                );
            }
            child.say(&asks.lines[1])?;
            *server = Some(child);
        }
        let child = server.as_mut().expect("started");
        child.until(self.till);
        let mut line = self.line.clone();
        line["id"] = self.id.into();
        let mut reply = call(child, &line)?;
        reply["id"] = self.line["id"].clone();
        Ok(reply)
    }
}

fn call(child: &mut Reader, line: &Value) -> Result<Value> {
    child.say(line)?;
    reply_to(line, || child.hear())
}

pub(crate) fn reply_to(line: &Value, mut hear: impl FnMut() -> Result<Value>) -> Result<Value> {
    loop {
        let reply = hear()?;
        if reply.get("method").is_none() && reply["id"] == line["id"] {
            if reply.get("result").is_none() && reply.get("error").is_none() {
                return Err(anyhow!("invalid Codex reply"));
            }
            return Ok(reply);
        }
    }
}

/// A catalogue or history read never subscribes to a thread and must
/// never answer a request for permission, even if the server broadcasts it.
pub(crate) enum Reader {
    Direct(Aside),
    #[cfg(unix)]
    Shared(Box<crate::host::codex::Queries>),
}

impl Reader {
    pub(crate) fn start(program: agents::Program, folder: &str) -> Result<Self> {
        #[cfg(unix)]
        if program.name == "codex"
            && let Some(connection) = crate::host::codex::Queries::open(&program)?
        {
            return Ok(Self::Shared(Box::new(connection)));
        }
        Ok(Self::Direct(Aside::start(program, folder)?))
    }

    fn until(&mut self, till: Instant) {
        match self {
            Self::Direct(child) => child.until(till),
            #[cfg(unix)]
            Self::Shared(queries) => queries.till = till,
        }
    }

    pub(crate) fn say(&mut self, line: &Value) -> Result<()> {
        match self {
            Self::Direct(child) => child.say(line),
            #[cfg(unix)]
            Self::Shared(queries) => queries.say(line),
        }
    }

    pub(crate) fn hear(&mut self) -> Result<Value> {
        match self {
            Self::Direct(child) => child.hear(),
            #[cfg(unix)]
            Self::Shared(queries) => queries.hear(),
        }
    }
}
