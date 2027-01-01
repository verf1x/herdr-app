//! The engine's end of a host.

use crate::Home;
use crate::host::{Frame, NoStart, Spec};
use anyhow::{Context, Result};
use client::local::Stream as UnixStream;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::thread;

#[cfg(windows)]
pub(crate) use client::job::Monitor;
#[cfg(unix)]
pub(crate) type Monitor = UnixStream;
#[cfg(unix)]
type Started = ();
#[cfg(windows)]
type Started = Option<client::job::Started>;

/// What is heard from a host.
#[derive(Debug)]
pub enum Word {
    /// It is there, and tells all it kept.
    Open(Link),
    NoStart(NoStart),
    Line {
        n: u64,
        at: u64,
        /// Written to the agent, not said by it.
        out: bool,
        line: Vec<u8>,
    },
    /// Nothing more was kept: what comes now is news.
    Now,
    /// The agent ended.
    Gone {
        n: u64,
        at: u64,
        words: String,
    },
    /// Recovery could not find a listener for a newly journalled host.
    Missing,
    /// The host itself is not there.
    Lost,
}

#[derive(Debug)]
pub struct Link(UnixStream, #[cfg(windows)] Option<Monitor>);

impl Link {
    pub(crate) fn observable(&self) -> bool {
        #[cfg(unix)]
        {
            true
        }
        #[cfg(windows)]
        {
            self.1.is_some()
        }
    }

    #[cfg(unix)]
    pub(crate) fn monitor(&self) -> Option<UnixStream> {
        self.0.try_clone().ok()
    }

    #[cfg(windows)]
    pub(crate) fn monitor(&self) -> Option<Monitor> {
        self.1.clone()
    }

    #[cfg(unix)]
    pub(crate) fn receipts(&self) -> Option<Self> {
        self.monitor().map(Self)
    }

    /// An error is told by the thread that listens.
    fn say(&self, command: &str, rest: &[u8]) {
        let mut line = Vec::with_capacity(command.len() + rest.len() + 2);
        line.extend_from_slice(command.as_bytes());
        line.push(b' ');
        line.extend_from_slice(rest);
        line.push(b'\n');
        let _ = (&self.0).write_all(&line);
    }

    pub fn write(&self, line: &[u8]) {
        self.say("write", line);
    }

    pub fn ack(&self, n: u64) {
        self.say("ack", n.to_string().as_bytes());
    }

    pub fn end(&self) {
        self.say("end", b"");
    }

    /// All final writes precede this on the same connection. Old hosts
    /// understand end too and ignore the optional argument.
    pub fn drain(&self) {
        self.say("end", b"drain");
    }

    /// Wake the listening thread even if a stale host never answers.
    pub fn abandon(&self) {
        self.dismiss();
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }

    /// Ends the agent and wants to hear nothing more of it.
    pub fn dismiss(&self) {
        self.end();
        self.ack(u64::MAX);
    }
}

/// A host left over from closing a thread already has a listening socket.
/// No replay or new reader is needed for the two final commands.
pub fn dismiss_closed(home: &Home, id: &str) {
    if let Ok(path) = home.host(id)
        && let Ok(stream) = UnixStream::connect(path)
    {
        Link(
            stream,
            #[cfg(windows)]
            None,
        )
        .dismiss();
    }
}

/// Starts a host with its agent.
pub fn start(home: &Home, id: &str, spec: Spec, tell: impl Fn(Word) + Send + 'static) {
    let (home, id) = (home.clone(), id.to_owned());
    thread::spawn(move || match begin(&home, &id, &spec) {
        Ok((Ok(started), mut host)) => {
            listen(&home, &id, 0, false, Some((&host, started)), &tell);
            let _ = host.wait();
        }
        Ok((Err(why), mut host)) => {
            let _ = host.wait();
            tell(Word::NoStart(why));
        }
        Err(e) => tell(Word::NoStart(NoStart::Other(format!("{e:#}")))),
    });
}

/// Goes on with a host an engine before this one has started.
pub fn find(home: &Home, id: &str, after: u64, tell: impl Fn(Word) + Send + 'static) {
    let (home, id) = (home.clone(), id.to_owned());
    thread::spawn(move || listen(&home, &id, after, after == 0, None, &tell));
}

fn begin(
    home: &Home,
    id: &str,
    spec: &Spec,
) -> Result<(Result<Started, NoStart>, std::process::Child)> {
    // A folder selected before a restart can be gone or replaced with a link.
    client::place::worktree::space::check(home.path(), &spec.folder)?;
    let mut command = Command::new(std::env::current_exe()?);
    client::background(&mut command)
        .args(["host", id])
        .env("HERDR_NATIVE_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    if let Some(program) = spec
        .program
        .as_ref()
        .filter(|program| crate::host::codex::eligible(program, &spec.args))
    {
        use std::os::fd::OwnedFd;
        // The engine serializes connecting and replacing a dead server.
        // The host alone will perform the handshake and send requests.
        anyhow::ensure!(
            crate::engine::folders::directory(&spec.folder).is_ok(),
            "Cannot open the folder"
        );
        let stream = crate::host::codex::connection(program)?;
        command
            .arg("--codex-channel")
            .stdin(Stdio::from(OwnedFd::from(stream)));
    }
    let mut host = command.spawn()?;
    drop(command);
    if let Some(mut stdin) = host.stdin.take() {
        stdin.write_all(&serde_json::to_vec(spec)?)?;
    }
    let mut told = String::new();
    BufReader::new(host.stdout.take().context("stdout")?).read_line(&mut told)?;
    let told: Result<Started, NoStart> =
        serde_json::from_str(&told).context("the host is silent")?;
    Ok((told, host))
}

fn listen(
    home: &Home,
    id: &str,
    after: u64,
    starting: bool,
    _started: Option<(&std::process::Child, Started)>,
    tell: &impl Fn(Word),
) {
    use std::io::ErrorKind;
    use std::time::{Duration, Instant};
    let mut missing = false;
    let heard = home.host(id).and_then(|socket| {
        // A crash between saving the run and bind() leaves a short
        // interval where the new host exists but is not listening yet.
        let until = Instant::now() + Duration::from_secs(1);
        let stream = loop {
            match UnixStream::connect(&socket) {
                Ok(stream) => break stream,
                Err(e)
                    if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
                {
                    if starting && Instant::now() < until {
                        thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    missing = starting;
                    if e.kind() == ErrorKind::ConnectionRefused {
                        let _ = std::fs::remove_file(&socket);
                    }
                    return Err(e.into());
                }
                Err(e) => return Err(e.into()),
            }
        };
        // A recovered host has no startup pipe. Keep recovery working
        // normally, but never guess an agent or job from an on-disk ID.
        #[cfg(windows)]
        let monitor = _started.and_then(|(host, binding)| binding?.monitor(host));
        let link = Link(
            stream.try_clone()?,
            #[cfg(windows)]
            monitor,
        );
        link.say("after", after.to_string().as_bytes());
        tell(Word::Open(link));
        let mut stream = BufReader::with_capacity(1 << 16, stream);
        let mut line = vec![];
        while stream.read_until(b'\n', &mut line)? > 0 {
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            match Frame::read(&line) {
                Some(Frame::In { n, at, line }) => tell(Word::Line {
                    n,
                    at,
                    out: false,
                    line: line.to_vec(),
                }),
                Some(Frame::Out { n, at, line }) => tell(Word::Line {
                    n,
                    at,
                    out: true,
                    line: line.to_vec(),
                }),
                Some(Frame::Gone { n, at, words }) => tell(Word::Gone { n, at, words }),
                Some(Frame::Now) => tell(Word::Now),
                None => {}
            }
            line.clear();
        }
        Ok(())
    });
    if let Err(e) = heard {
        eprintln!("host {id}: {e:#}");
    }
    tell(if missing { Word::Missing } else { Word::Lost });
}
