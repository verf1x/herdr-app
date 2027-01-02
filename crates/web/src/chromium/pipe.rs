//! One browser for local previews. It has a private profile and two pipes,
//! with no debugging port. Only the worker waits on the browser.

use super::launch;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: u64 = 48 * 1024 * 1024;

pub(super) struct Pipe {
    child: launch::Process,
    send: Option<SyncSender<Value>>,
    _profile: tempfile::TempDir,
}

impl Pipe {
    pub fn start(
        bin: &Path,
        mut hear: impl FnMut(Option<Value>) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("hn-page-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let profile = builder.tempdir()?;
        #[cfg(windows)]
        client::private::directory(profile.path())?;
        let (child, input, mut output) = launch::spawn(bin, profile.path())?;
        let (send, receive) = mpsc::sync_channel::<Value>(256);
        let pipe = Self {
            child,
            send: Some(send),
            _profile: profile,
        };
        thread::Builder::new()
            .name("page writer".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                for message in receive {
                    bytes.clear();
                    if serde_json::to_writer(&mut bytes, &message).is_err() {
                        break;
                    }
                    bytes.push(0);
                    if output.write_all(&bytes).is_err() {
                        break;
                    }
                    if bytes.capacity() > 1024 * 1024 {
                        bytes = Vec::new();
                    }
                }
            })?;
        thread::Builder::new()
            .name("page reader".into())
            .spawn(move || {
                let mut input = BufReader::with_capacity(128 * 1024, input);
                let mut bytes = Vec::new();
                while let Ok(message) = read(&mut input, &mut bytes, LIMIT) {
                    if !hear(Some(message)) {
                        return;
                    }
                    if bytes.capacity() > 1024 * 1024 {
                        bytes = Vec::new();
                    }
                }
                hear(None);
            })?;
        Ok(pipe)
    }

    pub fn send(&self, message: Value) -> bool {
        self.send
            .as_ref()
            .is_some_and(|s| s.try_send(message).is_ok())
    }
}

fn read(from: &mut impl BufRead, buffer: &mut Vec<u8>, limit: u64) -> io::Result<Value> {
    buffer.clear();
    from.take(limit).read_until(0, buffer)?;
    if buffer.pop() != Some(0) {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    Ok(serde_json::from_slice(buffer)?)
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.send(json!({"id":0,"method":"Browser.close"}));
        self.send.take();
        // Chromium may have a dialog open or no longer service requests.
        let until = Instant::now() + Duration::from_secs(2);
        while !self.child.ended() && Instant::now() < until {
            thread::sleep(Duration::from_millis(15));
        }
        self.child.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[cfg(windows)]
    pub(super) const PEER_NAME: &str = "Shop Чай.exe";

    #[test]
    fn one_record_at_a_time_even_on_a_torn_or_oversized_reply() {
        let mut from = &b"{\"id\":1}\0{\"id\":2}\0{\"id\":3}"[..];
        let mut buffer = Vec::new();
        for n in 1..=2 {
            assert_eq!(read(&mut from, &mut buffer, 32).unwrap()["id"], n);
        }
        assert!(read(&mut from, &mut buffer, 32).is_err());
        assert!(read(&mut &b"{\"id\":4}\0"[..], &mut buffer, 5).is_err());
        assert_eq!(buffer.len(), 4);
    }

    #[test]
    #[ignore = "requires an installed Chromium browser and a private test home"]
    fn a_private_browser_answers_on_the_pipe_then_exits_with_its_profile() {
        check_installed();
    }

    pub(super) fn check_installed() {
        let bin = launch::program().expect("installed browser");
        let (send, recv) = mpsc::channel();
        let pipe = Pipe::start(&bin, move |msg| send.send(msg).is_ok()).unwrap();
        let folder = pipe._profile.path().to_owned();
        #[cfg(windows)]
        client::private::verify_directory(&folder).unwrap();
        #[cfg(unix)]
        let pid = {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o077, 0);
            pipe.child.pid() as i32
        };
        assert!(pipe.send(json!({"id":1,"method":"Browser.getVersion"})));
        let reply = recv.recv_timeout(Duration::from_secs(15));
        #[cfg(windows)]
        if !matches!(reply, Ok(Some(_))) {
            let status = pipe.child.status();
            let log = std::fs::read_to_string(folder.join("data/startup.log")).unwrap_or_default();
            eprintln!(
                "Browser {:?} exit {status:#x}, {} log lines: {}",
                bin.file_name(),
                log.lines().count(),
                log.lines()
                    .filter(|s| [
                        "error:",
                        "warning:",
                        "devtools",
                        "debugging",
                        "headless",
                        "pipereader",
                        "singleton",
                        "elevat"
                    ]
                    .iter()
                    .any(|tag| s.to_ascii_lowercase().contains(tag)))
                    .take(20)
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        let reply = reply.unwrap().expect("browser reply");
        assert_eq!(reply["id"], 1);
        assert!(reply["result"]["product"].is_string());
        assert!(!folder.join("DevToolsActivePort").exists());
        assert!(!folder.join("data/DevToolsActivePort").exists());
        drop(pipe);
        assert!(!folder.exists());
        #[cfg(unix)]
        // SAFETY: signal zero checks our child's existence without signalling it.
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    }
}

#[cfg(all(test, windows))]
mod desktop;

#[cfg(all(test, windows))]
#[test]
fn a_new_windows_process_can_use_both_ends_of_the_browser_transport() -> io::Result<()> {
    if std::env::var("HERDR_NATIVE_CONSOLE_TEST").as_deref() == Ok("github-hosted") {
        return desktop::check();
    }
    let dir = tempfile::Builder::new().prefix("test shop ").tempdir()?;
    let program = compile_peer(dir.path())?;
    check_pipe(&program)
}

#[cfg(all(test, windows))]
fn compile_peer(dir: &Path) -> io::Result<std::path::PathBuf> {
    let program = dir.join(tests::PEER_NAME);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/pipe_peer.rs");
    assert!(
        std::process::Command::new("rustc")
            .arg(source)
            .args(["--edition", "2024", "-o"])
            .arg(&program)
            .status()?
            .success()
    );
    Ok(program)
}

#[cfg(all(test, windows))]
fn check_pipe(program: &Path) -> io::Result<()> {
    let (send, receive) = mpsc::channel();
    let pipe = Pipe::start(program, move |msg| send.send(msg).is_ok())?;
    let profile = pipe._profile.path().to_path_buf();
    let message = json!({"id": 13, "method": "Browser.getVersion", "label": "Чай"});
    assert!(pipe.send(message.clone()));
    assert_eq!(
        receive.recv_timeout(Duration::from_secs(8)),
        Ok(Some(message))
    );
    drop(pipe);
    assert!(!profile.exists());
    Ok(())
}
