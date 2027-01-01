//! Core resends a snapshot ("missed") on a machine reconnect, even
//! when the permanent id, event sequence and list of terminals are equal.
use super::Core;
use crate::hc::Stream;
use serde_json::Value;
use std::sync::Arc;

pub(in crate::native::terminals) struct Watch {
    pub core: Arc<Core>,
    channel: u32,
    events: async_channel::Receiver<Stream>,
}

impl Watch {
    pub fn start(core: &Arc<Core>) -> anyhow::Result<Self> {
        let (channel, events, snapshot) = core.subscribe()?;
        let watch = Self {
            core: core.clone(),
            channel,
            events,
        };
        anyhow::ensure!(snapshot["terminals"].is_array(), "Missing event snapshot");
        Ok(watch)
    }

    /// Check only at request boundaries. Never block waiting for a future
    /// event or accept a split, invalid or missing notification as a match.
    pub fn continuous(&self) -> bool {
        let mut bytes = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            let Stream::Data(next) = event else {
                return false;
            };
            // One initial subscription credit. An unread stream at the limit
            // could conceal a reconnect behind the pending messages.
            if bytes.len() + next.len() >= 1024 * 1024 {
                return false;
            }
            bytes.extend_from_slice(&next);
        }
        if self.events.is_closed() {
            return false;
        }
        if bytes.is_empty() {
            return true;
        }
        self.core.credit(self.channel, bytes.len());
        ordinary(&bytes)
    }
}

fn ordinary(bytes: &[u8]) -> bool {
    bytes.ends_with(b"\n")
        && bytes.split_inclusive(|&byte| byte == b'\n').all(|line| {
            serde_json::from_slice::<Value>(line).is_ok_and(|msg| {
                msg["method"] == "event"
                    && msg["params"]["type"].is_string()
                    && msg["params"]["seq"].is_u64()
            })
        })
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.core.detach(self.channel);
    }
}

#[test]
fn the_same_snapshot_after_reconnect_is_still_a_break_in_the_stream() {
    let line = b"{\"method\":\"event\",\"params\":{\"seq\":1,\"type\":\"doc\"}}\n";
    assert!(ordinary(line));
    assert!(!ordinary(b"{\"method\":\"event\"}\n"));
    assert!(!ordinary(&line[..line.len() - 1]));
    assert!(!ordinary(b"bad\n"));
    let mut both = line.to_vec();
    both.extend_from_slice(b"{\"method\":\"missed\",\"params\":{\"seq\":1,\"terminals\":[]}}\n");
    assert!(!ordinary(&both));
}
