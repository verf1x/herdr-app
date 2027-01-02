//! What the agents already announced in this exact working directory.
//! Opening and refreshing never run a command or start a provider.
use super::*;
use crate::{Desk, Engine, Happened, Page, over};
use gpui::{App, ClipboardItem, Focusable, Role};
use gpui_base::input::{Input, InputEvent, InputState};
use talk::{
    Sought,
    tools::{Entry, Kind, List, Status, identifier},
    wire::Request,
};

const PAGE: usize = 40;

pub(super) fn folder(desk: &Desk) -> Option<&str> {
    if desk.engine != Engine::Here {
        return None;
    }
    let here = match &desk.page {
        Page::New => desk.kept.folder.as_str(),
        Page::Chat(id) if !talk::snapshot::is_view(id) => desk.shown_row()?.folder.as_str(),
        _ => return None,
    };
    feed::places::absolute(here).then_some(here)
}

pub(super) fn open(model: &Entity<Model>, path: String, window: &mut Window, cx: &mut App) {
    if folder(&model.read(cx).desk) != Some(&path) {
        return;
    }
    over::open(
        model,
        "agent-tools",
        over::Place::Center,
        window,
        cx,
        |window, cx| {
            let field = crate::words::search_field(model, tr::TOOLS_SEARCH, window, cx);
            cx.subscribe_in(&field, window, |tools: &mut Tools, _, ev, w, cx| match ev {
                InputEvent::Change => tools.page(0, cx),
                InputEvent::PressEnter { .. } => w.focus_next(cx),
                _ => {}
            })
            .detach();
            field.focus_handle(cx).focus(window, cx);
            cx.subscribe(model, |tools: &mut Tools, _, ev, cx| match ev {
                Happened::Tools(None) => tools.clear(cx),
                Happened::Tools(Some(result))
                    if tools.sent == Some(result.tag) && tools.current(cx) =>
                {
                    let mut reply = result.clone();
                    reply
                        .rows
                        .retain(|entry| identifier(&entry.agent) && identifier(&entry.name));
                    tools.sent = None;
                    tools.result = Some(reply);
                    cx.notify();
                }
                _ => {}
            })
            .detach();
            cx.observe(model, |tools: &mut Tools, _, cx| {
                if !tools.current(cx) {
                    tools.clear(cx);
                }
            })
            .detach();
            let mut tools = Tools {
                model: model.clone(),
                path,
                field,
                sent: None,
                result: None,
                copied: None,
                start: 0,
                controls: Default::default(),
            };
            tools.refresh(cx);
            tools
        },
    );
}

struct Tools {
    model: Entity<Model>,
    path: String,
    field: Entity<InputState>,
    sent: Option<u64>,
    result: Option<List>,
    copied: Option<usize>,
    start: usize,
    controls: over::Controls,
}

fn label(kind: Kind) -> tr::Text {
    match kind {
        Kind::Skill => tr::SKILL,
        Kind::Command => tr::COMMAND,
        Kind::Server(state) => match state {
            Status::Starting => tr::CONNECTING,
            Status::Ready => tr::CONNECTED,
            Status::Login => tr::TOOLS_AUTH,
            Status::Failed => tr::FAILED,
            Status::Disabled => tr::TOOLS_DISABLED,
            Status::Unknown => tr::UNAVAILABLE,
        },
    }
}

fn token(entry: &Entry) -> String {
    match entry.kind {
        Kind::Skill => format!("${}", entry.name),
        Kind::Command => format!("/{}", entry.name),
        Kind::Server(_) => entry.name.clone(),
    }
}

impl Tools {
    fn current(&self, cx: &App) -> bool {
        folder(&self.model.read(cx).desk) == Some(self.path.as_str())
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.sent.is_some() || self.result.is_some() {
            self.sent = None;
            self.result = None;
            self.copied = None;
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.current(cx) {
            return;
        }
        self.clear(cx);
        self.page(0, cx);
        let tag = uuid::Uuid::new_v4().as_u64_pair().0;
        self.sent = Some(tag);
        self.model.read(cx).ask(Request::Tools {
            folder: self.path.clone(),
            tag,
        });
    }

    fn page(&mut self, start: usize, cx: &mut Context<Self>) {
        self.start = start;
        self.controls.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn copy(&mut self, tag: u64, index: usize, cx: &mut Context<Self>) {
        if !self.current(cx) {
            return;
        }
        let Some(entry) = self
            .result
            .as_ref()
            .filter(|r| r.tag == tag)
            .and_then(|r| r.rows.get(index))
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(token(entry)));
        self.copied = Some(index);
        cx.notify();
    }
}

impl Render for Tools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let row = || div().flex().flex_none().items_center().gap(px(7.));
        let action = |id: &'static str, text: tr::Text| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text.get())
                .flex()
                .items_center()
                .justify_center()
                .h(px(30.))
                .px(px(9.))
                .rounded(px(7.))
                .bg(look.hover)
                .hover(|s| s.bg(look.selected))
                .cursor_pointer()
                .child(text.get())
        };
        let mut body =
            div()
                .id("tool-list")
                .w(px((f32::from(room.width) - 24.).clamp(120., 520.)))
                .max_h(px((f32::from(room.height) - 24.).max(60.)))
                .overflow_y_scroll()
                .track_scroll(&self.controls.scroll)
                .p(px(15.))
                .flex()
                .flex_col()
                .gap(px(9.))
                .text_size(px(SMALL))
                .child(
                    row()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex_1()
                                .child(tr::AGENT_TOOLS.get()),
                        )
                        .when(self.current(cx), |d| {
                            d.child(action("tools-refresh", tr::TOOLS_REFRESH).on_click(
                                cx.listener(|tools, _, window, cx| {
                                    tools.field.focus_handle(cx).focus(window, cx);
                                    tools.refresh(cx);
                                }),
                            ))
                        })
                        .child(action("tools-close", tr::CLOSE).on_click(
                            cx.listener(|tools, _, w, cx| over::close(&tools.model, w, cx)),
                        )),
                )
                .child(div().truncate().flex_none().child(self.path.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(look.muted)
                        .child(tr::TOOLS_INFO.get()),
                )
                .child(
                    div()
                        .id("tools-search")
                        .debug_selector(|| "tools-search".into())
                        .flex_none()
                        .w_full()
                        .border_1()
                        .rounded(px(7.))
                        .border_color(if self.field.focus_handle(cx).is_focused(window) {
                            look.focus
                        } else {
                            look.border
                        })
                        .child(Input::new(&self.field)),
                );
        let note = |id: &'static str, text: tr::Text| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .flex_none()
                .role(Role::Label)
                .aria_label(text.get())
                .child(text.get())
        };
        let Some(list) = &self.result else {
            return if self.sent.is_some() {
                body.child(note("tools-loading", tr::LOADING))
            } else {
                body.child(note("tools-unavailable", tr::UNAVAILABLE))
            };
        };
        if list.more {
            body = body.child(note("tools-truncated", tr::TOOLS_TRUNCATED));
        }
        if list.rows.is_empty() {
            return body.child(note("tools-empty", tr::TOOLS_EMPTY));
        }
        let query = Sought::new(&self.field.read(cx).value());
        let mut matches = list
            .rows
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let category = label(entry.kind);
                let prefix = match entry.kind {
                    Kind::Server(_) => "MCP",
                    Kind::Skill => "$",
                    Kind::Command => "/",
                };
                query.in_any(&[&entry.agent, &entry.name, prefix, category.en, category.ru])
            })
            .skip(self.start)
            .peekable();
        if matches.peek().is_none() {
            return body.child(note("tools-none", tr::NOTHING_FOUND));
        }
        let page = matches.by_ref().take(PAGE).collect::<Vec<_>>();
        let next = matches.peek().is_some();
        let start = self.start;
        if start > 0 || next {
            body = body.child(
                row()
                    .when(start > 0, |d| {
                        d.child(action("tools-prev", tr::PREVIOUS).on_click(cx.listener(
                            move |tools, _, _, cx| tools.page(start.saturating_sub(PAGE), cx),
                        )))
                    })
                    .child(format!("{}–{}", start + 1, start + page.len()))
                    .when(next, |d| {
                        d.child(action("tools-next", tr::NEXT).on_click(
                            cx.listener(move |tools, _, _, cx| tools.page(start + PAGE, cx)),
                        ))
                    }),
            );
        }
        let tag = list.tag;
        for (index, entry) in page {
            let value = token(entry);
            let label = label(entry.kind).get();
            let kind = if matches!(entry.kind, Kind::Server(_)) {
                format!("MCP · {label}")
            } else {
                label.to_owned()
            };
            let copied = self.copied == Some(index);
            let title = if copied { tr::COPIED } else { tr::COPY };
            let caption = format!("{} {} · {} · {}", title.get(), value, entry.agent, kind);
            body = body.child(
                self.controls
                    .item(("tool", index), look, cx)
                    .debug_selector(move || format!("tool-{index}"))
                    .role(Role::Button)
                    .aria_label(caption.clone())
                    .tooltip(feed::says(caption))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .child(div().flex_1().truncate().child(value))
                    .child(
                        div()
                            .max_w(px(190.))
                            .truncate()
                            .text_color(look.muted)
                            .child(format!("{} · {kind}", entry.agent)),
                    )
                    .child(
                        div()
                            .text_color(if copied { look.good } else { look.works })
                            .child(title.get()),
                    )
                    .on_click(cx.listener(move |tools, _, _, cx| tools.copy(tag, index, cx))),
            );
        }
        body
    }
}
