//! The program invoked by SSH, against the same isolated engine as the local
//! window. No network, provider login, terminal or relay is involved.
use super::*;
use ::client::peer::HEADER;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};

struct Peer {
    child: Child,
    input: Option<ChildStdin>,
    incoming: Receiver<Value>,
    seen: Vec<Value>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Peer {
    fn open(rig: &Rig) -> Self {
        let mut child = Command::new(program())
            .arg("desk")
            .env_clear()
            .env("HERDR_NATIVE_HOME", rig.root.join("state"))
            .env("HOME", rig.root.join("home"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{HEADER}").unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let (send, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            let mut lines = reader.lines();
            assert_eq!(lines.next().unwrap().unwrap(), HEADER);
            for line in lines {
                let batch: Vec<Value> = serde_json::from_str(&line.unwrap()).unwrap();
                for packet in batch {
                    if send.send(packet).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            child,
            input: Some(input),
            incoming,
            seen: vec![],
        }
    }

    fn send(&mut self, data: Value) {
        writeln!(self.input.as_mut().unwrap(), "{data}").unwrap();
    }

    fn wait(&mut self, label: &str, check: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(at) = self.seen.iter().position(&check) {
                return self.seen.remove(at);
            }
            let packet = self
                .incoming
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| panic!("{label}: {e:?}, packets {:?}", self.seen));
            self.seen.push(packet);
        }
    }

    fn result(&mut self, id: u64, ok: bool) -> Value {
        let packet = self.wait("receipt", |m| m["id"] == id);
        assert_eq!(packet["ok"], ok, "{packet}");
        packet["data"].clone()
    }

    fn watch(&mut self) -> Value {
        let rows = self.result(0, true);
        assert!(rows.as_array().unwrap().iter().any(|r| r["id"] == CHAT));
        self.send(json!({"op":"chat.open","chat":CHAT,"id":1}));
        self.result(1, true);
        let present = self.wait("snapshot", |m| m["data"]["snapshot"]["state"]["id"] == CHAT);
        let state = present["data"]["snapshot"]["state"].clone();
        assert!(state["target"].is_string());
        state
    }

    fn finish(mut self) {
        self.input.take();
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "reader did not close"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn the_ssh_command_sends_text_answers_and_makes_a_sibling_only_from_its_own_watch() {
    let rig = Rig::new("remote-window", USUAL);
    let mut local = rig.view();
    local.begin(&rig, "claude");
    let mut first = Peer::open(&rig);
    let mut other = Peer::open(&rig);
    let state = first.watch();
    let next = other.watch();
    assert_ne!(state["target"], next["target"]);
    let send = |id, target: &Value| json!({"op":"chat.send","chat":CHAT,"id":id,"text":"ask","target":target});
    other.send(send(2, &state["target"]));
    other.result(2, false);
    first.send(send(2, &state["target"]));
    first.result(2, true);
    let waiting = local.till("approval", |s| !s.head.asks.is_empty());
    let ask = &waiting.head.asks[0].id;
    let blocked = first.wait("permission", |m| {
        let row = &m["data"]["state"];
        row["status"] == "blocked" && row["asks"][0]["id"] == *ask && row["target"].is_string()
    });
    let approval = |id, target: &Value| json!({"op":"chat.answer","chat":CHAT,"id":id,"ask":ask,"choice":"allow","target":target});
    first.send(approval(3, &state["target"]));
    first.result(3, false);
    assert_eq!(local.now().head.asks[0].id, *ask);
    // Refresh after the provider's session ID and turn number are known.
    let mut responder = Peer::open(&rig);
    let target = responder.watch();
    assert_eq!(target["asks"][0]["id"], *ask);
    assert_ne!(blocked["data"]["state"]["target"], target["target"]);
    responder.send(approval(2, &target["target"]));
    responder.result(2, true);
    local.answered_by("ask", "claude");
    first.wait("completed text", |m| {
        m["data"]["item"]["text"] == "Done: ask"
    });
    responder.send(approval(3, &target["target"]));
    responder.result(3, false);
    first.finish();
    other.finish();
    responder.finish();
    let mut fresh = Peer::open(&rig);
    let current = fresh.watch();
    fresh.send(json!({"op":"chat.new","chat":CHAT,"id":2,"target":current["target"]}));
    let created = fresh.result(2, true);
    let rows = local.till("sibling", |s| {
        s.rows.iter().any(|r| r.chat == created["chat"])
    });
    let sibling = rows
        .rows
        .iter()
        .find(|r| r.chat == created["chat"])
        .unwrap();
    assert_eq!(sibling.folder, rows.row().folder);
    assert_eq!(sibling.agent, rows.row().agent);
    fresh.finish();
    assert_eq!(local.now().texts(), ["Answer: yes", "Done: ask"]);
}

#[test]
fn the_engine_refuses_a_delayed_desktop_action_even_with_identical_agent_settings() {
    let rig = Rig::new("remote-late", USUAL);
    let mut local = rig.view();
    local.begin(&rig, "claude");
    local.send("one", "ask", false);
    let waiting = local.till("approval", |s| {
        !s.head.asks.is_empty() && s.row().status == Status::Blocked
    });
    let row = waiting.row();
    let guard = RemoteWatch {
        folder: row.folder.clone(),
        session: row.session.clone(),
        turn: row.turn,
        ask: waiting.head.asks.first().cloned(),
    };
    let request = |watch: RemoteWatch| Request::PhoneDo {
        chat: CHAT.into(),
        agent: row.agent.clone(),
        expected: row.settings.clone(),
        watch: Some(Box::new(watch)),
        action: PhoneAction::New("other".into()),
    };
    for bad in [
        RemoteWatch {
            turn: row.turn + 1,
            ..guard.clone()
        },
        RemoteWatch {
            ask: None,
            ..guard.clone()
        },
        RemoteWatch {
            folder: "other".into(),
            ..guard.clone()
        },
        RemoteWatch {
            session: Some("other".into()),
            ..guard.clone()
        },
    ] {
        assert_eq!(local.ask(request(bad)), Some(Refusal::Over));
    }
    local.answer(Answer::Allow);
    local.answered("ask");
    assert_eq!(local.ask(request(guard)), Some(Refusal::Over));
    assert_eq!(local.now().rows.len(), 1);
}
