//! One remote desktop per local engine connection. A client sees only
//! the projection in map.rs. Its JSON never becomes an arbitrary Request.
mod history;
pub(super) mod peer;

use super::{
    map,
    pictures::{Gallery, Part},
    upload::Upload,
    *,
};
use std::collections::BTreeMap;
use talk::{
    Head, Item, Message,
    wire::{AgentRow, PhoneAction, Row},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, watch},
};

/// The request receipt and the completion of a catalogue lookup can arrive
/// in either order. The sheet stays in its loading state until both arrive.
struct Discovery {
    agent: String,
    ticket: String,
    accepted: bool,
    finished: bool,
}

#[derive(Default)]
struct View {
    desk: Option<peer::Desk>,
    rows: BTreeMap<String, Row>,
    agents: BTreeMap<String, AgentRow>,
    plans: Vec<(String, talk::Plan)>,
    pending: BTreeMap<u64, Value>,
    discoveries: BTreeMap<u64, Discovery>,
    ready: bool,
    chat: String,
    limit: usize,
    items: BTreeMap<usize, Item>,
    head: Head,
    file: Upload,
    gallery: Gallery,
    history: history::History,
    calls: Vec<Call>,
    packets: Vec<Value>,
}
impl View {
    fn ask(&mut self, id: u64, request: Request) {
        self.calls.push(Call { id, request });
    }
    fn internal(&mut self, req: Request) {
        self.ask(0, req);
    }
    fn available(&self, id: u64) -> bool {
        self.ready
            && (1..=9_007_199_254_740_991).contains(&id)
            && !self.pending.contains_key(&id)
            && self.pending.len() < 128
    }
    fn picture(&mut self, id: u64, m: &Value, active: usize) -> Option<Part> {
        if !self.available(id) || m["chat"] != self.chat || !self.rows.contains_key(&self.chat) {
            return None;
        }
        let part = self.gallery.part(id, m, active)?;
        self.pending.insert(id, Value::Null);
        Some(part)
    }
    fn receive(&mut self, home: &Home, id: u64, m: &Value) -> Result<()> {
        ensure!(self.available(id), "invalid request");
        let chat = m["chat"].as_str().context("missing chat")?.to_owned();
        let r = self.rows.get(&chat).context("closed chat")?;
        if let Some(desk) = &mut self.desk {
            desk.check(&self.chat, r, m)?;
        }
        let head = (chat == self.chat).then_some(&self.head);
        let mut reply = Value::Null;
        let action = match m["op"].as_str().context("missing action")? {
            "chat.history" => return self.history(id, m),
            "chat.open" => {
                self.history.clear();
                let limit = m["limit"].as_u64().unwrap_or(120).clamp(120, 2000) as usize;
                if self.chat != chat {
                    if !self.chat.is_empty() {
                        self.internal(Request::Unwatch {
                            chat: self.chat.clone(),
                        });
                    }
                    self.chat = chat.clone();
                    self.items.clear();
                    self.gallery = Gallery::default();
                    self.head = Head::default();
                }
                self.limit = limit;
                self.ask(id, Request::Watch { chat });
                self.pending.insert(id, reply);
                return Ok(());
            }
            "unsub" if self.chat == chat => {
                self.history.clear();
                self.chat.clear();
                self.head = Head::default();
                self.items.clear();
                self.gallery = Gallery::default();
                self.ask(id, Request::Unwatch { chat });
                self.pending.insert(id, reply);
                return Ok(());
            }
            "upload.part" => {
                let at = self.file.part(&chat, m)?;
                self.packets
                    .push(json!({"id":id,"part":true,"ok":true,"data":at}));
                return Ok(());
            }
            "chat.send" | "upload.send" => {
                let text = m["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 120000)
                    .context("invalid text")?;
                let files = self.file.finish(&chat, m, home)?;
                PhoneAction::Send(Message {
                    id: Uuid::new_v4().to_string(),
                    text: text.to_owned(),
                    files,
                    now: false,
                })
            }
            "chat.new" => {
                let next = Uuid::new_v4().to_string();
                reply = json!({"chat":next});
                PhoneAction::New(next)
            }
            "chat.stop" => PhoneAction::Stop(r.turn),
            "chat.answer" if self.chat == chat => {
                let ask = self.head.asks.first().context("no question")?;
                let answer = map::answer(ask, m).context("invalid reply")?;
                PhoneAction::Answer {
                    ask: ask.id.clone(),
                    answer,
                }
            }
            "chat.models" => {
                let a = self
                    .agents
                    .get(&r.agent)
                    .filter(|a| a.installed && a.acp.is_some() && m["agent"] == a.agent)
                    .context("unavailable agent")?;
                let model = m
                    .get("model")
                    .map(|v| v.as_str().context("invalid model"))
                    .transpose()?;
                if let Some(id) = model {
                    ensure!(
                        map::active(r, head, a).is_some_and(|m| m.id == id && m.efforts.is_empty()),
                        "unknown model"
                    );
                }
                // Only ACP uses a global helper in its own catalogue directory.
                // Its folder field is echoed by the engine, so use a non-path
                // ticket to distinguish the reply from session announcements,
                // other lookups and earlier uses of the same phone request id.
                ensure!(
                    agents::Agent::find(&r.agent)
                        .and_then(agents::Agent::acp)
                        .is_some(),
                    "not an ACP catalogue"
                );
                let ticket = format!("\0phone-{}", Uuid::new_v4());
                self.discoveries.insert(
                    id,
                    Discovery {
                        agent: r.agent.clone(),
                        ticket: ticket.clone(),
                        accepted: false,
                        finished: false,
                    },
                );
                self.ask(
                    id,
                    Request::Commands {
                        agent: r.agent.clone(),
                        folder: ticket,
                        model: model.map(String::from),
                    },
                );
                self.pending.insert(id, reply);
                return Ok(());
            }
            "chat.access" | "chat.option" | "chat.model" => {
                let a = self.agents.get(&r.agent).context("agent unavailable")?;
                PhoneAction::Set(map::choose(r, head, a, m).context("invalid setting")?)
            }
            _ => bail!("unsupported action"),
        };
        self.ask(
            id,
            Request::PhoneDo {
                chat,
                agent: r.agent.clone(),
                expected: r.settings.clone(),
                watch: self.desk.as_ref().map(|_| {
                    Box::new(talk::wire::RemoteWatch {
                        folder: r.folder.clone(),
                        session: r.session.clone(),
                        turn: r.turn,
                        ask: self.head.asks.first().cloned(),
                    })
                }),
                action,
            },
        );
        self.pending.insert(id, reply);
        Ok(())
    }
    fn state(&self, r: &Row) -> Value {
        let mut state = map::state(r, (self.chat == r.chat).then_some(&self.head));
        if self.chat == r.chat
            && let Some(desk) = &self.desk
        {
            desk.describe(&mut state, r);
        }
        state
    }
    fn models(&self) -> Value {
        let data: BTreeMap<_, _> = self
            .agents
            .iter()
            .map(|(id, a)| (id, map::catalogue(a)))
            .collect();
        json!({"ev":"mobile.models","data":data})
    }
    fn usage(&mut self) {
        let data: BTreeMap<_, _> = self
            .plans
            .iter()
            .map(|(agent, plan)| (agent, map::usage(plan)))
            .collect();
        self.packets.push(json!({"ev":"usage","data":data}));
    }
    fn refresh_language(&mut self) {
        if !self.plans.is_empty() {
            self.usage();
        }
        self.snapshot(false);
    }
    fn event(&mut self, data: Value) {
        self.packets
            .push(json!({"ev":format!("chat:{}",self.chat),"data":data}));
    }
    fn snapshot(&mut self, renew: bool) {
        let Some(row) = self.rows.get(&self.chat) else {
            return;
        };
        let omitted = self.items.len().saturating_sub(self.limit);
        let older = self.head.earlier
            || omitted > 0
            || self.items.first_key_value().is_some_and(|(&n, _)| n > 0);
        let visible = self.items.values().skip(omitted);
        let items = if self.desk.is_some() {
            visible.map(|i| map::item(i, row)).collect()
        } else if renew {
            self.gallery.snapshot(visible, row)
        } else {
            visible.map(|i| self.gallery.item(i, row)).collect()
        };
        self.event(
            json!({"snapshot":{"state":self.state(row),"older":older,"items":items,
            "paged":self.head.paged,"pages":self.head.paged}}),
        );
    }
    /// Parsing Markdown and inspecting image files must not block other
    /// phones or the heartbeat of this desktop's single relay thread.
    async fn project(mut self, name: &str, russian: bool, news: Option<News>) -> Result<Self> {
        let blocking = matches!(
            news,
            None | Some(
                News::Chat { .. } | News::Update { .. } | News::Older { .. } | News::History { .. }
            )
        );
        let show = move |name: &str| {
            phrases::lang::using(russian, || match news {
                Some(news) => self.news(name, news),
                None => self.refresh_language(),
            });
            self
        };
        if blocking {
            // Only the initial Rows packet uses the computer name.
            Ok(tokio::task::spawn_blocking(move || show("")).await?)
        } else {
            Ok(show(name))
        }
    }
    fn finish(&mut self, id: u64, accepted: bool) {
        self.discoveries.remove(&id);
        if let Some(mut data) = self.pending.remove(&id) {
            let ok = self.history.finish(id, &mut data) && accepted;
            self.packets.push(json!({"id":id,"ok":ok,"data":data}));
        }
    }

    fn news(&mut self, name: &str, news: News) {
        match news {
            News::Reply { to, error } => {
                if error.is_none()
                    && let Some(probe) = self.discoveries.get_mut(&to)
                {
                    probe.accepted = true;
                    if !probe.finished {
                        return;
                    }
                }
                self.finish(to, error.is_none());
            }
            News::Commands { agent, folder, .. } => {
                if let Some((&to, probe)) = self
                    .discoveries
                    .iter_mut()
                    .find(|(_, probe)| probe.agent == agent && probe.ticket == folder)
                {
                    probe.finished = true;
                    if probe.accepted {
                        self.finish(to, true);
                    }
                }
            }
            News::Agent(row) if self.desk.is_none() => {
                let old = self.agents.insert(row.agent.clone(), row.clone());
                if self.ready && old.as_ref() != Some(&row) {
                    self.packets.push(self.models());
                }
            }
            News::Plans { plans, .. } if self.desk.is_none() => {
                self.plans = plans;
                self.usage();
            }
            News::Rows {
                mut rows, mut gone, ..
            } => {
                if self.desk.is_some() {
                    rows.retain(|r| {
                        if r.terminal.is_some() {
                            if self.rows.contains_key(&r.chat) {
                                gone.push(r.chat.clone())
                            }
                            return false;
                        }
                        true
                    });
                }
                for id in gone {
                    self.rows.remove(&id);
                    if id == self.chat {
                        self.history.clear();
                        self.chat.clear();
                        self.items.clear();
                        self.gallery = Gallery::default();
                        self.head = Head::default();
                    }
                    self.packets
                        .push(json!({"ev":"chats","data":{"one":{"id":id,"open":0}}}));
                }
                for row in rows {
                    let changed = self.peer_change(&row);
                    if self.chat == row.chat
                        && self
                            .rows
                            .get(&row.chat)
                            .is_some_and(|old| old.folder != row.folder)
                    {
                        self.history.clear();
                        self.gallery = Gallery::default();
                    }
                    if self.ready {
                        let state = self.state(&row);
                        self.packets
                            .push(json!({"ev":"chats","data":{"one":state}}));
                        // The open chat renders controls from its own subscription.
                        if changed
                            || self.chat == row.chat
                                && self.rows.get(&row.chat).is_some_and(|old| {
                                    old.settings != row.settings || old.agent != row.agent
                                })
                        {
                            self.event(json!({"state":state}));
                        }
                    }
                    self.rows.insert(row.chat.clone(), row);
                }
                if !self.ready {
                    self.ready = true;
                    let data: Vec<_> = self.rows.values().map(|r| self.state(r)).collect();
                    let platform = if cfg!(target_os = "macos") {
                        "darwin"
                    } else {
                        std::env::consts::OS
                    };
                    self.packets.push(json!({"id":0,"ok":true,"computer":{"name":name,"platform":platform},"data":data}));
                    if self.desk.is_none() {
                        self.packets.push(self.models());
                    }
                }
            }
            News::Chat {
                chat,
                start,
                items,
                head,
            } if chat == self.chat => {
                self.head = *head;
                if let Some(desk) = &mut self.desk {
                    desk.refresh();
                }
                self.items = (start..).zip(items).collect();
                let count = self.limit.saturating_sub(self.items.len());
                // Only an explicit request to go back may open the part
                // of a large record that has not been counted yet.
                let count = if self.head.earlier && self.limit > 120 {
                    count
                } else {
                    count.min(start)
                };
                if count > 0 {
                    self.internal(Request::Older {
                        chat,
                        before: start,
                        count,
                    });
                } else {
                    self.snapshot(true);
                }
            }
            News::History {
                chat,
                ticket,
                page: Some(page),
            } if chat == self.chat => self.page(ticket, page),
            News::Counted { chat, added } if chat == self.chat => {
                self.head.earlier = false;
                self.items = std::mem::take(&mut self.items)
                    .into_iter()
                    .map(|(place, item)| (place + added, item))
                    .collect();
            }
            News::Older { chat, start, items } if chat == self.chat => {
                for (n, item) in (start..).zip(items) {
                    self.items.entry(n).or_insert(item);
                }
                self.snapshot(true);
            }
            News::Update { chat, update } if chat == self.chat => {
                let changed = update.head.is_some();
                if let Some(h) = update.head {
                    if self.head.asks.first() != h.asks.first()
                        && let Some(desk) = &mut self.desk
                    {
                        desk.refresh();
                    }
                    self.head = h;
                }
                if let Some(n) = update.cut {
                    self.history.clear();
                    self.items.split_off(&n);
                }
                let mut edits = BTreeSet::new();
                for (n, item) in update.items {
                    edits.insert(n);
                    self.items.insert(n, item);
                }
                for g in update.grown {
                    if let Some(talk::Body::Text { text } | talk::Body::Thought { text }) =
                        self.items.get_mut(&g.place).map(|i| &mut i.body)
                    {
                        text.push_str(&g.more);
                        edits.insert(g.place);
                    }
                }
                let reset = update.cut.is_some() || (!self.head.paged && self.items.len() > 2000);
                while self.items.len() > 2000 {
                    self.items.pop_first();
                }
                if reset {
                    self.snapshot(true);
                } else {
                    for n in edits {
                        if let Some(item) = self.items.get(&n)
                            && let Some(row) = self.rows.get(&self.chat)
                        {
                            let item = if self.desk.is_some() {
                                map::item(item, row)
                            } else {
                                self.gallery.item(item, row)
                            };
                            self.event(json!({"item":item}));
                        }
                    }
                    if changed && let Some(row) = self.rows.get(&self.chat) {
                        self.event(json!({"state":self.state(row)}));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(unix)]
pub(super) async fn local(path: &Path) -> Result<tokio::net::UnixStream> {
    let mut socket = tokio::net::UnixStream::connect(path).await?;
    socket.write_all(&client::opening(path)?).await?;
    Ok(socket)
}

/// Tokio has no UnixStream on Windows. The same authenticated local socket
/// feeds a bounded duplex stream. Either peer closing releases both pumps.
#[cfg(windows)]
pub(super) async fn local(path: &Path) -> Result<tokio::io::DuplexStream> {
    use std::io::{Read, Write};
    use std::net::Shutdown;
    let path = path.to_owned();
    let mut socket = tokio::task::spawn_blocking(move || client::connect(path)).await??;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut peer = socket.try_clone()?;
    let (here, there) = tokio::io::duplex(64 << 10);
    let (mut input, mut output) = tokio::io::split(there);
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut buf = [0; 16 << 10];
        while let Ok(n @ 1..) = peer.read(&mut buf) {
            if runtime.block_on(output.write_all(&buf[..n])).is_err() {
                break;
            }
        }
        let _ = peer.shutdown(Shutdown::Both);
        let _ = runtime.block_on(output.shutdown());
    });
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut buf = [0; 16 << 10];
        while let Ok(n @ 1..) = runtime.block_on(input.read(&mut buf)) {
            if socket.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        let _ = socket.shutdown(Shutdown::Both);
    });
    Ok(here)
}

async fn run(
    home: &Home,
    name: String,
    output: &mpsc::Sender<String>,
    mut input: mpsc::Receiver<String>,
    mut language: watch::Receiver<Option<bool>>,
    desktop: bool,
) -> Result<()> {
    let path = home.engine()?;
    let socket = local(&path).await?;
    #[cfg(unix)]
    let (reader, mut writer) = socket.into_split();
    #[cfg(windows)]
    let (reader, mut writer) = tokio::io::split(socket);
    let mut reader = BufReader::new(reader);
    let mut state = View {
        desk: desktop.then(peer::Desk::default),
        ..Default::default()
    };
    let mut photos = tokio::task::JoinSet::<(Part, Option<Value>)>::new();
    let mut buf = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    state.internal(Request::Hello { version: VERSION });
    state.internal(Request::Language {
        version: VERSION,
        choice: None,
        initial: false,
    });
    // A window knows the effective language even on WSL. Without a
    // window the engine's persisted preference is still available.
    let mut russian = language.borrow_and_update().unwrap_or_default();
    loop {
        for call in state.calls.drain(..) {
            let mut line = serde_json::to_vec(&call)?;
            line.push(b'\n');
            writer.write_all(&line).await?;
        }
        if !state.packets.is_empty() {
            let data = serde_json::to_string(&state.packets)?;
            ensure!(data.len() <= 4_000_000, "slow phone");
            state.packets.clear();
            output
                .send(data)
                .await
                .map_err(|_| anyhow::anyhow!("closed"))?;
        }
        let mut limited = (&mut reader).take((64 * 1024 * 1024 - buf.len()) as u64);
        tokio::select! {
            _=tick.tick()=>state.file.expire(),
            ready=language.changed()=>{
                ready?;
                let next=*language.borrow_and_update();
                if let Some(ru)=next && ru!=russian{
                    russian=ru;
                    state=state.project(&name,russian,None).await?;
                }
            }
            Some(result)=photos.join_next(),if !photos.is_empty()=>{
                let (part,data)=result?;
                let (id,reply)=part.reply(&state.gallery,data);
                state.pending.remove(&id);
                state.packets.push(reply);
            }
            text=input.recv()=>{
                let Some(text)=text else {break};
                let m:Value=serde_json::from_str(&text)?;
                if m["ack"]==1 {continue;}
                let id=m["id"].as_u64().context("missing id")?;
                if !desktop && m["op"]=="picture.part" {
                    if let Some(part)=state.picture(id,&m,photos.len()){
                        photos.spawn_blocking(move||part.read());
                    } else {
                        state.packets.push(json!({"id":id,"part":true,"ok":false}));
                    }
                    continue;
                }
                // Keep disk writes and large attachment decoding off the shared
                // relay thread. The engine request is sent only if this chat
                // is still connected when the work completes.
                let failed = if m["op"]=="upload.send" || m["op"]=="upload.part" || m.get("upload").is_some(){
                    let root=home.clone();
                    let (next, failed)=tokio::task::spawn_blocking(move||{
                        let failed=state.receive(&root,id,&m).is_err();
                        (state,failed)
                    }).await?;
                    state=next;
                    failed
                } else {
                    state.receive(home,id,&m).is_err()
                };
                if failed {state.packets.push(json!({"id":id,"ok":false}));}
            }
            n=limited.read_until(b'\n',&mut buf)=>{
                ensure!(n?>0 && buf.last()==Some(&b'\n'),"engine disconnected");
                let news=serde_json::from_slice(&buf)?;
                if desktop && !state.ready && matches!(news, News::Reply { to: 0, error: Some(_) }) {
                    bail!("incompatible engine or lost watch");
                }
                if let News::Language{choice}=news {
                    let ru=choice==talk::wire::Language::Ru;
                    if language.borrow().is_none() && russian!=ru {
                        russian=ru;
                        state=state.project(&name,russian,None).await?;
                    }
                } else {
                    state=state.project(&name,russian,Some(news)).await?;
                }
                buf.clear();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::{Body, Grown, Update};
    fn make(n: usize) -> Item {
        Item {
            id: n.to_string(),
            at: 1,
            end: None,
            over: false,
            body: Body::Text {
                text: n.to_string(),
            },
        }
    }
    fn page_view(home: &Home) -> Result<View> {
        let mut v = View::default();
        v.news(
            "Shop",
            News::Rows {
                revision: [1, 1],
                rows: ["a", "b"]
                    .into_iter()
                    .map(|id| Row {
                        chat: id.into(),
                        opened: 1,
                        folder: home.path().to_string_lossy().into(),
                        ..Default::default()
                    })
                    .collect(),
                gone: vec![],
            },
        );
        v.receive(home, 1, &json!({"op":"chat.open","chat":"a"}))?;
        v.news(
            "Shop",
            News::Chat {
                chat: "a".into(),
                start: 250,
                items: (250..450).map(make).collect(),
                head: Box::new(Head {
                    paged: true,
                    ..Default::default()
                }),
            },
        );
        v.news("Shop", News::Reply { to: 1, error: None });
        Ok(v)
    }

    #[test]
    fn history_reads_stay_inside_the_view_and_leave_the_tail_live() -> Result<()> {
        use talk::history::{Cursor, Page};
        let home = super::super::tests::Sandbox::new();
        let mut v = page_view(&home.0)?;
        let snap = &v.packets[v.packets.len() - 2]["data"]["snapshot"];
        assert_eq!(snap["pages"], true);
        assert_eq!(snap["items"][0]["id"], "330");
        for bad in [
            json!({"chat":"b","before":"330"}),
            json!({"chat":"a","first":true}),
            json!({"chat":"a","before":""}),
            json!({"chat":"a","around":123}),
            json!({"chat":"a","after":"😀".repeat(2049)}),
        ] {
            let mut m = bad;
            m["op"] = json!("chat.history");
            assert!(v.receive(&home.0, 2, &m).is_err());
        }
        let m = json!({"op":"chat.history","chat":"a","before":"330","limit":2000});
        v.receive(&home.0, 2, &m)?;
        assert!(v.receive(&home.0, 3, &m).is_err());
        let Some(Request::History { read, .. }) = v.calls.last().map(|call| &call.request) else {
            panic!()
        };
        assert_eq!((read.ticket, read.limit), (2, 120));
        let Cursor::Before(key) = &read.cursor else {
            panic!()
        };
        assert_eq!((key.id.as_str(), key.hint), ("330", Some(330)));
        v.packets.clear();
        v.news(
            "Shop",
            News::Update {
                chat: "a".into(),
                update: Box::new(Update {
                    items: vec![(450, make(450))],
                    ..Default::default()
                }),
            },
        );
        v.news(
            "Shop",
            News::History {
                chat: "a".into(),
                ticket: 2,
                page: Some(Page {
                    start: 210,
                    items: (210..330).map(make).collect(),
                    newer: 121,
                }),
            },
        );
        v.news("Shop", News::Reply { to: 2, error: None });
        assert_eq!(v.packets.len(), 2);
        assert_eq!(v.packets[0]["data"]["item"]["id"], "450");
        assert_eq!(v.packets[1]["ok"], true);
        let data = &v.packets[1]["data"];
        assert_eq!(data["older"], 210);
        assert!(data.get("newer").is_none());
        assert_eq!(data["before"], "330");
        assert_eq!(data["items"][119]["id"], "329");
        assert_eq!(
            (v.items.len(), v.items.first_key_value().unwrap().0),
            (201, &250)
        );
        for (ticket, direction, limit, expected) in [(3, "after", -1, 1), (4, "around", 0, 120)] {
            let mut m = json!({"op":"chat.history","chat":"a","limit":limit});
            m[direction] = json!("210");
            v.receive(&home.0, ticket, &m)?;
            let Request::History { read, .. } = &v.calls.last().unwrap().request else {
                panic!()
            };
            assert_eq!(read.anchor().unwrap().hint, Some(210));
            assert_eq!(read.limit, expected);
            v.news(
                "Shop",
                News::History {
                    chat: "a".into(),
                    ticket,
                    page: (ticket == 3).then(|| Page {
                        start: 211,
                        items: vec![make(211)],
                        newer: 239,
                    }),
                },
            );
            v.news(
                "Shop",
                News::Reply {
                    to: ticket,
                    error: None,
                },
            );
            let packet = v.packets.last().unwrap();
            assert_eq!(packet["ok"], ticket == 3);
            if ticket == 3 {
                assert_eq!(packet["data"]["after"], "210");
                assert_eq!(packet["data"]["newer"], 239);
            } else {
                assert!(packet["data"].is_null());
            }
        }
        Ok(())
    }

    #[test]
    fn history_photos_survive_a_language_change_but_end_on_a_cut_or_a_new_watch() -> Result<()> {
        use talk::history::Page;
        let home = super::super::tests::Sandbox::new();
        image::RgbImage::new(1, 1).save(home.0.path().join("shop.png"))?;
        let mut cover = make(32);
        cover.body = Body::Text {
            text: "![Cover](shop.png)".into(),
        };
        let send = |ticket| News::History {
            chat: "a".into(),
            ticket,
            page: Some(Page {
                start: 32,
                items: vec![cover.clone()],
                newer: 417,
            }),
        };
        let request = json!({"op":"chat.history","chat":"a","around":"32"});
        for action in ["cut", "unsub", "switch", "disappear", "again"] {
            let mut v = page_view(&home.0)?;
            v.receive(&home.0, 2, &request)?;
            v.news("Shop", send(2));
            v.news("Shop", News::Reply { to: 2, error: None });
            let msg = &v.packets.last().unwrap()["data"];
            assert_eq!(msg["around"], "32");
            let item = &msg["items"][0];
            assert!(!item.to_string().contains(&*home.0.path().to_string_lossy()));
            let get = json!({"op":"picture.part","chat":"a","item":"32","key":item["mobilePictures"][0]["key"],"offset":0});
            v.refresh_language();
            let (part, data) = v.picture(3, &get, 0).unwrap().read();
            assert!(data.is_some());
            v.receive(&home.0, 4, &request)?;
            match action {
                "cut" => v.news(
                    "Shop",
                    News::Update {
                        chat: "a".into(),
                        update: Box::new(Update {
                            cut: Some(400),
                            ..Default::default()
                        }),
                    },
                ),
                "unsub" => v.receive(&home.0, 5, &json!({"op":"unsub","chat":"a"}))?,
                "switch" => v.receive(&home.0, 5, &json!({"op":"chat.open","chat":"b"}))?,
                "disappear" => v.news(
                    "Shop",
                    News::Rows {
                        revision: [1, 2],
                        rows: vec![],
                        gone: vec!["a".into()],
                    },
                ),
                _ => {
                    v.receive(&home.0, 5, &json!({"op":"chat.open","chat":"a"}))?;
                    v.news(
                        "Shop",
                        News::Chat {
                            chat: "a".into(),
                            start: 400,
                            items: (400..600).map(make).collect(),
                            head: Box::new(Head {
                                paged: true,
                                ..Default::default()
                            }),
                        },
                    );
                }
            }
            assert!(!v.available(4));
            v.news("Shop", send(4));
            v.news("Shop", News::Reply { to: 4, error: None });
            assert_eq!(
                v.packets.last().unwrap(),
                &json!({"id":4,"ok":false,"data":null})
            );
            assert_eq!(part.reply(&v.gallery, data).1["ok"], false);
            assert!(v.picture(6, &get, 0).is_none());
        }
        Ok(())
    }

    #[test]
    fn the_live_phone_cache_rolls_over_without_resetting_a_distant_read() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let mut v = page_view(&home.0)?;
        v.packets.clear();
        v.receive(
            &home.0,
            2,
            &json!({"op":"chat.history","chat":"a","before":"330"}),
        )?;
        for start in (450..2550).step_by(100) {
            v.news(
                "Shop",
                News::Update {
                    chat: "a".into(),
                    update: Box::new(Update {
                        items: (start..start + 100).map(|n| (n, make(n))).collect(),
                        ..Default::default()
                    }),
                },
            );
        }
        assert_eq!(v.items.len(), 2000);
        assert_eq!(v.items.first_key_value().unwrap().0, &550);
        assert_eq!(v.packets.len(), 2100);
        assert!(
            v.packets
                .iter()
                .all(|p| p["data"].get("snapshot").is_none())
        );
        v.news(
            "Shop",
            News::History {
                chat: "a".into(),
                ticket: 2,
                page: Some(talk::history::Page {
                    start: 210,
                    items: (210..330).map(make).collect(),
                    newer: 2220,
                }),
            },
        );
        v.news("Shop", News::Reply { to: 2, error: None });
        let data = &v.packets.last().unwrap()["data"];
        assert_eq!(data["items"][0]["id"], "210");
        assert_eq!(data["before"], "330");
        assert_eq!(v.items.len(), 2000);
        Ok(())
    }

    #[test]
    fn phone_picture_access_ends_with_the_view_that_offered_it() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let folder = home.0.path();
        image::RgbImage::new(1, 1).save(folder.join("shop.png"))?;
        let row = |id: &str| Row {
            chat: id.into(),
            opened: 1,
            folder: folder.to_string_lossy().into(),
            ..Default::default()
        };
        let mut picture = make(5);
        picture.body = Body::Text {
            text: "![Cover](shop.png)".into(),
        };
        for reason in ["switch", "unsub", "closed", "changed"] {
            let mut view = View::default();
            view.news(
                "Shop",
                News::Rows {
                    revision: [1, 1],
                    rows: vec![row("a"), row("b")],
                    gone: vec![],
                },
            );
            view.receive(&home.0, 1, &json!({"op":"chat.open","chat":"a"}))?;
            view.news(
                "Shop",
                News::Chat {
                    chat: "a".into(),
                    start: 0,
                    items: vec![picture.clone()],
                    head: Box::default(),
                },
            );
            let shown = &view.packets.last().unwrap()["data"]["snapshot"]["items"][0];
            let key = shown["mobilePictures"][0]["key"].as_str().unwrap();
            let request = json!({"op":"picture.part","chat":"a","item":"5","offset":0,"key":key});
            let mut other = request.clone();
            other["chat"] = json!("b");
            assert!(view.picture(2, &other, 0).is_none());
            assert!(view.picture(0, &request, 0).is_none());
            let (part, data) = view.picture(2, &request, 0).unwrap().read();
            assert!(view.picture(2, &request, 1).is_none());
            assert!(data.is_some());
            match reason {
                "switch" => view.receive(&home.0, 3, &json!({"op":"chat.open","chat":"b"}))?,
                "unsub" => view.receive(&home.0, 3, &json!({"op":"unsub","chat":"a"}))?,
                "closed" => view.news(
                    "Shop",
                    News::Rows {
                        revision: [1, 2],
                        rows: vec![],
                        gone: vec!["a".into()],
                    },
                ),
                _ => view.news(
                    "Shop",
                    News::Update {
                        chat: "a".into(),
                        update: Box::new(Update {
                            items: vec![(0, make(5))],
                            ..Default::default()
                        }),
                    },
                ),
            }
            assert!(view.picture(4, &request, 0).is_none());
            let (_, reply) = part.reply(&view.gallery, data);
            assert_eq!(reply["ok"], false);
            assert!(reply["data"].is_null());
        }
        Ok(())
    }

    #[test]
    fn phone_limits_follow_the_desktop_and_hide_provider_diagnostics() {
        use talk::{Limit, Plan, Stretch};
        let plan = Plan {
            limits: vec![
                Limit {
                    span: Stretch::Hours(5),
                    used: 42.,
                    ..Default::default()
                },
                Limit {
                    span: Stretch::Week,
                    model: Some("Big".into()),
                    used: 96.,
                    ..Default::default()
                },
                Limit {
                    vague: true,
                    used: 100.,
                    ..Default::default()
                },
            ],
            error: Some("not logged in: private data".into()),
            ..Default::default()
        };
        assert_eq!(plan.left(), Some(58));
        let mut v = View::default();
        phrases::lang::using(false, || {
            v.news(
                "Shop",
                News::Plans {
                    plans: vec![("agent".into(), plan)],
                    asking: false,
                },
            )
        });
        let data = &v.packets[0]["data"]["agent"];
        assert_eq!(data["windows"][0]["plan"], true);
        assert_eq!(data["windows"][1]["plan"], false);
        assert_eq!(data["windows"][2]["plan"], false);
        assert_eq!(data["windows"][1]["name"], "Big · Week");
        assert_eq!(data["error"], "Sign in on the computer");
        phrases::lang::using(true, || v.refresh_language());
        assert_eq!(
            v.packets[1]["data"]["agent"]["windows"][1]["name"],
            "Big · Неделя"
        );
        assert_eq!(
            v.packets[1]["data"]["agent"]["error"],
            "Войдите в аккаунт на компьютере"
        );
        for (error, expected) in [
            ("timed out: private data", "The agent did not reply"),
            ("private data", "Limits unavailable"),
        ] {
            v.plans[0].1.error = Some(error.into());
            phrases::lang::using(false, || v.usage());
            assert_eq!(
                v.packets.last().unwrap()["data"]["agent"]["error"],
                expected
            );
        }
        assert!(
            !serde_json::to_string(&v.packets)
                .unwrap()
                .contains("private data")
        );
    }
    #[test]
    fn phone_model_discovery_waits_for_the_matching_acp_catalogue() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let mut v = page_view(&home.0)?;
        v.rows.get_mut("a").unwrap().agent = "cursor".into();
        let mut agent = AgentRow {
            agent: "cursor".into(),
            name: "Cursor".into(),
            installed: true,
            can: Default::default(),
            acp: Some(Box::new(talk::wire::AcpInfo {
                modes: vec![],
                install: "private".into(),
                site: String::new(),
                minimum: String::new(),
                login: vec![],
                resume: vec![],
            })),
            models: vec![],
            usual: Default::default(),
        };
        v.news("shop", News::Agent(agent.clone()));
        v.packets.clear();
        let request = json!({"op":"chat.models","chat":"a","agent":"cursor"});
        let ticket = |v: &View| match &v.calls.last().unwrap().request {
            Request::Commands { folder, .. } => folder.clone(),
            _ => panic!("missing catalogue request"),
        };
        let commands = |folder: String| News::Commands {
            agent: "cursor".into(),
            folder,
            commands: Some(vec![]),
        };
        v.receive(&home.0, 10, &request)?;
        let first = ticket(&v);
        v.news(
            "shop",
            News::Reply {
                to: 10,
                error: None,
            },
        );
        v.news("shop", commands(v.rows["a"].folder.clone()));
        assert!(v.packets.is_empty(), "a receipt is not a model list");
        assert!(v.receive(&home.0, 10, &request).is_err());
        v.receive(&home.0, 11, &request)?;
        let second = ticket(&v);
        v.news("shop", commands(second.clone()));
        assert!(v.packets.is_empty());
        v.news(
            "shop",
            News::Reply {
                to: 11,
                error: None,
            },
        );
        assert_eq!(v.packets.len(), 1);
        assert_eq!(v.packets[0]["id"], 11);
        v.packets.clear();
        agent.models.push(talk::Model {
            id: "small".into(),
            name: "Small".into(),
            about: "private".into(),
            efforts: vec![],
            speeds: vec![],
        });
        v.news("shop", News::Agent(agent.clone()));
        v.news("shop", commands(first));
        assert_eq!(v.packets.len(), 2);
        assert_eq!(v.packets[0]["data"]["cursor"]["models"][0]["id"], "small");
        assert_eq!(v.packets[1]["id"], 10);
        assert_eq!(v.packets[1]["ok"], true);
        assert!(!serde_json::to_string(&v.packets)?.contains("private"));
        // A failed probe may be retried under the same phone request number.
        v.packets.clear();
        v.receive(&home.0, 11, &request)?;
        v.news("shop", commands(second));
        v.news(
            "shop",
            News::Reply {
                to: 11,
                error: Some(talk::wire::Refusal::NoAgent),
            },
        );
        assert_eq!(v.packets.len(), 1);
        assert_eq!(v.packets[0]["ok"], false);
        assert!(v.pending.is_empty());
        for (installed, acp) in [(false, agent.acp.take()), (true, None)] {
            agent.installed = installed;
            agent.acp = acp;
            v.news("shop", News::Agent(agent.clone()));
            assert!(v.receive(&home.0, 12, &request).is_err());
        }
        Ok(())
    }

    #[test]
    fn phone_controls_refresh_on_settings_only_changes() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let mut v = View::default();
        let mut row = Row {
            chat: "a".into(),
            opened: 1,
            agent: "codex".into(),
            ..Default::default()
        };
        let rows = |revision, row| News::Rows {
            revision: [1, revision],
            rows: vec![row],
            gone: vec![],
        };
        v.news("shop", rows(1, row.clone()));
        v.receive(&home.0, 1, &json!({"op":"chat.open","chat":"a"}))?;
        v.news(
            "shop",
            News::Chat {
                chat: "a".into(),
                start: 0,
                items: vec![],
                head: Box::default(),
            },
        );
        v.packets.clear();
        row.settings.access = Some(talk::Access::Plan);
        row.settings.model = Some("small".into());
        v.news("shop", rows(2, row.clone()));
        assert_eq!(v.packets[1]["ev"], "chat:a");
        assert_eq!(v.packets[1]["data"]["state"]["mode"], "plan");
        assert_eq!(v.packets[1]["data"]["state"]["model"], "small");
        v.packets.clear();
        row.opened = 2;
        v.news("shop", rows(3, row.clone()));
        row.chat = "b".into();
        v.news("shop", rows(4, row.clone()));
        row.settings.access = None;
        v.news("shop", rows(5, row));
        assert_eq!(v.packets.len(), 3);
        assert!(v.packets.iter().all(|p| p["ev"] == "chats"));
        Ok(())
    }
    #[test]
    fn phone_waits_for_the_reader_before_opening_a_large_file() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let mut v = View::default();
        v.news(
            "shop",
            News::Rows {
                revision: [1, 1],
                rows: vec![Row {
                    chat: "a".into(),
                    opened: 1,
                    agent: "claude".into(),
                    ..Default::default()
                }],
                gone: vec![],
            },
        );
        let page = || News::Chat {
            chat: "a".into(),
            start: 0,
            items: (130..150).map(make).collect(),
            head: Box::new(Head {
                earlier: true,
                ..Head::default()
            }),
        };
        v.receive(&home.0, 1, &json!({"op":"chat.open","chat":"a"}))?;
        let sent = v.calls.len();
        v.news("shop", page());
        assert_eq!(v.calls.len(), sent);
        let short = &v.packets.last().unwrap()["data"]["snapshot"];
        assert_eq!(short["older"], true);
        assert_eq!(short["items"][0]["id"], "130");
        v.receive(
            &home.0,
            2,
            &json!({"op":"chat.open","chat":"a","limit":240}),
        )?;
        v.news("shop", page());
        assert!(matches!(
            v.calls.last().unwrap().request,
            Request::Older {
                before: 0,
                count: 220,
                ..
            }
        ));
        v.news(
            "shop",
            News::Counted {
                chat: "a".into(),
                added: 130,
            },
        );
        v.news(
            "shop",
            News::Older {
                chat: "a".into(),
                start: 0,
                items: (0..130).map(make).collect(),
            },
        );
        let whole = &v.packets.last().unwrap()["data"]["snapshot"];
        assert_eq!(whole["older"], false);
        assert_eq!(whole["items"].as_array().unwrap().len(), 150);
        assert_eq!(whole["items"][0]["id"], "0");
        assert_eq!(whole["items"][149]["id"], "149");
        Ok(())
    }

    #[test]
    fn phone_watch_limits_updates_and_closed_chats() -> Result<()> {
        let home = super::super::tests::Sandbox::new();
        let mut v = View::default();
        let open = json!({"op":"chat.open","chat":"a"});
        assert!(v.receive(&home.0, 1, &open).is_err());
        let row = Row {
            chat: "a".into(),
            opened: 1,
            agent: "codex".into(),
            ..Default::default()
        };
        v.news(
            "shop",
            News::Rows {
                revision: [1, 1],
                rows: vec![row],
                gone: vec![],
            },
        );
        v.packets.clear();
        for m in [
            json!({"op":"phone","chat":"a"}),
            json!({"op":"file.read","chat":"a","path":"items"}),
            json!({"op":"settings","chat":"a"}),
            json!({"op":"updates","chat":"a"}),
            json!({"op":"chat.new","chat":"missing"}),
            json!({"op":"chat.send","chat":"a","text":"😀".repeat(60001)}),
        ] {
            assert!(v.receive(&home.0, 1, &m).is_err());
        }
        assert!(v.calls.is_empty());
        v.receive(&home.0, 1, &open)?;
        assert!(v.receive(&home.0, 1, &open).is_err());
        let mut head = Head::default();
        head.queue.push(Message {
            id: "q".into(),
            text: "queued".into(),
            files: vec!["/w/shop/private".into()],
            now: false,
        });
        v.news(
            "shop",
            News::Chat {
                chat: "a".into(),
                start: 20,
                items: (20..150).map(make).collect(),
                head: Box::new(head),
            },
        );
        let s = &v.packets.last().unwrap()["data"]["snapshot"];
        assert_eq!(s["items"].as_array().unwrap().len(), 120);
        assert_eq!(s["items"][0]["id"], "30");
        assert_eq!(s["older"], true);
        assert_eq!(s["state"]["queue"][0]["text"], "queued");
        assert!(!s.to_string().contains("private"));
        v.news(
            "shop",
            News::Update {
                chat: "a".into(),
                update: Box::new(Update {
                    grown: vec![Grown {
                        place: 149,
                        more: "!".into(),
                    }],
                    ..Default::default()
                }),
            },
        );
        assert_eq!(v.packets.last().unwrap()["data"]["item"]["text"], "149!");
        v.news(
            "shop",
            News::Update {
                chat: "a".into(),
                update: Box::new(Update {
                    cut: Some(145),
                    ..Default::default()
                }),
            },
        );
        assert_eq!(
            v.packets.last().unwrap()["data"]["snapshot"]["items"][119]["id"],
            "144"
        );
        v.receive(
            &home.0,
            2,
            &json!({"op":"chat.open","chat":"a","limit":50000}),
        )?;
        assert_eq!(v.limit, 2000);
        v.news(
            "shop",
            News::Chat {
                chat: "a".into(),
                start: 20,
                items: (20..150).map(make).collect(),
                head: Box::default(),
            },
        );
        assert!(matches!(
            v.calls.last().unwrap().request,
            Request::Older { before: 20, .. }
        ));
        v.news(
            "shop",
            News::Older {
                chat: "a".into(),
                start: 0,
                items: (0..20).map(make).collect(),
            },
        );
        assert_eq!(
            v.packets.last().unwrap()["data"]["snapshot"]["older"],
            false
        );
        v.news(
            "shop",
            News::Rows {
                revision: [1, 2],
                rows: vec![],
                gone: vec!["a".into()],
            },
        );
        assert!(v.chat.is_empty() && v.items.is_empty());
        assert!(v.receive(&home.0, 3, &open).is_err());
        Ok(())
    }
}
