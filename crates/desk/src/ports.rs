//! An explicit, local snapshot. Opening or copying an item never connects to it.
use crate::{Engine, Happened, Model, over};
use feed::{
    lang::book as tr,
    look::{Look, SMALL},
};
use gpui::{App, ClipboardItem, Context, Entity, Role, Window, div, prelude::*, px};
use talk::wire::{PortList, Request};

pub(crate) fn open(model: Entity<Model>, chat: String, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let state = model.read(cx);
        let Some(row) = state.desk.row(&chat).filter(|r| r.offers_ports()) else {
            return;
        };
        let mut panel = Ports {
            model: model.clone(),
            chat,
            turn: row.turn,
            folder: row.folder.clone(),
            agent: row.agent.clone(),
            tag: None,
            result: None,
            copied: None,
            controls: Default::default(),
        };
        over::open(
            &model,
            "thread-ports",
            over::Place::Center,
            window,
            cx,
            move |window, cx| {
                cx.subscribe_in(
                    &panel.model,
                    window,
                    |panel: &mut Ports, _, ev, window, cx| match ev {
                        Happened::Ports(None) => panel.invalidate(window, cx),
                        Happened::Ports(Some(answer))
                            if panel.tag == Some(answer.tag)
                                && panel.chat == answer.chat
                                && panel.current(cx) =>
                        {
                            panel.tag = None;
                            panel.result = Some(answer.clone());
                            cx.notify();
                        }
                        _ => {}
                    },
                )
                .detach();
                cx.observe_in(&panel.model, window, |panel: &mut Ports, _, window, cx| {
                    if !panel.current(cx) {
                        panel.invalidate(window, cx);
                    }
                })
                .detach();
                panel.refresh(cx);
                panel
            },
        );
    });
}

struct Ports {
    model: Entity<Model>,
    chat: String,
    turn: u64,
    folder: String,
    agent: String,
    tag: Option<u64>,
    result: Option<PortList>,
    copied: Option<u16>,
    controls: over::Controls,
}

impl Ports {
    fn current(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        model.desk.engine == Engine::Here
            && model.desk.row(&self.chat).is_some_and(|r| {
                r.turn == self.turn
                    && r.folder == self.folder
                    && r.agent == self.agent
                    && r.offers_ports()
            })
    }

    fn invalidate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tag.is_none() && self.result.is_none() {
            return;
        }
        self.tag = None;
        self.result = None;
        self.copied = None;
        if self
            .model
            .read(cx)
            .over
            .as_ref()
            .is_some_and(|o| o.contains(cx.entity_id()))
        {
            self.controls.focus("ports-close", window, cx);
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.tag.is_some() || !self.current(cx) {
            return;
        }
        let tag = uuid::Uuid::new_v4().as_u64_pair().0;
        self.tag = Some(tag);
        self.result = None;
        self.copied = None;
        self.model.read(cx).ask(Request::Ports {
            chat: self.chat.clone(),
            turn: self.turn,
            tag,
        });
        cx.notify();
    }

    fn copy(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.current(cx)
            && self
                .result
                .as_ref()
                .and_then(|r| r.listeners.as_ref())
                .is_some_and(|list| list.contains(&port))
        {
            cx.write_to_clipboard(ClipboardItem::new_string(port.to_string()));
            self.copied = Some(port);
            cx.notify();
        }
    }
}

impl Render for Ports {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let action = |id: &'static str, text: &'static str| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text)
                .flex()
                .items_center()
                .justify_center()
                .h(px(30.))
                .px(px(9.))
                .rounded(px(7.))
                .bg(look.hover)
                .hover(|s| s.bg(look.selected))
                .cursor_pointer()
                .child(text)
        };
        let row = || div().flex().flex_none().items_center().gap(px(7.));
        let mut body =
            div()
                .id("port-list")
                .w(px((f32::from(room.width) - 24.).clamp(120., 340.)))
                .max_h(px((f32::from(room.height) - 24.).max(60.)))
                .overflow_y_scroll()
                .track_scroll(&self.controls.scroll)
                .p(px(15.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .text_size(px(SMALL))
                .child(
                    row()
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex_1()
                                .child(tr::THREAD_PORTS.get()),
                        )
                        .child(action("ports-close", tr::CLOSE.get()).on_click(
                            cx.listener(|this, _, w, cx| over::close(&this.model, w, cx)),
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(look.muted)
                        .child(tr::PORTS_INFO.get()),
                );
        let ports = self.result.as_ref().and_then(|r| r.listeners.as_ref());
        let message = if self.tag.is_some() {
            Some(("ports-loading", tr::LOADING))
        } else if ports.is_none() {
            Some(("ports-unavailable", tr::PORTS_UNAVAILABLE))
        } else if self.result.as_ref().is_some_and(|r| r.partial) {
            Some(("ports-partial", tr::PORTS_PARTIAL))
        } else if ports.is_some_and(|p| p.is_empty()) {
            Some(("ports-none", tr::PORTS_NONE))
        } else {
            None
        };
        if let Some((id, words)) = message {
            body = body.child(
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .role(Role::Label)
                    .aria_label(words.get())
                    .child(words.get()),
            );
        }
        for &port in ports.into_iter().flatten() {
            let copied = self.copied == Some(port);
            let title = if copied { tr::COPIED } else { tr::COPY };
            body = body.child(
                self.controls
                    .item(("listener", usize::from(port)), look, cx)
                    .debug_selector(move || format!("port-{port}"))
                    .role(Role::Button)
                    .aria_label(format!("{} TCP {port}", title.get()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(32.))
                    .px(px(9.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .child(div().flex_1().child(format!("TCP {port}")))
                    .child(
                        div()
                            .text_color(if copied { look.good } else { look.works })
                            .child(title.get()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(port, cx))),
            );
        }
        if self.tag.is_none() && self.current(cx) {
            body = body.child(action("ports-refresh", tr::PORTS_REFRESH.get()).on_click(
                cx.listener(|this, _, w, cx| {
                    this.controls.focus("ports-close", w, cx);
                    this.refresh(cx);
                }),
            ));
        }
        body
    }
}
