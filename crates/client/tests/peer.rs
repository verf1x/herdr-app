//! Run the production SSH client in a throwaway network namespace only.

use client::peer::{Connection, Event};
use serde_json::{Value, json};
use std::fs;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(12);

struct Peer {
    link: Connection,
    events: Receiver<Event>,
    packets: Vec<Value>,
}

impl Peer {
    fn open() -> Self {
        let (send, events) = mpsc::channel();
        let link =
            Connection::open("node@127.0.0.1", move |event| send.send(event).is_ok()).unwrap();
        Self {
            link,
            events,
            packets: Vec::new(),
        }
    }

    fn wait(&mut self, label: &str, check: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(at) = self.packets.iter().position(&check) {
                return self.packets.remove(at);
            }
            match self
                .events
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Packets(batch)) => self.packets.extend(batch),
                _ => panic!("missing {label} from the SSH peer"),
            }
        }
    }

    fn receipt(&mut self, id: u64, ok: bool) -> Value {
        let reply = self.wait("receipt", |m| m["id"] == id);
        assert_eq!(reply["ok"], ok);
        reply["data"].clone()
    }

    fn closed(events: &Receiver<Event>) {
        let end = Instant::now() + WAIT;
        while let Event::Packets(_) = events
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap()
        {}
    }

    fn close(self) {
        drop(self.link);
        Self::closed(&self.events);
    }

    fn watch(&mut self) -> Value {
        let list = self.receipt(0, true);
        assert_eq!(list.as_array().unwrap().len(), 1);
        let id = list[0]["id"].as_str().unwrap();
        assert!(self.link.post(&json!({"op":"chat.open","id":1,"chat":id})));
        self.receipt(1, true);
        let message = self.wait("snapshot", |m| m["data"]["snapshot"]["state"]["id"] == id);
        let state = message["data"]["snapshot"]["state"].clone();
        assert!(state["target"].is_string());
        state
    }
}

#[test]
#[ignore = "scripts/test-native-peer supplies isolated SSH and a synthetic engine"]
fn through_local_ssh() {
    // Even --include-ignored outside the fixture must not run SSH or access
    // real known_hosts. The nonce lives only on the container's private tmpfs.
    let nonce = std::env::var("HERDR_NATIVE_PEER_TEST").unwrap();
    assert!(nonce.len() >= 32);
    assert_eq!(fs::read_to_string("/run/peer-test").unwrap(), nonce);
    assert_eq!(std::env::var("HOME").unwrap(), "/home/node");
    assert_eq!(fs::read_dir("/sys/class/net").unwrap().count(), 1);
    assert!(std::path::Path::new("/sys/class/net/lo").exists());

    let known = "/home/node/.ssh/known_hosts";
    let unknown = Peer::open();
    assert!(matches!(
        unknown.events.recv_timeout(WAIT),
        Ok(Event::Closed)
    ));
    assert!(!std::path::Path::new(known).exists());
    drop(unknown);
    fs::copy("/run/known", known).unwrap();

    let mut first = Peer::open();
    let before = first.watch();
    let chat = before["id"].as_str().unwrap();
    let ask = before["asks"][0]["id"].clone();
    assert!(!ask.is_null());
    // The fixture cuts this transport at the other end. A new connection
    // sees the pending question, with a different token for the same turn.
    fs::write("/home/node/cut", "").unwrap();
    Peer::closed(&first.events);
    let mut fresh = Peer::open();
    let after = fresh.watch();
    assert_eq!(after["id"], chat);
    assert_eq!(after["asks"][0]["id"], ask);
    assert_ne!(before["target"], after["target"]);
    for (id, state, accepted) in [(2, &before, false), (3, &after, true)] {
        assert!(
            fresh
                .link
                .post(&json!({"op":"chat.answer","id":id,"chat":chat,"ask":ask,
            "choice":"allow","target":state["target"]}))
        );
        fresh.receipt(id, accepted);
    }
    fresh.wait("agent reply", |m| m["data"]["item"]["text"] == "Done: ask");
    fresh.close();

    let mut last = Peer::open();
    let state = last.watch();
    assert_eq!(state["id"], chat);
    assert!(
        last.link
            .post(&json!({"op":"chat.new","chat":chat,"target":state["target"],"id":2}))
    );
    let created = last.receipt(2, true);
    assert_ne!(created["chat"].as_str().unwrap(), chat);
    last.close();
    assert_eq!(fs::read(known).unwrap(), fs::read("/run/known").unwrap());
}
