//! One explicit SSH connection, with no background reconnect or replay.
//! Neither endpoint opens a listener. Only a fixed command goes in argv.
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

pub const HEADER: &str = "Herdr-Native-Chats/1";
pub const MAX_CALL: usize = 768 * 1024;
const MAX_BATCH: usize = 4_000_000;

pub fn host(value: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.bytes().any(|b| b.is_ascii_alphanumeric())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    value.len() <= 255
        && match value.split_once('@') {
            Some((user, host)) => part(user) && part(host),
            None => part(value),
        }
}

fn ssh(target: &str) -> Option<Command> {
    if !host(target) {
        return None;
    }
    #[cfg(unix)]
    let mut command = Command::new("/usr/bin/ssh");
    #[cfg(windows)]
    let mut command = {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        Command::new(std::path::Path::new(&root).join("System32/OpenSSH/ssh.exe"))
    };
    super::background(&mut command).args([
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oUpdateHostKeys=no",
        "-oConnectTimeout=12",
        "-oConnectionAttempts=1",
        "-oServerAliveInterval=20",
        "-oServerAliveCountMax=3",
        "-oControlMaster=no",
        "-oControlPath=none",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oPermitLocalCommand=no",
        "-oRequestTTY=no",
        "--",
        target,
        "herdr-desktop",
        "--engine",
        "desk",
    ]);
    Some(command)
}

/// A closed or truncated pipe never yields a command, even valid JSON.
pub fn line(input: &mut impl BufRead, limit: usize) -> io::Result<String> {
    let mut s = String::new();
    let n = input.take(limit as u64 + 2).read_line(&mut s)?;
    if n == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if s.pop() != Some('\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if s.ends_with('\r') {
        s.pop();
    }
    if s.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(s)
}

pub enum Event {
    Packets(Vec<Value>),
    Closed,
}

enum Signal {
    Ready,
    End,
}

pub struct Connection {
    commands: SyncSender<String>,
    stop: mpsc::Sender<Signal>,
}

impl Connection {
    pub fn open(target: &str, receive: impl FnMut(Event) -> bool + Send + 'static) -> Option<Self> {
        Self::start(ssh(target)?, receive)
    }

    fn start(
        mut cmd: Command,
        mut receive: impl FnMut(Event) -> bool + Send + 'static,
    ) -> Option<Self> {
        let (stop, ended) = mpsc::channel();
        let (commands, inbox) = mpsc::sync_channel::<String>(4);
        let done = stop.clone();
        std::thread::Builder::new()
            .name("remote chats".into())
            .spawn(move || {
                let Ok(mut child) = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    receive(Event::Closed);
                    return;
                };
                let mut writer = child.stdin.take().expect("piped");
                let mut reader = BufReader::new(child.stdout.take().expect("piped"));
                let finished = done.clone();
                let write = std::thread::Builder::new()
                    .name("send to remote".into())
                    .spawn(move || {
                        if writeln!(writer, "{HEADER}").is_ok() {
                            while let Ok(command) = inbox.recv() {
                                if writeln!(writer, "{command}").is_err() {
                                    break;
                                }
                            }
                        }
                        let _ = finished.send(Signal::End);
                    });
                let read = std::thread::Builder::new()
                    .name("read remote".into())
                    .spawn(move || {
                        let _ = read_packets(
                            &mut reader,
                            |packets| receive(Event::Packets(packets)),
                            &done,
                        );
                        let _ = done.send(Signal::End);
                        receive(Event::Closed);
                    });
                if read.is_ok()
                    && write.is_ok()
                    && matches!(
                        ended.recv_timeout(Duration::from_secs(20)),
                        Ok(Signal::Ready)
                    )
                {
                    let _ = ended.recv();
                }
                // Closing a panel must also stop a blocked read or write.
                let _ = child.kill();
                let _ = child.wait();
            })
            .ok()?;
        Some(Self { commands, stop })
    }

    pub fn post(&self, request: &Value) -> bool {
        let Ok(line) = serde_json::to_string(request) else {
            return false;
        };
        line.len() <= MAX_CALL && self.commands.try_send(line).is_ok()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stop.send(Signal::End);
    }
}

fn read_packets(
    input: &mut impl BufRead,
    mut receive: impl FnMut(Vec<Value>) -> bool,
    state: &mpsc::Sender<Signal>,
) -> io::Result<()> {
    if line(input, HEADER.len())? != HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut first = true;
    loop {
        let frame = line(input, MAX_BATCH)?;
        let batch: Vec<Value> = serde_json::from_str(&frame)?;
        if batch.len() > 4096
            || batch.iter().any(|message| {
                !message.is_object()
                    || match message.get("id") {
                        Some(id) => {
                            !id.is_u64() || !message["ok"].is_boolean() || !first && *id == 0
                        }
                        None => !message["ev"].is_string() || !message["data"].is_object(),
                    }
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if first {
            if !batch.first().is_some_and(|hello| {
                hello["id"] == 0 && hello["ok"] == true && hello["data"].is_array()
            }) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let _ = state.send(Signal::Ready);
            first = false;
        }
        if !receive(batch) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_literal_destination_and_the_fixed_command_reach_ssh() {
        for target in [
            "", "-F", "a;rm", "a --help", "a\nb", "u@-o", "a@@b", "@a", "a:22", "a/b", "u@.",
        ] {
            assert!(ssh(target).is_none());
        }
        for target in ["shop", "user@shop-a", "127.0.0.1"] {
            let command = ssh(target).unwrap();
            let args = command
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.ends_with(&["--", target, "herdr-desktop", "--engine", "desk"]));
            for arg in [
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oUpdateHostKeys=no",
                "-oClearAllForwardings=yes",
                "-oForwardAgent=no",
                "-oPermitLocalCommand=no",
            ] {
                assert!(args.contains(&arg));
            }
        }
    }

    #[test]
    fn malformed_events_cannot_reach_the_window_or_acknowledge_a_message() {
        let start = format!("{HEADER}\n[{{\"id\":0,\"ok\":true,\"data\":[]}}]\n");
        for bad in [
            "null",
            "123",
            r#"{"id":1}"#,
            r#"{"id":0,"ok":true}"#,
            r#"{"ev":"chats","data":false}"#,
        ] {
            let frame = format!("{start}[{bad}]\n");
            let (tx, rx) = mpsc::channel();
            let mut events = 0;
            assert!(
                read_packets(
                    &mut frame.as_bytes(),
                    |_| {
                        events += 1;
                        true
                    },
                    &tx
                )
                .is_err()
            );
            assert!(matches!(rx.try_recv(), Ok(Signal::Ready)));
            assert_eq!(events, 1);
        }
    }

    #[test]
    fn framing_requires_a_greeting_and_a_complete_bounded_line() {
        assert_eq!(line(&mut &b"abc\r\n"[..], 3).unwrap(), "abc");
        for bad in ["abc", "abcd\n", "abc\r\r\n"] {
            assert!(line(&mut bad.as_bytes(), 3).is_err());
        }
        for bad in [
            "[]\n",
            "banner\n[]\n",
            &format!("{HEADER}\n[1]"),
            &format!("{HEADER}\n[]\n"),
            &format!("{HEADER}\n[{{\"id\":0,\"ok\":true}}]\n"),
        ] {
            let (tx, rx) = mpsc::channel();
            assert!(
                read_packets(&mut bad.as_bytes(), |_| panic!("unexpected batch"), &tx).is_err()
            );
            assert!(rx.try_recv().is_err());
        }
    }
}
