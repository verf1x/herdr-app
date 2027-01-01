//! An agent's program asked for something apart from any conversation.

use crate::host::{self, Spec};
use crate::programs;
use agents::Program;
use anyhow::{Context, Result, anyhow};
use serde_json::Value;
#[cfg(unix)]
use std::io;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
#[cfg(windows)]
mod windows;
use std::thread;
use std::time::{Duration, Instant};
#[cfg(windows)]
pub use windows::Aside;

/// An agent with many plugins takes seconds to start.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);
/// One that was told to go and stays is ended.
const LEAVES: Duration = Duration::from_secs(2);
/// Of its last complaint.
const WORDS: usize = 300;

/// The program ends with this value, and with it all that it began.
#[cfg(unix)]
pub struct Aside {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr: Option<ChildStderr>,
    line: Vec<u8>,
    errors: Complaints,
    till: Instant,
}

impl Aside {
    pub fn start(program: Program, folder: &str) -> Result<Self> {
        let child = host::start(&Spec {
            program: programs::executable(&program.name),
            args: program.args,
            env: program.env,
            folder: folder.to_owned(),
        })
        .map_err(|e| anyhow!("{e:?}"))?;
        Self::piped(child)
    }

    pub fn renew(&mut self) {
        self.until(Instant::now() + PATIENCE);
    }

    pub fn until(&mut self, till: Instant) {
        self.till = till;
    }

    pub fn hear(&mut self) -> Result<Value> {
        self.more(self.till).ok_or_else(|| self.failed())
    }
}

#[cfg(unix)]
impl Aside {
    fn piped(mut child: Child) -> Result<Self> {
        let mut process = Self {
            stdin: child.stdin.take(),
            stdout: BufReader::new(child.stdout.take().expect("piped")),
            stderr: child.stderr.take(),
            line: Vec::new(),
            errors: Complaints::default(),
            till: Instant::now() + PATIENCE,
            child,
        };
        // A plugin can inherit any of these pipes. A read, a write or a
        // reader's join must never hold the catalogue past its deadline.
        nonblocking(process.stdin.as_ref().expect("piped"))?;
        nonblocking(process.stdout.get_ref())?;
        if let Some(stderr) = &process.stderr {
            nonblocking(stderr)?;
        }
        process.renew();
        Ok(process)
    }

    pub fn say(&mut self, line: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        let mut left = &bytes[..];
        while !left.is_empty() {
            if Instant::now() >= self.till {
                return Err(self.failed());
            }
            let stdin = self.stdin.as_mut().context("piped")?;
            match stdin.write(left) {
                Ok(0) => return Err(self.failed()),
                Ok(n) => left = &left[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let fd = stdin.as_raw_fd();
                    if !self.ready(fd, libc::POLLOUT, self.till) {
                        return Err(self.failed());
                    }
                }
                Err(_) => return Err(self.failed()),
            }
        }
        Ok(())
    }

    pub fn more(&mut self, till: Instant) -> Option<Value> {
        while Instant::now() < till {
            self.complaints();
            let chunk = match self.stdout.fill_buf() {
                Ok(chunk) => chunk,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if self.ready(self.stdout.get_ref().as_raw_fd(), libc::POLLIN, till) {
                        continue;
                    }
                    break;
                }
                Err(_) => break,
            };
            let eof = chunk.is_empty();
            let newline = memchr::memchr(b'\n', chunk);
            let take = newline.unwrap_or(chunk.len());
            self.line.extend_from_slice(&chunk[..take]);
            self.stdout.consume(take + usize::from(newline.is_some()));
            if newline.is_some() || eof {
                let value = serde_json::from_slice(&self.line).ok();
                self.line.clear();
                if self.line.capacity() > 1024 * 1024 {
                    self.line = Vec::new();
                }
                if value.is_some() || eof {
                    return value;
                }
            }
        }
        None
    }

    // Drain both streams fairly even if one of them never stops.
    fn ready(&mut self, fd: i32, events: i16, till: Instant) -> bool {
        loop {
            let Some(left) = till.checked_duration_since(Instant::now()) else {
                return false;
            };
            let mut fds = [
                libc::pollfd {
                    fd,
                    events,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.stderr.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let millis = left.as_millis().clamp(1, i32::MAX as u128) as i32;
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, millis) };
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return false;
            }
            if fds[1].revents != 0 {
                self.complaints();
            }
            if fds[0].revents != 0 {
                return true;
            }
        }
    }

    fn complaints(&mut self) {
        let Some(stderr) = self.stderr.as_mut() else {
            return;
        };
        let mut buf = [0; 8192];
        match stderr.read(&mut buf) {
            Ok(0) => self.stderr = None,
            Ok(n) => self.errors.push(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => self.stderr = None,
        }
    }

    fn failed(&mut self) -> anyhow::Error {
        self.end();
        // Drain what was already on the pipe without waiting for another writer.
        for _ in 0..32 {
            if self.stderr.is_none() {
                break;
            }
            self.complaints();
        }
        self.errors.error()
    }

    fn end(&mut self) {
        if self.stdin.take().is_none() {
            return;
        }
        let till = self.till.min(Instant::now() + LEAVES);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < till {
            thread::sleep(Duration::from_millis(20));
        }
        // It leads a group of its own: whatever it began goes with it.
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Complaints {
    last: String,
    complaint: Vec<u8>,
}

impl Complaints {
    fn push(&mut self, buf: &[u8]) {
        for part in buf.split_inclusive(|&b| b == b'\n') {
            let keep = part
                .len()
                .min((4 * WORDS).saturating_sub(self.complaint.len()));
            self.complaint.extend_from_slice(&part[..keep]);
            if part.last() == Some(&b'\n') {
                let words = String::from_utf8_lossy(&self.complaint);
                if !words.trim().is_empty() {
                    self.last = talk::clip(words.trim(), WORDS);
                }
                self.complaint.clear();
            }
        }
    }

    fn error(&self) -> anyhow::Error {
        let partial = String::from_utf8_lossy(&self.complaint);
        if !partial.trim().is_empty() {
            anyhow!(talk::clip(partial.trim(), WORDS))
        } else if !self.last.is_empty() {
            anyhow!(self.last.clone())
        } else {
            anyhow!("no answer")
        }
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(unix)]
fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn helper(script: &str) -> Aside {
        Aside::start(
            Program {
                name: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                env: vec![],
            },
            std::env::temp_dir().to_str().unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn replies_survive_noise_full_pipes_and_incomplete_lines() {
        let mut h = helper(
            r#"
            printf 'garbage\n{"ready":1}\n'
            i=0
            while [ "$i" -lt 10000 ]; do echo "loading the catalogue" >&2; i=$((i+1)); done
            read -r line
            printf '%s\n[1' "$line"
            read -r line
            printf ',2]'
        "#,
        );
        assert_eq!(h.hear().unwrap()["ready"], 1);
        let message = Value::String("x".repeat(512 * 1024));
        h.say(&message).unwrap();
        assert_eq!(h.hear().unwrap(), message);
        assert_eq!(h.more(Instant::now() + Duration::from_millis(80)), None);
        h.say(&Value::Null).unwrap();
        assert_eq!(h.hear().unwrap(), serde_json::json!([1, 2]));
        assert_eq!(h.hear().unwrap_err().to_string(), "loading the catalogue");
    }

    #[test]
    fn the_last_error_is_available_without_a_newline_or_an_answer() {
        let mut h = helper("printf 'first\\n  \\nlast' >&2");
        assert_eq!(h.hear().unwrap_err().to_string(), "last");
        let mut h = helper("exit 0");
        assert_eq!(h.hear().unwrap_err().to_string(), "no answer");
    }

    #[test]
    fn the_deadline_applies_to_noise_and_to_a_full_input_pipe() {
        for (write, command) in [
            (false, "while :; do echo noise; done"),
            (true, "exec sleep 6"),
        ] {
            let mut h = helper(&format!("echo trouble >&2; echo 1; {command}"));
            assert_eq!(h.hear().unwrap(), 1);
            let start = Instant::now();
            h.till = start + Duration::from_millis(150);
            let error = if write {
                h.say(&Value::String("x".repeat(512 * 1024))).unwrap_err()
            } else {
                h.hear().unwrap_err()
            };
            assert_eq!(error.to_string(), "trouble");
            assert!(start.elapsed() < Duration::from_secs(3));
            assert!(h.child.try_wait().unwrap().is_some());
        }
    }
}
