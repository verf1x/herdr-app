//! A separate window-local SSH connection. Only an explicit Connect sends
//! traffic. Closing the dialog drops the transport, with no background retries.
mod answer;
mod content;
mod view;

use crate::{Model, over};
use answer::Answer;
use client::peer::{self, Event};
use content::{Page, entries, field, id};
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Global, Role, Task, WeakEntity, Window, div, px,
};
use gpui_base::input::{
    Input, InputAccessibility, InputEvent, InputState, Textarea, TextareaState,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

type Post = Box<dyn Fn(&Value) -> bool>;
type Key = (String, String);

/// An adapter for exercising the real window with a stand-in transport.
#[doc(hidden)]
pub type Channel = (Post, async_channel::Receiver<Event>);
type Dial = dyn Fn(&str) -> Option<Channel>;
struct Connector(Box<Dial>);
impl Global for Connector {}

#[doc(hidden)]
pub fn install(cx: &mut App, open: impl Fn(&str) -> Option<Channel> + 'static) {
    cx.set_global(Connector(Box::new(open)));
}

fn channel(host: &str, cx: &App) -> Option<Channel> {
    if let Some(connector) = cx.try_global::<Connector>() {
        return connector.0(host);
    }
    let (tx, rx) = async_channel::bounded(4);
    let link = peer::Connection::open(host, move |event| tx.send_blocking(event).is_ok())?;
    Some((Box::new(move |data| link.post(data)), rx))
}

#[derive(Default)]
struct Draft {
    text: String,
    uncertain: bool,
}

/// Survives switching views in this window. Never goes to the local engine,
/// the preferences file, another computer's draft or a retry on reconnect.
#[derive(Clone, Default)]
pub(crate) struct Drafts(Rc<RefCell<BTreeMap<Key, Draft>>>);

impl Drafts {
    fn save(&self, key: &Key, change: impl FnOnce(&mut Draft)) {
        let mut drafts = self.0.borrow_mut();
        let data = drafts.entry(key.clone()).or_default();
        change(data);
        if !data.uncertain && data.text.is_empty() {
            drafts.remove(key);
        }
    }
    fn uncertain(&self, key: &Key) -> bool {
        self.0.borrow().get(key).is_some_and(|d| d.uncertain)
    }
}

pub(crate) fn open(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    over::open(
        model,
        "remote-chats",
        over::Place::Center,
        window,
        cx,
        |window, cx| {
            let host = crate::words::search_field(model, tr::SSH_EXAMPLE, window, cx);
            let filter = crate::words::search_field(model, tr::SEARCH, window, cx);
            cx.subscribe_in(&host, window, |chats: &mut Chats, _, ev, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) && chats.link.is_none() {
                    chats.connect(w, cx);
                }
            })
            .detach();
            cx.subscribe_in(
                &filter,
                window,
                |chats: &mut Chats, _, ev, w, cx| match ev {
                    InputEvent::Change => {
                        chats.start = 0;
                        chats.reset(cx);
                    }
                    InputEvent::PressEnter { .. } => w.focus_next(cx),
                    _ => {}
                },
            )
            .detach();
            host.focus_handle(cx).focus(window, cx);
            Chats {
                model: model.downgrade(),
                host,
                filter,
                connection: 0,
                link: None,
                drafts: model.read(cx).ssh_drafts.clone(),
                rows: BTreeMap::new(),
                current: None,
                next: None,
                waiting: None,
                serial: 0,
                notice: None,
                controls: Default::default(),
                start: 0,
                copied: None,
            }
        },
    )
}

struct Chats {
    model: WeakEntity<Model>,
    host: Entity<InputState>,
    filter: Entity<InputState>,
    connection: u64,
    link: Option<Link>,
    drafts: Drafts,
    rows: BTreeMap<String, Value>,
    current: Option<Current>,
    next: Option<String>,
    waiting: Option<Pending>,
    serial: u64,
    notice: Option<tr::Text>,
    controls: over::Controls,
    start: usize,
    copied: Option<String>,
}

struct Link {
    host: String,
    online: bool,
    post: Post,
    _read: Task<()>,
}

struct Current {
    key: Key,
    state: Value,
    snapshot: bool,
    live: Page,
    past: Option<Page>,
    message: Entity<TextareaState>,
    answer: Option<Answer>,
}

impl Current {
    fn shown(&self) -> &Page {
        self.past.as_ref().unwrap_or(&self.live)
    }

    fn target(&self) -> Option<&str> {
        self.snapshot
            .then(|| self.state["target"].as_str())
            .flatten()
            .filter(|s| !s.is_empty() && s.len() <= 128)
    }
}

enum Call {
    Open,
    Back,
    Read {
        direction: &'static str,
        edge: String,
    },
    Send(String),
    New,
    Stop,
    Answer,
}

impl Call {
    fn writes(&self) -> bool {
        matches!(self, Self::Send(_) | Self::Answer | Self::New | Self::Stop)
    }
}

struct Pending {
    id: u64,
    call: Call,
    key: Key,
    _deadline: Task<()>,
}

impl Chats {
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.controls.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn connect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.read(cx).value().trim().to_owned();
        if self.link.is_some() {
            return;
        }
        if !peer::host(&host) {
            self.notice = Some(tr::SSH_HOST_INVALID);
            cx.notify();
            return;
        }
        let Some((post, recv)) = channel(&host, cx) else {
            self.notice = Some(tr::SSH_FAILED);
            cx.notify();
            return;
        };
        self.notice = None;
        self.connection += 1;
        let version = self.connection;
        let task = cx.spawn_in(w, async move |panel, cx| {
            loop {
                let event = recv.recv().await.unwrap_or(Event::Closed);
                let alive = panel.update_in(cx, |this, w, cx| {
                    if this.connection != version || this.link.is_none() {
                        return false;
                    }
                    match event {
                        Event::Closed => {
                            this.disconnect(true, w, cx);
                            false
                        }
                        Event::Packets(data) => {
                            for packet in data {
                                this.packet(packet, w, cx);
                                if this.link.is_none() {
                                    return false;
                                }
                            }
                            cx.notify();
                            true
                        }
                    }
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.link = Some(Link {
            host,
            online: false,
            post,
            _read: task,
        });
        self.controls.focus("ssh-disconnect", w, cx);
        self.reset(cx);
    }

    fn disconnect(&mut self, failed: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.link = None;
        self.rows.clear();
        self.current = None;
        self.next = None;
        self.copied = None;
        self.start = 0;
        self.filter
            .update(cx, |input, cx| input.set_value("", w, cx));
        let lost = self.waiting.take().is_some_and(|p| p.call.writes());
        self.notice = if lost {
            Some(tr::SSH_UNCERTAIN)
        } else {
            failed.then_some(tr::SSH_FAILED)
        };
        self.host.focus_handle(cx).focus(w, cx);
        self.reset(cx);
    }

    fn post(
        &mut self,
        call: Call,
        mut data: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(link) = self
            .link
            .as_ref()
            .filter(|l| l.online && self.waiting.is_none())
        else {
            return false;
        };
        let Some(current) = &self.current else {
            return false;
        };
        let key = current.key.clone();
        if call.writes()
            && (current.target().is_none()
                || current.state["target"] != data["target"]
                || self.drafts.uncertain(&key))
        {
            return false;
        }
        self.serial += 1;
        let id = self.serial;
        data["chat"] = json!(key.1);
        data["id"] = json!(id);
        if !(link.post)(&data) {
            self.notice = Some(tr::SSH_DECLINED);
            cx.notify();
            return false;
        }
        if call.writes() {
            self.drafts.save(&key, |d| d.uncertain = true);
        }
        let deadline = cx.spawn_in(w, async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            let _ = panel.update_in(cx, |this, w, cx| {
                if this.waiting.as_ref().is_some_and(|p| p.id == id) {
                    this.disconnect(true, w, cx);
                }
            });
        });
        self.waiting = Some(Pending {
            id,
            call,
            key,
            _deadline: deadline,
        });
        self.notice = None;
        cx.notify();
        true
    }

    fn pick(&mut self, chat: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = self
            .link
            .as_ref()
            .filter(|l| l.online && self.waiting.is_none())
        else {
            return;
        };
        let Some(state) = self.rows.get(&chat) else {
            return;
        };
        let key = (link.host.clone(), chat);
        let text = self
            .drafts
            .0
            .borrow()
            .get(&key)
            .map(|d| d.text.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(w, cx).auto_grow(1, 4);
            input.set_placeholder(tr::MESSAGE.get(), w, cx);
            input.set_accessibility(
                InputAccessibility::new(Some(Role::MultilineTextInput))
                    .with_label(Some(tr::MESSAGE.get().into())),
            );
            let end = text.len();
            input.set_value(text, w, cx);
            input.set_selected_range(end..end, cx);
            input
        });
        cx.subscribe(&input, |this, field, ev, cx| {
            if let Some(current) = &this.current
                && current.message == field
                && matches!(ev, InputEvent::Change)
            {
                this.drafts.save(&current.key, |d| {
                    d.text = field.read(cx).value().to_string()
                });
                cx.notify();
            }
        })
        .detach();
        self.copied = None;
        self.next = None;
        self.current = Some(Current {
            key,
            state: state.clone(),
            snapshot: false,
            live: Page::new(true),
            past: None,
            message: input,
            answer: None,
        });
        if self.post(Call::Open, json!({"op":"chat.open","limit":120}), w, cx) {
            self.controls.focus("ssh-back", w, cx);
        } else {
            self.current = None;
        }
        self.reset(cx);
    }

    fn leave(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.next = None;
        self.current = None;
        self.copied = None;
        self.filter.focus_handle(cx).focus(w, cx);
        self.reset(cx);
    }

    fn send(&mut self, target: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = &self.current else {
            return;
        };
        let text = current.message.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        if text.encode_utf16().count() > 120_000 {
            self.notice = Some(tr::SSH_MESSAGE_LIMIT);
            cx.notify();
            return;
        }
        self.post(
            Call::Send(text.clone()),
            json!({"op":"chat.send","text":text,"target":target}),
            w,
            cx,
        );
    }

    fn earlier(&mut self, direction: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = &self.current else {
            return;
        };
        let items = &current.shown().items;
        let Some(item) = (if direction == "before" {
            items.first()
        } else {
            items.last()
        }) else {
            return;
        };
        let edge = item.id.clone();
        self.post(
            Call::Read {
                direction,
                edge: edge.clone(),
            },
            json!({"op":"chat.history",(direction):edge,"limit":120}),
            w,
            cx,
        );
    }

    fn receipt(&mut self, packet: &Value, w: &mut Window, cx: &mut Context<Self>) {
        if self.waiting.as_ref().is_none_or(|p| packet["id"] != p.id) {
            return;
        }
        let Some(pending) = self.waiting.take() else {
            return;
        };
        let Some(current) = self.current.as_mut().filter(|c| c.key == pending.key) else {
            return;
        };
        let accepted = packet["ok"] == true;
        if pending.call.writes() {
            self.drafts.save(&pending.key, |d| d.uncertain = false);
        }
        if !accepted {
            self.notice = Some(tr::SSH_DECLINED);
            if matches!(pending.call, Call::Open | Call::Back) {
                self.leave(w, cx);
            }
            return;
        }
        let data = &packet["data"];
        match pending.call {
            Call::Open | Call::Stop => {}
            Call::Back => self.leave(w, cx),
            Call::Send(text) => {
                if current.message.read(cx).value().as_ref() == text {
                    current
                        .message
                        .update(cx, |field, cx| field.set_value("", w, cx));
                    self.drafts.save(&current.key, |d| d.text.clear());
                }
            }
            Call::Read { direction, edge } => {
                if data["chat"] == current.key.1
                    && data[direction] == edge
                    && !entries(&data["items"]).is_empty()
                {
                    let mut history = Page::new(false);
                    history.snapshot(data);
                    if direction == "before" {
                        history.list.scroll_to_end();
                    }
                    current.past = Some(history);
                    self.copied = None;
                } else {
                    self.notice = Some(tr::SSH_DECLINED);
                }
            }
            Call::New => {
                if let Some(chat) = data["chat"].as_str().filter(|s| !s.is_empty()) {
                    self.next = Some(chat.to_owned());
                    self.created(w, cx);
                }
            }
            Call::Answer => {
                current.answer = None;
                current.message.focus_handle(cx).focus(w, cx);
                self.reset(cx);
            }
        }
    }

    fn created(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = &self.next
            && self.rows.contains_key(id)
        {
            self.pick(id.clone(), w, cx);
        }
    }

    fn packet(&mut self, mut packet: Value, w: &mut Window, cx: &mut Context<Self>) {
        if packet["id"] == 0 {
            let Some(link) = self.link.as_mut().filter(|l| !l.online) else {
                return;
            };
            if packet["ok"] != true || !packet["data"].is_array() {
                self.disconnect(true, w, cx);
                return;
            }
            link.online = true;
            for row in entries(&packet["data"]) {
                if let Some(chat) = id(row) {
                    self.rows.insert(chat.to_owned(), row.clone());
                }
            }
            self.filter.focus_handle(cx).focus(w, cx);
            self.reset(cx);
            return;
        }
        if packet["id"].is_number() {
            self.receipt(&packet, w, cx);
            return;
        }
        let event = field(&packet, "ev").to_owned();
        let Some(data) = packet.get_mut("data").map(Value::take) else {
            return;
        };
        if event == "chats" {
            let row = &data["one"];
            let Some(chat) = id(row) else {
                return;
            };
            if row["open"] == 0 {
                self.rows.remove(chat);
                if self.current.as_ref().is_some_and(|c| c.key.1 == chat) {
                    let lost = self.waiting.take().is_some_and(|p| p.call.writes());
                    self.notice = Some(if lost {
                        tr::SSH_UNCERTAIN
                    } else {
                        tr::SSH_DECLINED
                    });
                    self.leave(w, cx);
                }
            } else {
                self.rows.insert(chat.to_owned(), row.clone());
                self.created(w, cx);
            }
            return;
        }
        let Some(c) = &mut self.current else {
            return;
        };
        if event.strip_prefix("chat:") != Some(c.key.1.as_str()) {
            return;
        }
        let state = if let Some(snapshot) = data.get("snapshot") {
            if snapshot["state"]["id"] != c.key.1 {
                return;
            }
            c.snapshot = true;
            c.live.snapshot(snapshot);
            c.past = None;
            self.copied = None;
            &snapshot["state"]
        } else if let Some(item) = data.get("item") {
            c.live.item(item);
            if self.copied.as_deref() == id(item) {
                self.copied = None;
            }
            return;
        } else {
            &data["state"]
        };
        if state["id"] != c.key.1 {
            return;
        }
        if c.state["target"] != state["target"] || c.state["asks"][0] != state["asks"][0] {
            c.answer = None;
        }
        c.state = state.clone();
    }
}
