//! Decode a session/load stream separately from the live session. It cannot
//! answer a permission, advance a pending prompt or change the live catalogue.
use super::*;
use talk::Past;

fn at(value: &Value) -> Option<Time> {
    value.as_u64().or_else(|| {
        u64::try_from(
            value
                .as_str()?
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_millisecond(),
        )
        .ok()
    })
}

pub fn past_page(adapter: Adapter, result: &Value, private: &str) -> Vec<Past> {
    list(&result["sessions"])
        .filter_map(|s| {
            let folder = s["cwd"].as_str()?;
            let session = s["sessionId"].as_str()?;
            let path = std::path::Path::new(folder);
            if session.trim().is_empty()
                || path == std::path::Path::new(private)
                || !path.is_absolute()
            {
                return None;
            }
            Some(Past {
                agent: adapter.profile().id.into(),
                folder: folder.into(),
                session: session.into(),
                title: talk::clip(attach::titled(text(s, "title")), 200),
                updated: at(&s["updatedAt"]).unwrap_or(0),
                ..Default::default()
            })
        })
        .collect()
}

pub struct Transcript {
    bridge: Acp,
    events: Vec<(Time, Event)>,
    pending: Vec<Value>,
    user_id: String,
    turn: usize,
    time: Time,
}
impl Transcript {
    pub fn new(agent: Adapter, session: &str, folder: &str, time: Time) -> Self {
        let mut bridge = Acp::fresh(
            agent,
            &Begin::New(String::new()),
            &Settings::default(),
            folder,
        );
        bridge.session = Some(session.into());
        Self {
            bridge,
            events: vec![],
            pending: vec![],
            user_id: String::new(),
            turn: 0,
            time,
        }
    }
    fn end(&mut self) {
        if self.bridge.active.take().is_some() {
            self.events.push((self.time, Event::Ended(End::Done)));
            self.events.push((self.time, Event::Rests));
        }
    }
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let mut blocks = vec![];
        let mut words = String::new();
        for part in self.pending.drain(..) {
            if let Some(chunk) = part["text"].as_str() {
                words.push_str(chunk)
            } else {
                blocks.push(part)
            }
        }
        blocks.insert(0, json!({"type":"text","text":words}));
        let Some((text, files)) = attach::received(&Value::Array(blocks)) else {
            return;
        };
        self.end();
        self.turn += 1;
        let id = format!("history-{}", self.turn);
        self.bridge.active = Some(id.clone());
        self.bridge.tools.clear();
        self.bridge.paragraph = 0;
        self.bridge.thought = None;
        self.bridge.native_tasks = false;
        self.events.push((
            self.time,
            Event::Sent(Message {
                id: id.clone(),
                text,
                files,
                now: false,
            }),
        ));
        self.events.push((
            self.time,
            Event::Taken {
                id: id.clone(),
                turn: Some(id),
            },
        ));
        self.events.push((self.time, Event::Began));
    }
    pub fn update(&mut self, p: &Value) {
        if p["sessionId"].as_str() != self.bridge.session.as_deref() {
            return;
        }
        let u = &p["update"];
        if u["sessionUpdate"] == "user_message_chunk" {
            let id = text(u, "messageId");
            if self.user_id != id {
                self.flush();
                self.user_id = id.into();
            }
            self.time = at(&u["timestamp"]).unwrap_or(self.time);
            self.pending.push(u["content"].clone());
            return;
        }
        self.flush();
        self.time = at(&u["timestamp"]).unwrap_or(self.time);
        if self.bridge.active.is_none()
            && matches!(
                text(u, "sessionUpdate"),
                "agent_message_chunk" | "agent_thought_chunk" | "tool_call"
            )
        {
            self.bridge.active = Some("history-0".into());
            self.events.push((self.time, Event::Began));
        }
        let mut heard = Heard::default();
        self.bridge.update(p, self.time, &mut heard);
        self.events
            .extend(heard.events.into_iter().map(|event| (self.time, event)));
    }
    pub fn finish(mut self) -> Vec<(Time, Event)> {
        self.flush();
        self.end();
        self.events
    }
}
