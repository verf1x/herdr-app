//! Optional local Codex app-server connections on Unix.
mod route;
mod server;
use super::*;
use serde_json::Value;
pub(crate) use server::{Owner, connection, eligible};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::os::unix::net::UnixStream as Local;
use tungstenite::Message;
use tungstenite::WebSocket;

pub(super) struct Channel(WebSocket<Local>);
impl Channel {
    pub(super) fn inherited() -> Result<Self, NoStart> {
        use std::os::fd::AsFd;
        let fd = std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| NoStart::Other(e.to_string()))?;
        upgrade(Local::from(fd))
            .map(Self)
            .map_err(|why| NoStart::Other(why.to_string()))
    }

    pub(super) fn hold(mut self, listener: UnixListener) {
        let Ok((read, wake)) = UnixDatagram::pair() else {
            return;
        };
        if wake.set_nonblocking(true).is_err() {
            return;
        }
        let (send, recv) = mpsc::channel();
        let shared = expose(listener, move |line| {
            let _ = send.send(line);
            // A full wake buffer already guarantees a wake-up.
            let _ = wake.send(&[1]);
        });
        let outcome = self.run(&shared, read, recv);
        drop(self);
        finish(
            &shared,
            if outcome.is_ok() {
                ""
            } else {
                "Codex connection closed"
            },
        );
    }

    fn run(
        &mut self,
        shared: &Shared,
        wake: UnixDatagram,
        lines: mpsc::Receiver<Option<Vec<u8>>>,
    ) -> Result<()> {
        let mut route = route::Route::default();
        let socket = self.0.get_ref().as_raw_fd();
        let mut fds = [
            libc::pollfd {
                fd: socket,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        'session: loop {
            if forgotten(shared) {
                break;
            }
            while let Ok(next) = lines.try_recv() {
                let Some(line) = next else {
                    break 'session;
                };
                let text = String::from_utf8(line)?;
                let value: Value = serde_json::from_str(&text)?;
                route.wrote(&value);
                shared.add(OUT, text.as_bytes());
                self.0.get_mut().set_nonblocking(false)?;
                if value["method"] == "thread/backgroundTerminals/clean"
                    || value["method"] == "thread/unsubscribe"
                {
                    for stop in route.interrupts() {
                        self.0.send(Message::text(stop.to_string()))?;
                    }
                }
                self.0.send(Message::text(text))?;
                shared.touch();
            }
            // Drain frames already buffered during the previous read.
            // Give control back to the writer even under a continuous stream.
            self.0.get_mut().set_nonblocking(true)?;
            let mut messages = 0;
            while messages < 64 {
                match self.0.read() {
                    Ok(Message::Text(text)) => {
                        if let Ok(value) = serde_json::from_str(&text)
                            && route.accepts(&value)
                        {
                            shared.add(IN, text.as_bytes());
                            shared.touch();
                        }
                    }
                    Ok(Message::Close(_)) => anyhow::bail!("Codex ended the connection"),
                    Ok(_) => (),
                    Err(tungstenite::Error::Io(e))
                        if e.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        break;
                    }
                    Err(why) => return Err(why.into()),
                }
                messages += 1;
            }
            if messages == 64 {
                continue;
            }
            // Both descriptors are owned for this entire loop. There is
            // no timer polling the server between turns.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, 10_000) } < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e.into());
                }
                continue;
            }
            if fds[1].revents != 0 {
                wake.recv(&mut [0])?;
            }
        }
        self.0.get_mut().set_nonblocking(false)?;
        for line in route.leave() {
            route.wrote(&line);
            self.0.send(Message::text(line.to_string()))?;
        }
        // The server can still be writing the clean-up reply. Closing the
        // socket under it may prevent it reading the following unsubscribe.
        let by = Instant::now() + Duration::from_millis(500);
        while route.awaiting_leave() {
            let Some(left) = by
                .checked_duration_since(Instant::now())
                .filter(|t| !t.is_zero())
            else {
                break;
            };
            self.0.get_ref().set_read_timeout(Some(left))?;
            match self.0.read() {
                Ok(Message::Text(text)) => {
                    if let Ok(line) = serde_json::from_str(&text) {
                        route.accepts(&line);
                    }
                }
                Ok(Message::Close(_)) | Err(_) => break,
                _ => (),
            }
        }
        let _ = self.0.close(None);
        Ok(())
    }
}

fn upgrade(stream: Local) -> Result<WebSocket<Local>> {
    stream.peer_addr()?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let (ws, _) = tungstenite::client("ws://localhost/", stream)
        .map_err(|_| anyhow::anyhow!("Codex refused a local WebSocket connection"))?;
    Ok(ws)
}

pub(crate) struct Queries {
    socket: WebSocket<Local>,
    pub(crate) till: Instant,
}

impl Queries {
    pub(crate) fn open(program: &agents::Program) -> Result<Option<Self>> {
        let Some(program) =
            crate::programs::executable(&program.name).filter(|p| eligible(p, &program.args))
        else {
            return Ok(None);
        };
        let till = Instant::now() + crate::aside::PATIENCE;
        Ok(Some(Self {
            socket: upgrade(connection(&program)?)?,
            till,
        }))
    }

    fn left(&self) -> Result<Duration> {
        self.till
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .context("Codex read timed out")
    }

    pub(crate) fn say(&mut self, line: &Value) -> Result<()> {
        self.socket
            .get_ref()
            .set_write_timeout(Some(self.left()?))?;
        self.socket.send(Message::text(line.to_string()))?;
        Ok(())
    }

    pub(crate) fn hear(&mut self) -> Result<Value> {
        loop {
            self.socket.get_ref().set_read_timeout(Some(self.left()?))?;
            match self.socket.read()? {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text)?;
                    if value.get("method").is_none() && value.get("id").is_some() {
                        return Ok(value);
                    }
                }
                Message::Close(_) => anyhow::bail!("Codex reader closed"),
                _ => (),
            }
        }
    }
}
