//! What an agent offers in a folder: asked of its program apart from any
//! conversation, since skills belong to folders and a new thread has no agent yet.

use crate::aside::Aside;
use agents::{Agent, Begin, Heard, Want};
use anyhow::Result;
use talk::Offers;

/// Blocks until the program has told all of it.
pub fn ask(
    agent: Agent,
    folder: &str,
    mut announced: impl FnMut(agents::Servers),
) -> Result<Offers> {
    debug_assert!(agent.acp().is_none());
    let begin = Begin::New(uuid::Uuid::new_v4().to_string());
    let (program, mut bridge) = agent.begin(
        &begin,
        &Default::default(),
        &crate::wsl::folder(folder)?,
        vec![],
    );
    let mut aside = crate::codex_reads::Reader::start(program, folder)?;
    let want = Want {
        offers_only: true,
        ..Want::default()
    };
    let mut offers = Offers::default();
    while !bridge.has_offered() {
        for line in bridge.next(&want) {
            aside.say(&line)?;
            bridge.wrote(&line, 0, &mut Heard::default());
        }
        let mut heard = Heard::default();
        bridge.heard(&aside.hear()?, &Default::default(), 0, &mut heard);
        if let Some(servers) = heard.servers {
            announced(servers);
        }
        offers = heard.offers.unwrap_or(offers);
    }
    Ok(offers)
}

use agents::Bridge;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use talk::Settings;

const IDLE: Duration = Duration::from_secs(90);
use serde_json::{Value, json};
use talk::{Event, Past, Time};

type History = Result<(Vec<(Time, Event)>, u64)>;
enum Query {
    Choices(u64, String, Option<String>),
    Sessions(mpsc::Sender<Result<Vec<Past>>>),
    Read(String, String, Time, mpsc::Sender<History>),
}
#[derive(Clone)]
/// One serial queue per ACP provider. The helper is independent of every chat,
/// has no project files and never receives a prompt.
pub struct Catalogue(mpsc::SyncSender<Query>);
impl Catalogue {
    pub fn new(
        agent: Agent,
        home: crate::Home,
        max_idle: Duration,
        reply: impl Fn(u64, String, Option<Offers>) + Send + 'static,
    ) -> Self {
        let (send, recv) = mpsc::sync_channel::<Query>(32);
        std::thread::spawn(move || {
            let dir = home.path().join("catalogues").join(agent.id());
            let mut helper: Option<Helper> = None;
            let mut known = std::collections::BTreeMap::new();
            let idle = IDLE.min(max_idle);
            let mut used = Instant::now();
            loop {
                // Answering from memory never renews the process. When it
                // has stopped, there is no reason to wake up on a timer.
                let query = if helper.is_some() {
                    let wait = idle.saturating_sub(used.elapsed());
                    if wait.is_zero() {
                        helper = None;
                        continue;
                    }
                    match recv.recv_timeout(wait) {
                        Ok(q) => q,
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            helper = None;
                            continue;
                        }
                    }
                } else {
                    let Ok(q) = recv.recv() else { break };
                    q
                };
                if let Query::Choices(client, folder, model) = &query
                    && let Some(cached) = known.get(model)
                {
                    reply(*client, folder.clone(), Some(Offers::clone(cached)));
                    continue;
                }
                let result = (|| -> Result<()> {
                    if helper.is_none() {
                        std::fs::create_dir_all(&dir)?;
                        helper = Some(Helper::new(agent, &dir.to_string_lossy())?);
                    }
                    Ok(())
                })()
                .map(|_| helper.as_mut().unwrap());
                let failed = match query {
                    Query::Choices(client, folder, model) => {
                        let result = result.and_then(|worker| {
                            if !worker.bridge.has_offered() {
                                let base = worker.probe(None)?;
                                known.insert(None, base.clone());
                                if let Some(id) = &base.current {
                                    known.insert(Some(id.clone()), base);
                                }
                            }
                            if let Some(cached) = known.get(&model) {
                                return Ok(cached.clone());
                            }
                            worker.probe(model)
                        });
                        match result {
                            Ok(offers) => {
                                if let Some(id) = &offers.current {
                                    known.insert(Some(id.clone()), offers.clone());
                                }
                                reply(client, folder, Some(offers));
                                false
                            }
                            Err(e) => {
                                eprintln!("{} model list: {e:#}", agent.id());
                                reply(client, folder, None);
                                true
                            }
                        }
                    }
                    Query::Sessions(send) => {
                        let result = result.and_then(|worker| worker.sessions());
                        let failed = result.is_err();
                        let _ = send.send(result);
                        failed
                    }
                    Query::Read(session, folder, at, send) => {
                        let result = result.and_then(|worker| worker.read(&session, &folder, at));
                        let failed = result.is_err();
                        let _ = send.send(result);
                        failed
                    }
                };
                if failed {
                    helper = None;
                } else {
                    used = Instant::now();
                }
            }
        });
        Self(send)
    }
    pub fn request(&self, client: u64, folder: String, model: Option<String>) -> bool {
        self.0
            .try_send(Query::Choices(client, folder, model))
            .is_ok()
    }
    pub fn sessions(&self) -> Result<mpsc::Receiver<Result<Vec<Past>>>> {
        let (send, recv) = mpsc::channel();
        self.0
            .try_send(Query::Sessions(send))
            .map_err(|_| anyhow::anyhow!("Catalogue busy"))?;
        Ok(recv)
    }
    pub fn read(&self, session: String, folder: String, at: Time) -> History {
        let (send, recv) = mpsc::channel();
        self.0
            .try_send(Query::Read(session, folder, at, send))
            .map_err(|_| anyhow::anyhow!("Catalogue busy"))?;
        recv.recv_timeout(Duration::from_secs(45))?
    }
}
struct Helper {
    adapter: agents::Adapter,
    folder: String,
    capabilities: Value,
    serial: u64,
    process: Aside,
    bridge: Box<dyn Bridge>,
    last: Offers,
}
impl Helper {
    fn new(agent: Agent, folder: &str) -> Result<Self> {
        let (program, bridge) = agent.begin(
            &Begin::New(String::new()),
            &Settings::default(),
            &crate::wsl::folder(folder)?,
            vec![],
        );
        let Agent::Acp(adapter) = agent else {
            unreachable!()
        };
        let mut process = Aside::start(program, folder)?;
        let mut bridge = bridge;
        let hello = bridge.next(&Want::default()).remove(0);
        process.say(&hello)?;
        bridge.wrote(&hello, 0, &mut Heard::default());
        let capabilities = loop {
            let line = process.hear()?;
            bridge.heard(&line, &Settings::default(), 0, &mut Heard::default());
            if bridge.stuck() {
                anyhow::bail!("Cannot initialize ACP")
            }
            if line["id"] == hello["id"] && line.get("result").is_some() {
                break line["result"]["agentCapabilities"].clone();
            }
        };
        Ok(Self {
            adapter,
            folder: folder.into(),
            capabilities,
            serial: 0,
            process,
            bridge,
            last: Offers::default(),
        })
    }
    fn probe(&mut self, model: Option<String>) -> Result<Offers> {
        self.process.renew();
        let initial = !self.bridge.has_offered();
        let want = Want {
            offers_only: true,
            settings: Settings {
                model,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut grace = None;
        loop {
            let next = self.bridge.next(&want);
            let ready = self.bridge.has_offered() && next.is_empty();
            if self.bridge.stuck() {
                anyhow::bail!("provider refused the configuration")
            }
            for line in next {
                self.process.say(&line)?;
                self.bridge.wrote(&line, 0, &mut Heard::default());
            }
            let line = if ready {
                if !initial || self.last.commands.is_some() {
                    break;
                }
                // Some programs advertise commands just after opening the session.
                let until =
                    *grace.get_or_insert_with(|| Instant::now() + Duration::from_millis(1500));
                let Some(line) = self.process.more(until) else {
                    break;
                };
                line
            } else {
                self.process.hear()?
            };
            let mut h = Heard::default();
            self.bridge.heard(&line, &want.settings, 0, &mut h);
            if let Some(offers) = h.offers {
                self.last = offers;
            }
        }
        Ok(self.last.clone())
    }
}

impl Helper {
    fn rpc(
        &mut self,
        method: &str,
        params: Value,
        mut history: Option<&mut agents::AcpTranscript>,
    ) -> Result<Value> {
        self.serial += 1;
        let id = format!("history-{}", self.serial);
        self.process
            .say(&json!({"jsonrpc":"2.0","method":method,"params":params,"id":id}))?;
        loop {
            let line = self.process.hear()?;
            if line.get("method").is_some() && line.get("id").is_some() {
                // No action, even in Full access, may originate from history.
                self.process.say(&json!({"jsonrpc":"2.0","id":line["id"],"error":{"code":-32601,"message":"History is read only"}}))?;
            } else if line["method"] == "session/update" {
                if let Some(transcript) = history.as_mut() {
                    transcript.update(&line["params"]);
                }
            } else if line["id"] == id {
                if let Some(error) = line["error"]["message"].as_str() {
                    anyhow::bail!("{}", talk::clip(error, 300))
                }
                return line
                    .get("result")
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("No history response"));
            }
        }
    }
    fn sessions(&mut self) -> Result<Vec<Past>> {
        if self.capabilities["sessionCapabilities"]["list"].is_null() {
            return Ok(vec![]);
        }
        self.process.renew();
        let mut sessions = vec![];
        let mut seen = std::collections::HashSet::new();
        let mut params = json!({});
        for _ in 0..10 {
            let mut page = self.rpc("session/list", params.clone(), None)?;
            if let Some(guest) = client::wsl::current()
                && let Some(entries) = page.get_mut("sessions").and_then(Value::as_array_mut)
            {
                for entry in entries {
                    if let Some(cwd) = entry.get_mut("cwd") {
                        *cwd = cwd
                            .as_str()
                            .and_then(|path| guest.paths.windows(path))
                            .map(Value::String)
                            .unwrap_or_default();
                    }
                }
            }
            sessions.extend(
                agents::past_page(self.adapter, &page, &self.folder)
                    .into_iter()
                    .filter(|entry| seen.insert(entry.session.clone()))
                    .take(500 - sessions.len()),
            );
            let Some(cursor) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                break;
            };
            if sessions.len() == 500 || params["cursor"] == cursor {
                break;
            }
            params["cursor"] = cursor.into();
        }
        Ok(sessions)
    }
    fn read(&mut self, session: &str, folder: &str, at: Time) -> History {
        if self.capabilities["loadSession"] != true {
            anyhow::bail!("This agent cannot read past conversations")
        }
        self.process.renew();
        let folder = crate::wsl::folder(folder)?;
        let mut transcript = agents::AcpTranscript::new(self.adapter, session, &folder, at);
        self.rpc(
            "session/load",
            json!({"sessionId":session,"cwd":folder,"mcpServers":[]}),
            Some(&mut transcript),
        )?;
        if self.capabilities["sessionCapabilities"]["close"].is_object() {
            let _ = self.rpc("session/close", json!({"sessionId":session}), None);
        }
        Ok((transcript.finish(), 0))
    }
}
