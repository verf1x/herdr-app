//! Windows and other programs that speak with the engine.

mod backlog;
use backlog::Frame;
use client::local::{Listener as UnixListener, Stream as UnixStream};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use talk::wire::News;

/// One that is so far behind is let go: it comes back and gets all anew.
const BEHIND: usize = 64 << 20;

/// Count even those waiting for the engine loop or draining a final reply.
/// A single descriptor serves the reader, writer and cancellation.
pub struct Connection {
    stream: UnixStream,
    opening: client::Opening,
    _slot: Arc<()>,
}

#[cfg(windows)]
fn room() -> usize {
    96
}

#[cfg(unix)]
fn room() -> usize {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: limit is a live, writable rlimit. Never raise the hard limit.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return 64;
    }
    let soft = limit.rlim_cur;
    limit.rlim_cur = limit.rlim_max.min(8192);
    // SAFETY: same resource and hard limit as the successful getrlimit.
    if soft >= limit.rlim_cur || unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        limit.rlim_cur = soft;
    }
    // Leave room for the journal, hosts, searches and file watches. Each
    // window also needs two threads, so bound their number on large systems.
    (limit.rlim_cur / 2).clamp(1, 96) as usize
}

/// Held inside the engine lock. No caller can connect to this run until
/// the complete new key is in place. A crash leaves both names to the next run.
pub struct Endpoint<'a> {
    path: &'a Path,
    opening: client::Opening,
}

impl<'a> Endpoint<'a> {
    pub fn publish(path: &'a Path) -> std::io::Result<Self> {
        let mut opening = [b'\n'; 33];
        uuid::Uuid::new_v4()
            .simple()
            .encode_lower(&mut opening[..32]);
        client::replace_private(&path.with_extension("key"), &opening)?;
        Ok(Self { path, opening })
    }
}

impl Drop for Endpoint<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path);
        let _ = std::fs::remove_file(self.path.with_extension("key"));
    }
}

pub fn listen(
    endpoint: &Endpoint<'_>,
    listener: UnixListener,
    accept: impl Fn(u64, Arc<Connection>) -> bool + Send + 'static,
) {
    let capacity = room();
    let opening = endpoint.opening;
    thread::spawn(move || {
        let slots = Arc::new(());
        for (n, incoming) in listener.incoming().enumerate() {
            match incoming {
                Ok(stream) => {
                    if Arc::strong_count(&slots) > capacity {
                        continue;
                    }
                    let client = Connection {
                        stream,
                        opening,
                        _slot: slots.clone(),
                    };
                    if !accept(n as u64, Arc::new(client)) {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                // EMFILE and ENFILE last until somebody closes a file.
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
    });
}

pub struct Client {
    lines: mpsc::Sender<Frame>,
    behind: Arc<AtomicUsize>,
    connection: Arc<Connection>,
    /// It has said who it is.
    pub known: bool,
    pub first_due: Option<Instant>,
    pub viewing: Option<String>,
}

#[derive(Default)]
pub struct Clients(HashMap<u64, Client>);

impl Clients {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `heard` gets its lines, and None when it is gone.
    pub fn add(
        &mut self,
        id: u64,
        connection: Arc<Connection>,
        heard: impl Fn(Option<Vec<u8>>) + Send + 'static,
    ) -> std::io::Result<()> {
        let (lines, to_write) = mpsc::channel::<Frame>();
        let behind = Arc::new(AtomicUsize::new(0));
        let (writer, wrote) = (connection.clone(), behind.clone());
        thread::Builder::new().spawn(move || {
            let mut out = &writer.stream;
            while let Ok(line) = to_write.recv() {
                let Ok(bytes) = line.write(&mut out, &to_write, wrote.load(Relaxed)) else {
                    break;
                };
                wrote.fetch_sub(bytes, Relaxed);
            }
            let _ = out.shutdown(std::net::Shutdown::Both);
        })?;
        let reader = connection.clone();
        thread::Builder::new().spawn(move || {
            let mut input = BufReader::new(&reader.stream);
            // Bound the first read, even for an incomplete HTTP request.
            // No line reaches the engine loop until this exact prefix.
            let mut opening = [0; 33];
            if input.read_exact(&mut opening).is_err() || opening != reader.opening {
                heard(None);
                return;
            }
            let mut line = vec![];
            while matches!(input.read_until(b'\n', &mut line), Ok(1..)) {
                heard(Some(std::mem::take(&mut line)));
            }
            heard(None);
        })?;
        let client = Client {
            lines,
            behind,
            connection,
            known: false,
            first_due: Some(Instant::now() + Duration::from_secs(5)),
            viewing: None,
        };
        self.0.insert(id, client);
        Ok(())
    }

    /// A stalled caller cannot keep a slot with an unfinished first line.
    /// Kit and the terminal also use this socket without a window greeting.
    pub fn expire(&mut self, now: Instant) -> Option<Instant> {
        self.0
            .values_mut()
            .filter_map(|client| {
                let at = client.first_due?;
                if at > now {
                    return Some(at);
                }
                client.first_due = None;
                let _ = client.connection.stream.shutdown(std::net::Shutdown::Both);
                None
            })
            .min()
    }

    pub fn get(&mut self, id: u64) -> Option<&mut Client> {
        self.0.get_mut(&id)
    }

    pub fn remove(&mut self, id: u64) {
        self.0.remove(&id);
    }

    pub fn tell(&self, id: u64, news: &News) {
        self.tell_all(&[id], news);
    }

    pub fn tell_all(&self, ids: &[u64], news: &News) {
        self.send(ids, news, |_, _| false);
    }

    /// Keep a focused chat's status together with its own feed.
    pub fn tell_list(&self, news: &News, watches: impl Fn(u64, &str) -> bool) {
        self.send(&self.everyone(), news, |id, viewing| {
            matches!(news, News::Rows { rows, gone, .. } if gone.is_empty()
                && rows.iter().all(|row| viewing != Some(row.chat.as_str())
                    && !watches(id, &row.chat)
                    && row.status != talk::Status::Blocked
                    && row.child_asks.is_empty()))
        });
    }

    fn send(&self, ids: &[u64], news: &News, sidebar: impl Fn(u64, Option<&str>) -> bool) {
        if ids.is_empty() {
            return;
        }
        let line = Frame::new(news);
        for &id in ids {
            let Some(client) = self.0.get(&id) else {
                continue;
            };
            if client.behind.fetch_add(line.len(), Relaxed) > BEHIND {
                let _ = client.connection.stream.shutdown(std::net::Shutdown::Both);
                continue;
            }
            let mut copy = line.clone();
            if sidebar(id, client.viewing.as_deref()) {
                copy.sidebar();
            }
            let _ = client.lines.send(copy);
        }
    }

    /// Lets the last words out before the process ends.
    pub fn close(&mut self) {
        let till = Instant::now() + Duration::from_millis(500);
        while Instant::now() < till && self.0.values().any(|c| c.behind.load(Relaxed) > 0) {
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn viewers(&self, chat: &str) -> Vec<u64> {
        self.0
            .iter()
            .filter(|(_, c)| c.known && c.viewing.as_deref() == Some(chat))
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn everyone(&self) -> Vec<u64> {
        let known = self.0.iter().filter(|c| c.1.known);
        known.map(|c| *c.0).collect()
    }
}
