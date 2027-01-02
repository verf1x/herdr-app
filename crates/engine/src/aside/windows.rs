//! Standard Windows pipes are synchronous. Keep blocking I/O off the
//! catalogue worker and let its private job close inherited pipe handles.
use super::*;
use crate::kin::Child;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

pub struct Aside {
    child: Child,
    input: Option<SyncSender<(Vec<u8>, Sender<bool>)>>,
    output: Receiver<Value>,
    errors: Receiver<Complaints>,
    pub(super) till: Instant,
}

impl Aside {
    pub(super) fn piped(mut child: Child) -> Result<Self> {
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take();
        let (input, writes) = mpsc::sync_channel::<(Vec<u8>, Sender<bool>)>(1);
        let (lines, output) = mpsc::sync_channel(2);
        let (done, errors) = mpsc::channel();

        thread::Builder::new().spawn(move || {
            for (bytes, reply) in writes {
                if reply.send(stdin.write_all(&bytes).is_ok()).is_err() {
                    break;
                }
            }
        })?;
        thread::Builder::new().spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            while matches!(
                reader.by_ref().take(64 << 20).read_until(b'\n', &mut line),
                Ok(1..)
            ) {
                if line.len() == 64 << 20 && !line.ends_with(b"\n") {
                    break;
                }
                if let Ok(value) = serde_json::from_slice(&line)
                    && lines.send(value).is_err()
                {
                    break;
                }
                line.clear();
                line.shrink_to(1024 * 1024);
            }
        })?;
        thread::Builder::new().spawn(move || {
            let mut errors = Complaints::default();
            let mut buf = [0; 8192];
            if let Some(mut stderr) = stderr {
                while let Ok(n @ 1..) = stderr.read(&mut buf) {
                    errors.push(&buf[..n]);
                }
            }
            let _ = done.send(errors);
        })?;
        Ok(Self {
            child,
            input: Some(input),
            output,
            errors,
            till: Instant::now() + PATIENCE,
        })
    }

    pub fn say(&mut self, line: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        let (reply, arrived) = mpsc::channel();
        if Instant::now() >= self.till
            || self
                .input
                .as_ref()
                .context("piped")?
                .try_send((bytes, reply))
                .is_err()
            || arrived.recv_timeout(self.till.saturating_duration_since(Instant::now())) != Ok(true)
        {
            return Err(self.failed());
        }
        Ok(())
    }

    pub fn more(&mut self, till: Instant) -> Option<Value> {
        let left = till.checked_duration_since(Instant::now())?;
        self.output.recv_timeout(left).ok()
    }

    pub(super) fn failed(&mut self) -> anyhow::Error {
        self.end();
        self.errors
            .recv_timeout(Duration::from_millis(100))
            .unwrap_or_default()
            .error()
    }

    pub(super) fn end(&mut self) {
        if self.input.take().is_none() {
            return;
        }
        let till = self.till.min(Instant::now() + LEAVES);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < till {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn pipe_fixture() {
        let Ok(mode) = std::env::var("HN_PIPE_FIXTURE") else {
            return;
        };
        if mode == "blocked" {
            thread::sleep(Duration::from_secs(10));
            return;
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        // Drain more than a pipe buffer from stderr before the reply.
        eprintln!("{}", "x".repeat(256 << 10));
        let input: Value = serde_json::from_str(&line).unwrap();
        println!("\n{input}");
        std::io::stdout().flush().unwrap();
    }

    fn fixture(mode: &str) -> Result<Aside> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args([
                "--exact",
                "aside::windows::tests::pipe_fixture",
                "--nocapture",
            ])
            .env("HN_PIPE_FIXTURE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Aside::piped(crate::kin::spawn(&mut command)?)
    }

    #[test]
    fn windows_catalogue_drains_stderr_and_binds_reads_and_writes_to_the_deadline() -> Result<()> {
        let mut echo = fixture("echo")?;
        let line = serde_json::json!({"model":"shop"});
        echo.say(&line)?;
        assert_eq!(echo.hear()?, line);
        for write in [false, true] {
            let mut probe = fixture("blocked")?;
            let start = Instant::now();
            probe.till = start + Duration::from_millis(200);
            if write {
                assert!(probe.say(&Value::String("x".repeat(1 << 20))).is_err());
            } else {
                assert!(probe.hear().is_err());
            }
            assert!(start.elapsed() < Duration::from_secs(4));
            assert!(probe.child.try_wait()?.is_some());
        }
        Ok(())
    }
}
