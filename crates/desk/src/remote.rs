//! Read-only panels beside a Core terminal. Remote names are labels and
//! arguments to the selected host, never local paths, editor tabs or links.
pub mod chats;

use crate::{Model, Tab};
use feed::button;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, mono};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Global, ListHorizontalSizingBehavior,
    ScrollStrategy, Task, UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_base::input::{Input, InputEvent, InputState};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub machine: String,
    pub folder: String,
    pub terminal: String,
}

impl Target {
    fn current(model: &Model) -> Option<Self> {
        let row = model.desk.console()?;
        Some(Self {
            machine: model.remote_machine()?.into(),
            folder: row.line.clone(),
            terminal: row.chat.clone(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Change,
    Added,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    pub detail: String,
    pub line: Option<usize>,
    pub kind: Kind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Query {
    Files,
    Changes,
    Search(String),
    Read(Entry),
}

pub enum Content {
    Entries(Vec<Entry>),
    Text(String),
}

pub struct Reply {
    pub connection: String,
    pub content: Content,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Unavailable,
    TooLarge,
    Unsupported,
}

pub type Read = dyn Fn(&Target, Option<&str>, &Query) -> Result<Reply, Problem> + Send + Sync;
struct Reader(Box<dyn Fn() -> Arc<Read>>);
impl Global for Reader {}

/// Each panel owns its reader until it or its terminal goes away.
pub fn install(cx: &mut App, open: impl Fn() -> Arc<Read> + 'static) {
    cx.set_global(Reader(Box::new(open)));
}

/// One per Files or Changes tab. Switching away drops even a pending
/// read, including a round trip through a local tab with the same path.
#[derive(Default)]
pub(crate) struct Slot(Option<Entity<Browser>>);

impl Slot {
    pub fn follow(&mut self, model: &Model, cx: &App) {
        if let Some(view) = &self.0 {
            let b = view.read(cx);
            if model.desk.kept.panel.tab != Some(b.tab)
                || Target::current(model).as_ref() != Some(&b.target)
            {
                self.0 = None;
            }
        }
    }

    pub fn show(
        &mut self,
        model: &Entity<Model>,
        tab: Tab,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let target = Target::current(model.read(cx))?;
        self.follow(model.read(cx), cx);
        if !feed::places::absolute(&target.folder) || target.folder.chars().any(char::is_control) {
            return None;
        }
        if self.0.is_none() {
            let reader = (cx.try_global::<Reader>()?.0)();
            self.0 = Some(cx.new(|cx| Browser::new(model, target, tab, reader, window, cx)));
        }
        Some(self.0.clone()?.into_any_element())
    }

    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.0
            .as_ref()
            .is_some_and(|v| v.read(cx).input.focus_handle(cx).is_focused(window))
    }

    pub fn find(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(view) = &self.0 {
            view.update(cx, |b, cx| {
                b.back(cx);
                b.input.focus_handle(cx).focus(window, cx);
            });
        }
    }

    pub fn back(&mut self, cx: &mut App) -> bool {
        self.0
            .as_ref()
            .is_some_and(|view| view.update(cx, Browser::back))
    }
}

struct Browser {
    target: Target,
    tab: Tab,
    read: Arc<Read>,
    connection: Option<String>,
    input: Entity<InputState>,
    file: Option<Entry>,
    names: Rc<Vec<Entry>>,
    rows: Rc<Vec<Entry>>,
    text: Rc<Vec<String>>,
    widest: Option<usize>,
    error: Option<Problem>,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
    next: Option<Query>,
}

impl Browser {
    fn new(
        model: &Entity<Model>,
        target: Target,
        tab: Tab,
        read: Arc<Read>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = crate::words::search_field(model, tr::FIND_FILE_OR_TEXT, window, cx);
        cx.subscribe(&input, |view: &mut Self, _, event, cx| {
            if let InputEvent::Change = event {
                view.list(cx);
            }
        })
        .detach();
        let mut view = Self {
            target,
            tab,
            read,
            input,
            connection: None,
            file: None,
            names: Rc::default(),
            rows: Rc::default(),
            text: Rc::default(),
            widest: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
            task: None,
            next: None,
        };
        view.list(cx);
        view
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        self.file = None;
        let words = self.input.read(cx).value().trim().to_owned();
        let query = if self.tab == Tab::Changes {
            Query::Changes
        } else if words.is_empty() {
            Query::Files
        } else {
            Query::Search(words)
        };
        self.request(query, cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.file.is_none() {
            return false;
        }
        self.list(cx);
        true
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A new connection can have entirely different files. A fresh
        // directory listing must precede any read on it.
        self.connection = None;
        self.names = Rc::default();
        if !self.input.read(cx).value().is_empty() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.list(cx);
    }

    fn request(&mut self, query: Query, cx: &mut Context<Self>) {
        self.error = None;
        self.rows = Rc::default();
        self.text = Rc::default();
        if self.task.is_some() {
            self.next = Some(query);
            return;
        }
        let target = self.target.clone();
        let read = self.read.clone();
        self.task = Some(cx.spawn(async move |view, cx| {
            if matches!(query, Query::Search(_)) {
                cx.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
            }
            let Ok((query, connection)) = view.update(cx, |b, _| {
                (b.next.take().unwrap_or(query), b.connection.clone())
            }) else {
                return;
            };
            let (query, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = read(&target, connection.as_deref(), &query);
                    (query, result)
                })
                .await;
            let _ = view.update(cx, |b, cx| {
                if b.superseded(cx) {
                    return;
                }
                b.task = None;
                match result {
                    Err(error) => b.error = Some(error),
                    Ok(reply) => {
                        b.connection = Some(reply.connection);
                        b.show(query, reply.content);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Keep a single remote command in flight even when the keyboard
    /// outruns the connection. Skip intermediate search strings.
    fn superseded(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(next) = self.next.take() {
            self.task = None;
            self.request(next, cx);
            return true;
        }
        false
    }

    fn show(&mut self, query: Query, content: Content) {
        self.scroll = UniformListScrollHandle::new();
        match content {
            Content::Entries(hits) => {
                if let Query::Search(words) = query {
                    let needle = words.to_lowercase();
                    let names = self
                        .names
                        .iter()
                        .filter(|e| e.name.to_lowercase().contains(&needle));
                    self.rows = Rc::new(names.cloned().chain(hits).collect());
                } else {
                    self.rows = Rc::new(hits);
                    self.names = self.rows.clone();
                }
            }
            Content::Text(text) => {
                self.text = Rc::new(text.lines().map(String::from).collect());
                self.widest = self
                    .text
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, line)| line.chars().count())
                    .map(|(i, _)| i);
                if let Some(line) = self.file.as_ref().and_then(|f| f.line) {
                    self.scroll
                        .scroll_to_item_strict(line.saturating_sub(1), ScrollStrategy::Center);
                }
            }
        }
    }

    fn message(&self, cx: &App) -> Option<&'static str> {
        Some(match self.error {
            Some(Problem::Unavailable) => tr::REMOTE_CONNECTION_UNAVAILABLE.get(),
            Some(Problem::Unsupported) => tr::UNSUPPORTED_PREVIEW.get(),
            Some(Problem::TooLarge) => tr::REMOTE_TOO_LARGE.get(),
            None if self.task.is_some() => tr::LOADING.get(),
            None if !self.rows.is_empty() || !self.text.is_empty() => return None,
            None if self.file.is_some() => tr::DOCUMENT_IS_EMPTY.get(),
            None if self.tab == Tab::Changes => tr::NO_FILE_CHANGES.get(),
            None if !self.input.read(cx).value().trim().is_empty() => tr::NOTHING_FOUND.get(),
            None => tr::FOLDER_IS_EMPTY.get(),
        })
    }

    fn content(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        if let Some(message) = self.message(cx) {
            return div()
                .id("remote-state")
                .debug_selector(|| "remote-state".into())
                .p(px(12.))
                .text_color(look.dim)
                .child(message)
                .into_any_element();
        }
        let view = cx.weak_entity();
        if let Some(file) = &self.file {
            let diff = file.kind != Kind::File;
            let mark = file.line;
            let lines = self.text.clone();
            return uniform_list("remote-code", lines.len(), move |range, _, _| {
                range
                    .map(|index| {
                        let text = &lines[index];
                        let color = match text.as_bytes().first() {
                            Some(b'+') if diff => look.good,
                            Some(b'-') if diff => look.bad,
                            Some(b'@') if diff => look.focus,
                            _ => look.text,
                        };
                        div()
                            .id(("remote-line", index))
                            .debug_selector(move || format!("remote-line-{index}"))
                            .h(px(21.))
                            .px(px(8.))
                            .font_family(mono())
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .when(mark == Some(index + 1), |d| d.bg(look.selected))
                            .when(!diff, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .w(px(42.))
                                        .text_right()
                                        .text_color(look.dim)
                                        .child((index + 1).to_string()),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_color(color)
                                    .child(text.clone()),
                            )
                    })
                    .collect()
            })
            .with_width_from_item(self.widest)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element();
        }
        let rows = self.rows.clone();
        uniform_list("remote-entries", rows.len(), move |range, _, _| {
            range
                .map(|index| {
                    let entry = rows[index].clone();
                    let view = view.clone();
                    let name = match entry.line {
                        Some(line) => format!("{} · {line}", entry.name),
                        None => entry.name.clone(),
                    };
                    div()
                        .id(("remote-entry", index))
                        .debug_selector(move || format!("remote-entry-{index}"))
                        .role(gpui::Role::Button)
                        .aria_label(name.clone())
                        .cursor_pointer()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .hover(|d| d.bg(look.hover))
                        .child(div().truncate().child(name))
                        .child(
                            div()
                                .truncate()
                                .text_color(look.dim)
                                .child(entry.detail.clone()),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |b, cx| {
                                b.file = Some(entry.clone());
                                b.request(Query::Read(entry.clone()), cx);
                            });
                        })
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    }
}

impl Render for Browser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let back = if self.tab == Tab::Changes {
            tr::BACK_TO_CHANGES
        } else {
            tr::BACK_TO_FILES
        };
        let label = self.file.as_ref().map_or(&self.target.folder, |f| &f.name);
        let heading = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(36.))
            .px(px(8.))
            .when(self.file.is_some(), |bar| {
                bar.child(
                    button("remote-back".into(), "arrow-left", back.get(), look)
                        .debug_selector(|| "remote-back".into())
                        .on_click(cx.listener(|b, _, _, cx| {
                            b.back(cx);
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{} · {}", self.target.machine, label)),
            )
            .child(
                div()
                    .text_size(px(SMALL))
                    .text_color(look.dim)
                    .child(tr::READ_ONLY.get()),
            )
            .child(
                button(
                    "remote-refresh".into(),
                    "reload",
                    tr::RELOAD_PREVIEW.get(),
                    look,
                )
                .debug_selector(|| "remote-refresh".into())
                .on_click(cx.listener(|b, _, window, cx| b.refresh(window, cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_color(look.text)
            .child(heading)
            .when(self.tab == Tab::Files && self.file.is_none(), |body| {
                body.child(
                    div()
                        .id("remote-search")
                        .debug_selector(|| "remote-search".into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .h(px(30.))
                        .mx(px(8.))
                        .mb(px(6.))
                        .px(px(8.))
                        .rounded(px(7.))
                        .bg(look.hover)
                        .child(icon("search", 13., look.dim))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.input))),
                )
            })
            .child(div().flex_1().min_h_0().child(self.content(look, cx)))
    }
}
