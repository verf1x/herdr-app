//! The event loop sends only projected data. A busy recorder can drop
//! packets, but never delays an agent waiting for disk space or a reader.
use super::{Frame, Home, MAX_FILE, ROWS, SLOTS, Trace, location, shape::Shape};
use agents::Agent;
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

const RAW_LIMIT: usize = 128 * 1024;
const FRAME_LIMIT: usize = 2048;
const BATCH: Duration = Duration::from_millis(250);

pub(crate) struct Recorder {
    only: Option<Agent>,
    live: Vec<Live>,
    next: usize,
    send: Option<mpsc::SyncSender<Projected>>,
    lost: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

struct Live {
    host: String,
    generation: usize,
    mask: Shape,
}

struct Projected {
    generation: usize,
    agent: Agent,
    frame: Option<Frame>,
}

struct Buffer {
    generation: usize,
    agent: Agent,
    frames: VecDeque<Frame>,
    partial: bool,
    dirty: bool,
}

impl Recorder {
    pub fn requested(home: &Home) -> Option<Self> {
        let filter = std::env::var("HERDR_NATIVE_LOG").ok()?;
        let only = match filter.as_str() {
            "1" => None,
            id => Some(Agent::find(id)?),
        };
        Self::start(home, only)
    }

    pub(super) fn start(home: &Home, only: Option<Agent>) -> Option<Self> {
        let (send, queue) = mpsc::sync_channel(64);
        let lost = Arc::new(AtomicBool::new(false));
        let dropped = lost.clone();
        let home = home.clone();
        let worker = thread::Builder::new()
            .name("protocol samples".into())
            .spawn(move || write(home, queue, dropped))
            .ok()?;
        Some(Self {
            only,
            live: Vec::new(),
            next: 0,
            send: Some(send),
            lost,
            worker: Some(worker),
        })
    }

    pub fn push(&mut self, host: &str, agent: Agent, out: bool, line: &[u8]) {
        if self.only.is_some_and(|id| id != agent) {
            return;
        }
        let index = match self.live.iter().position(|row| row.host == host) {
            Some(i) => i,
            None => {
                let i = self.next % SLOTS;
                let entry = Live {
                    host: host.to_owned(),
                    generation: self.next,
                    mask: Shape::default(),
                };
                self.next = self.next.wrapping_add(1);
                if i == self.live.len() {
                    self.live.push(entry);
                } else {
                    self.live[i] = entry;
                }
                i
            }
        };
        let row = &mut self.live[index];
        let frame = (line.len() <= RAW_LIMIT)
            .then(|| {
                let value = serde_json::from_slice(line).ok()?;
                let packet = row.mask.packet(&value)?;
                if serde_json::to_vec(&packet).ok()?.len() > FRAME_LIMIT {
                    return None;
                }
                Some(Frame {
                    out,
                    packet,
                    events: vec![],
                })
            })
            .flatten();
        let entry = Projected {
            generation: row.generation,
            agent,
            frame,
        };
        if self
            .send
            .as_ref()
            .is_some_and(|send| send.try_send(entry).is_err())
        {
            self.lost.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.send.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Buffer {
    fn put(slot: &mut Option<Self>, packet: Projected) {
        if slot
            .as_ref()
            .is_none_or(|b| b.generation != packet.generation)
        {
            *slot = Some(Self {
                generation: packet.generation,
                agent: packet.agent,
                frames: VecDeque::new(),
                partial: false,
                dirty: false,
            });
        }
        let buffer = slot.as_mut().expect("assigned");
        buffer.dirty = true;
        if let Some(frame) = packet.frame {
            if buffer.frames.len() == ROWS {
                buffer.frames.pop_front();
                buffer.partial = true;
            }
            buffer.frames.push_back(frame);
        } else {
            buffer.partial = true;
        }
    }

    fn flush(&self, home: &Home) -> anyhow::Result<()> {
        if self.frames.is_empty() {
            return Ok(());
        }
        let mut sample = Trace {
            version: 1,
            agent: self.agent.id().into(),
            partial: self.partial,
            frames: self.frames.iter().cloned().collect(),
        };
        // Rebase IDs after truncation. Compare future bridge versions
        // against the same finite input, including a partial first turn.
        sample.filter(true)?;
        sample.replay(true)?;
        let bytes = serde_json::to_vec(&sample)?;
        anyhow::ensure!(bytes.len() < MAX_FILE, "Protocol sample is too large");
        client::replace_private(&location(home, self.generation % SLOTS + 1), &bytes)?;
        Ok(())
    }
}

fn write(home: Home, queue: mpsc::Receiver<Projected>, lost: Arc<AtomicBool>) {
    let mut slots: [Option<Buffer>; SLOTS] = Default::default();
    while let Ok(mut packet) = queue.recv() {
        let until = Instant::now() + BATCH;
        loop {
            Buffer::put(&mut slots[packet.generation % SLOTS], packet);
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok(next) = queue.recv_timeout(left) else {
                break;
            };
            packet = next;
        }
        let missing = lost.swap(false, Ordering::Relaxed);
        for pending in slots.iter_mut().flatten() {
            if !pending.dirty && !missing {
                continue;
            }
            pending.partial |= missing;
            pending.dirty = false;
            if pending.flush(&home).is_err() {
                eprintln!("Could not save a filtered protocol sample.");
            }
        }
    }
}

#[test]
fn only_the_tail_can_be_saved_and_truncation_is_visible() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::at(temp.path().join("engine")).unwrap();
    let mut buffer = None;
    // More than one full window. Use a synchronous
    // worker here so the packet count does not depend on machine speed.
    for i in 0..ROWS + 4 {
        let data = serde_json::json!({"type":"user","uuid":format!("hidden-{i}"),"message":{"content":[{"text":"private"}]}});
        let frame = Frame {
            out: true,
            packet: data,
            events: vec![],
        };
        Buffer::put(
            &mut buffer,
            Projected {
                generation: 0,
                agent: Agent::Claude,
                frame: Some(frame),
            },
        );
    }
    buffer.unwrap().flush(&home).unwrap();
    let sample = super::read(&home, 1).unwrap();
    assert_eq!(sample.frames.len(), ROWS);
    assert!(sample.partial);
    assert_eq!(sample.frames[0].packet["uuid"], "id1");
    assert!(
        sample
            .frames
            .iter()
            .all(|f| f.events == [super::replay::Kind::Sent])
    );
}
