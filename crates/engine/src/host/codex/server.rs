//! The server is itself an ordinary, supervised child. Its control link
//! belongs to the engine. A chat only ever owns one connection to it.
use super::super::{Home, Spec};
use crate::{
    link::{self, Link, Word},
    programs::Executable,
};
use anyhow::{Context, Result, bail, ensure};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const WATCH: &str = "codex-watch";
pub(super) const ADDRESS: &str = "codex-unix";

// One engine per process and per locked home. Only launch workers wait
// here. Each command and notification travels on its own chat's socket.
static OWNER: Mutex<Option<Pool>> = Mutex::new(None);
struct Pool {
    home: Home,
    live: Option<Server>,
}
struct Server {
    link: Link,
    events: mpsc::Receiver<Word>,
}

pub(crate) struct Owner;

impl Owner {
    pub(crate) fn enter(home: &Home) -> Self {
        let live = if home.host(WATCH).is_ok_and(|s| socket_at(&s)) {
            Server::open(home, None).ok()
        } else {
            None
        };
        *OWNER.lock().expect("Codex owner") = Some(Pool {
            home: home.clone(),
            live,
        });
        Self
    }

    pub(crate) fn stop(&mut self) {
        let pool = OWNER.lock().expect("Codex owner").take();
        if let Some(Pool {
            home,
            live: Some(server),
        }) = pool
        {
            server.stop();
            if let Ok(path) = home.host(ADDRESS) {
                let _ = remove_stale(&path);
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // A rolling engine replacement leaves the independent host alive,
        // along with every connection which is still streaming.
        let _ = OWNER.lock().expect("Codex owner").take();
    }
}

pub(crate) fn eligible(program: &Executable, args: &[String]) -> bool {
    args == ["app-server"]
        && program.agent == "codex"
        && program.prefix.is_empty()
        && program.variables.is_empty()
        && std::env::var("HERDR_NATIVE_SHARED_CODEX").as_deref() == Ok("1")
        && client::wsl::current().is_none()
        && crate::programs::profile_key("codex") == Some([0; 32])
}

pub(crate) fn connection(program: &Executable) -> Result<UnixStream> {
    let mut slot = OWNER.lock().expect("Codex owner");
    let pool = slot.as_mut().context("engine stopping")?;
    let home = &pool.home;
    let watch = home.host(WATCH)?;
    let socket = home.host(ADDRESS)?;
    if pool.live.is_none() && socket_at(&watch) {
        pool.live = Server::open(home, None).ok();
    }
    if let Some(server) = &pool.live
        && server.alive()
    {
        // The socket closes before the supervisor can reap the process.
        // Retry only a connect, before even an initialize was written.
        if let Some(stream) = server.dial(&socket)? {
            return Ok(stream);
        }
        let by = Instant::now() + Duration::from_secs(2);
        while server.alive() {
            ensure!(Instant::now() < by, "Codex socket is unavailable");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pool.live = None;
    // A reaped process may leave its socket behind. Never unlink a live
    // listener or a different kind of file.
    remove_stale(&watch)?;
    remove_stale(&socket)?;
    let folder = crate::wsl::agent_home().context("no Codex home")?;
    let spec = Spec {
        program: Some(program.clone()),
        args: vec![
            "app-server".into(),
            "--listen".into(),
            format!("unix://{}", socket.to_str().context("Codex socket path")?),
        ],
        env: crate::kit::agent_env(home, None),
        folder: folder.to_string_lossy().into_owned(),
    };
    let server = Server::open(home, Some(spec))?;
    let by = Instant::now() + Duration::from_secs(8);
    loop {
        ensure!(
            server.alive(),
            "Codex app-server ended before opening its Unix socket"
        );
        match server.dial(&socket) {
            Ok(Some(stream)) => {
                pool.live = Some(server);
                return Ok(stream);
            }
            Ok(None) => (),
            Err(error) => {
                server.stop();
                return Err(error);
            }
        }
        if Instant::now() >= by {
            server.stop();
            bail!("Codex app-server did not open its Unix socket");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn socket_at(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|info| info.file_type().is_socket())
}

// Codex 0.180 publishes a custom Unix path through a short socket in
// its private per-user directory. Never remove the target of that link.
fn rendezvous(path: &Path, info: &std::fs::Metadata) -> bool {
    let uid = unsafe { libc::geteuid() };
    if info.uid() != uid {
        return false;
    }
    if info.file_type().is_socket() {
        return true;
    }
    if !info.is_symlink() || path.file_name() != Some(ADDRESS.as_ref()) {
        return false;
    }
    let (Ok(link), Ok(tmp)) = (std::fs::read_link(path), std::fs::canonicalize("/tmp")) else {
        return false;
    };
    let parent = tmp.join(format!("codex-daemon-{uid}"));
    link.parent() == Some(&parent)
        && link
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        && std::fs::symlink_metadata(parent)
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o777 == 0o700)
}

fn remove_stale(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(info) => {
            ensure!(rendezvous(path, &info), "unexpected file at Codex socket");
            match UnixStream::connect(path) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(path)?
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if info.is_symlink() {
                        std::fs::remove_file(path)?;
                    }
                }
                _ => bail!("a Codex listener is still running"),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

impl Server {
    fn dial(&self, path: &Path) -> Result<Option<UnixStream>> {
        use std::io::ErrorKind;
        match std::fs::symlink_metadata(path) {
            Ok(info) => ensure!(rendezvous(path, &info), "unexpected Codex socket"),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        match UnixStream::connect(path) {
            Ok(stream) => {
                let control = self.link.monitor().context("missing Codex control link")?;
                ensure!(
                    crate::kin::memory::supervised_server(&control, &stream),
                    "Codex socket belongs to a different process"
                );
                Ok(Some(stream))
            }
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn open(home: &Home, spec: Option<Spec>) -> Result<Self> {
        let (output, events) = mpsc::channel();
        // The control connection carries no chat history. Receipt its
        // diagnostics and exit on the reader, even if nobody opens another
        // chat. Otherwise a crashed server leaves a host waiting forever.
        let receipts = std::sync::OnceLock::new();
        let tell = move |word| {
            if let Word::Open(link) = &word
                && let Some(copy) = link.receipts()
            {
                let _ = receipts.set(copy);
            }
            if let Word::Line { n, .. } | Word::Gone { n, .. } = &word
                && let Some(link) = receipts.get()
            {
                link.ack(*n);
                if matches!(word, Word::Line { .. }) {
                    return;
                }
            }
            let _ = output.send(word);
        };
        if let Some(spec) = spec {
            link::start(home, WATCH, spec, tell);
        } else {
            link::find(home, WATCH, 0, tell);
        }
        let by = Instant::now() + Duration::from_secs(5);
        let link = match events.recv_timeout(by.saturating_duration_since(Instant::now()))? {
            Word::Open(link) => link,
            Word::NoStart(why) => bail!("could not start Codex app-server: {why:?}"),
            _ => bail!("no Codex host"),
        };
        // A server that died between engines can still have a listening
        // host with an unreceipted exit. Wait for the end of replay.
        loop {
            match events.recv_timeout(by.saturating_duration_since(Instant::now()))? {
                Word::Now => return Ok(Self { link, events }),
                Word::Line { n, .. } => link.ack(n),
                Word::Gone { n, .. } => link.ack(n),
                _ => bail!("Codex host ended"),
            }
        }
    }

    fn alive(&self) -> bool {
        loop {
            match self.events.try_recv() {
                Ok(Word::Line { n, .. }) => self.link.ack(n),
                Ok(Word::Now) => (),
                Ok(Word::Gone { n, .. }) => {
                    self.link.ack(n);
                    self.wait_for_exit();
                    return false;
                }
                Err(mpsc::TryRecvError::Empty) => return true,
                _ => return false,
            }
        }
    }

    fn stop(self) {
        self.link.dismiss();
        self.wait_for_exit();
    }

    fn wait_for_exit(&self) {
        let by = Instant::now() + Duration::from_secs(5);
        while let Ok(word) = self
            .events
            .recv_timeout(by.saturating_duration_since(Instant::now()))
        {
            if matches!(word, Word::Lost | Word::Missing) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    #[test]
    fn unrelated_paths_are_never_replaced_or_followed() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("other");
        let listener = UnixListener::bind(&other).unwrap();
        let socket = root.path().join(ADDRESS);
        symlink(&other, &socket).unwrap();
        assert!(remove_stale(&socket).is_err());
        assert_eq!(std::fs::read_link(&socket).unwrap(), other);
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(remove_stale(&other).is_err());
        assert!(other.exists());
        drop(listener);
        // A process another test is starting can hold a copy until its exec.
        let by = Instant::now() + Duration::from_secs(5);
        while UnixStream::connect(&other).is_ok() {
            assert!(Instant::now() < by, "the closed listener still answers");
            std::thread::sleep(Duration::from_millis(5));
        }
        remove_stale(&other).unwrap();
        assert!(!other.exists());
        let ordinary = root.path().join(WATCH);
        std::fs::write(&ordinary, "shop").unwrap();
        assert!(remove_stale(&ordinary).is_err());
        assert_eq!(std::fs::read_to_string(ordinary).unwrap(), "shop");
    }
}
