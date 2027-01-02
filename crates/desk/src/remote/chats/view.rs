use super::{
    content::{detail, status, title},
    *,
};
use gpui::{ClipboardItem, Div, Stateful, list};
use talk::Sought;

const COUNT: usize = 24;

fn row() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
}

fn note(name: &'static str, text: tr::Text) -> Stateful<Div> {
    div()
        .id(name)
        .debug_selector(|| name.to_owned())
        .flex_none()
        .role(Role::Label)
        .aria_label(text.get())
        .child(text.get())
}

fn input(
    controls: &over::Controls,
    name: &'static str,
    field: &Entity<InputState>,
    look: Look,
    w: &Window,
    cx: &App,
) -> Div {
    controls
        .field(field.focus_handle(cx))
        .debug_selector(|| name.to_owned())
        .flex_none()
        .w_full()
        .p(px(5.))
        .border_1()
        .rounded(px(7.))
        .border_color(if field.focus_handle(cx).is_focused(w) {
            look.focus
        } else {
            look.border
        })
        .child(Input::new(field))
}

impl Chats {
    pub(super) fn button(
        &self,
        key: &'static str,
        text: tr::Text,
        look: Look,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.controls
            .item(key, look, cx)
            .debug_selector(|| key.to_owned())
            .role(Role::Button)
            .aria_label(text.get())
            .flex()
            .items_center()
            .justify_center()
            .min_h(px(28.))
            .px(px(8.))
            .rounded(px(7.))
            .bg(look.hover)
            .hover(|style| style.bg(look.selected))
            .cursor_pointer()
            .child(text.get())
    }

    fn header(&self, look: Look, cx: &Context<Self>) -> Div {
        let can_leave = self.waiting.is_none();
        let title = self
            .link
            .as_ref()
            .map(|link| link.host.clone())
            .unwrap_or_else(|| tr::REMOTE_CHATS.get().into());
        row()
            .child(
                div()
                    .id("ssh-title")
                    .min_w(px(70.))
                    .flex_1()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title.clone())
                    .tooltip(feed::says(title)),
            )
            .when(can_leave && self.current.is_some(), |d| {
                d.child(
                    self.button("ssh-back", tr::BACK, look, cx)
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.post(Call::Back, json!({"op":"unsub"}), w, cx);
                        })),
                )
            })
            .when(self.link.is_some(), |d| {
                d.child(
                    self.button("ssh-disconnect", tr::SSH_LEAVE, look, cx)
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.disconnect(false, w, cx);
                        })),
                )
            })
            .child(
                self.button("ssh-close", tr::CLOSE, look, cx)
                    .on_click(cx.listener(|this, _, w, cx| {
                        if let Some(model) = this.model.upgrade() {
                            over::close(&model, w, cx);
                        }
                    })),
            )
    }

    fn index(&self, look: Look, w: &Window, cx: &Context<Self>) -> Div {
        let query = Sought::new(&self.filter.read(cx).value());
        let mut matches = self
            .rows
            .iter()
            .filter(|(_, r)| {
                query.in_any(&[
                    field(r, "agent"),
                    field(r, "title"),
                    field(r, "line"),
                    field(r, "cwd"),
                    field(r, "project"),
                    field(r, "branch"),
                    field(r, "model"),
                ])
            })
            .collect::<Vec<_>>();
        matches.sort_unstable_by_key(|(id, r)| {
            (
                std::cmp::Reverse(r["updated"].as_i64().unwrap_or_default()),
                *id,
            )
        });
        let mut body = div().flex().flex_none().flex_col().gap(px(6.)).child(input(
            &self.controls,
            "ssh-search",
            &self.filter,
            look,
            w,
            cx,
        ));
        if matches.is_empty() {
            return body.child(note("ssh-no-chats", tr::SSH_EMPTY).text_color(look.muted));
        }
        let start = self.start.min((matches.len() - 1) / COUNT * COUNT);
        let more = matches.len() > start + COUNT;
        if more || start > 0 {
            body = body.child(
                row()
                    .when(start > 0, |d| {
                        d.child(self.button("ssh-prev", tr::PREVIOUS, look, cx).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.start = start.saturating_sub(COUNT);
                                this.reset(cx);
                            }),
                        ))
                    })
                    .child(format!(
                        "{}–{} / {}",
                        start + 1,
                        (start + COUNT).min(matches.len()),
                        matches.len()
                    ))
                    .when(more, |d| {
                        d.child(
                            self.button("ssh-next", tr::NEXT, look, cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.start = start + COUNT;
                                    this.reset(cx);
                                })),
                        )
                    }),
            );
        }
        let version = self.connection;
        for (n, (chat, info)) in matches.into_iter().skip(start).take(COUNT).enumerate() {
            let name = title(info);
            let meta = detail(info);
            let chat = chat.clone();
            let state = status(info);
            let color = if state == tr::NEEDS_YOU {
                look.focus
            } else {
                look.muted
            };
            body = body.child(
                self.controls
                    .item(("ssh-thread", n), look, cx)
                    .debug_selector(move || format!("ssh-thread-{n}"))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .aria_description(meta.clone())
                    .cursor_pointer()
                    .flex_none()
                    .rounded(px(7.))
                    .p(px(7.))
                    .hover(|s| s.bg(look.hover))
                    .child(
                        row()
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .child(div().text_color(color).child(state.get())),
                    )
                    .child(div().text_color(look.muted).truncate().child(meta))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.connection == version && this.current.is_none() {
                            this.pick(chat.clone(), w, cx);
                        }
                    })),
            );
        }
        body
    }

    fn transcript(&self, c: &Current, height: f32, look: Look, cx: &Context<Self>) -> Div {
        let state = c.shown().list.clone();
        let owner = cx.weak_entity();
        let body = list(state.clone(), move |n, _, cx| {
            let empty = || div().into_any_element();
            let Some(panel) = owner.upgrade() else {
                return empty();
            };
            let this = panel.read(cx);
            let Some(current) = &this.current else {
                return empty();
            };
            let Some((item, range)) = current.shown().block(n) else {
                return empty();
            };
            let color = match item.kind.as_str() {
                "error" => look.bad,
                "tool" | "think" | "note" => look.muted,
                _ => look.text,
            };
            let mut chunk = div().w_full().pr(px(10.)).pl(px(7.)).text_color(color);
            if range.start == 0 {
                let key = current.key.clone();
                let id = item.id.clone();
                let copied = this.copied.as_ref() == Some(&id);
                let caption = if copied { tr::COPIED } else { tr::COPY };
                let who = item.who(field(&current.state, "agent"));
                let mine = item.kind == "user";
                let weak = owner.clone();
                chunk = chunk.pt(px(9.)).child(
                    row()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(if mine { look.focus } else { look.muted })
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(who),
                        )
                        .child(
                            div()
                                .id(("ssh-copy", n))
                                .debug_selector(move || format!("ssh-copy-{n}"))
                                .role(Role::Button)
                                .aria_label(tr::COPY_MESSAGE.get())
                                .text_color(look.muted)
                                .rounded(px(4.))
                                .px(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(look.hover))
                                .child(caption.get())
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        let Some(c) =
                                            this.current.as_ref().filter(|c| c.key == key)
                                        else {
                                            return;
                                        };
                                        if let Some(item) =
                                            c.shown().items.iter().find(|i| i.id == id)
                                        {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                item.text.clone(),
                                            ));
                                            this.copied = Some(item.id.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                );
            }
            chunk
                .child(div().child(item.text[range].to_owned()))
                .into_any_element()
        })
        .size_full();
        let bar = gpui_base::Scrollbar::vertical(&state);
        div()
            .debug_selector(|| "ssh-history".into())
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .bg(look.hover)
            .rounded(px(8.))
            .child(body)
            .child(div().absolute().inset_0().child(bar))
    }

    fn thread(&self, c: &Current, look: Look, w: &Window, cx: &Context<Self>) -> AnyElement {
        let pending = self.waiting.is_some();
        let name = title(&c.state);
        let info = detail(&c.state);
        let mut body = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(7.))
            .child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(div().text_color(look.muted).child(status(&c.state).get())),
            )
            .child(
                div()
                    .id("ssh-folder")
                    .flex_none()
                    .text_color(look.muted)
                    .truncate()
                    .child(info.clone())
                    .tooltip(feed::says(info)),
            );
        if !c.snapshot {
            return body
                .child(note("ssh-loading", tr::LOADING))
                .into_any_element();
        }
        if let Some(answer) = &c.answer {
            return body.child(self.form(answer, look, cx)).into_any_element();
        }
        let history = c.shown();
        let live = c.past.is_none();
        if !pending && (history.older || !live) {
            body =
                body.child(
                    row()
                        .when(history.older, |d| {
                            d.child(self.button("ssh-earlier", tr::EARLIER, look, cx).on_click(
                                cx.listener(|this, _, w, cx| this.earlier("before", w, cx)),
                            ))
                        })
                        .when(!live && history.newer, |d| {
                            d.child(self.button("ssh-later", tr::NEXT, look, cx).on_click(
                                cx.listener(|this, _, w, cx| this.earlier("after", w, cx)),
                            ))
                        })
                        .when(!live, |d| {
                            d.child(self.button("ssh-last", tr::SSH_LAST, look, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(c) = &mut this.current {
                                        c.past = None;
                                        c.live.list.scroll_to_end();
                                        this.copied = None;
                                        cx.notify();
                                    }
                                }),
                            ))
                        }),
                );
        }
        let height = (f32::from(w.viewport_size().height) - 310.).clamp(110., 440.);
        body = body.child(self.transcript(c, height, look, cx));
        if !live {
            return body.into_any_element();
        }
        let Some(target) = c.target() else {
            return body
                .child(note("ssh-read-only", tr::READ_ONLY))
                .into_any_element();
        };
        let queue = entries(&c.state["queue"]);
        if !queue.is_empty() {
            body = body.child(div().flex_none().text_color(look.muted).child(format!(
                "{} · {}",
                tr::SSH_QUEUED.get(),
                queue.len()
            )));
        }
        if !pending && self.drafts.uncertain(&c.key) {
            let key = c.key.clone();
            return body
                .child(note("ssh-unknown", tr::SSH_UNCERTAIN).text_color(look.bad))
                .child(
                    self.button("ssh-verify", tr::SSH_VERIFY, look, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.drafts.save(&key, |d| d.uncertain = false);
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        body = body.child(
            self.controls
                .field(c.message.focus_handle(cx))
                .flex_none()
                .w_full()
                .debug_selector(|| "ssh-message".into())
                .p(px(6.))
                .rounded(px(7.))
                .border_1()
                .border_color(if c.message.focus_handle(cx).is_focused(w) {
                    look.focus
                } else {
                    look.border
                })
                .child(Textarea::new(&c.message)),
        );
        if !pending {
            let (send, new, stop, answer) = (
                target.to_owned(),
                target.to_owned(),
                target.to_owned(),
                target.to_owned(),
            );
            let can_send = !c.message.read(cx).value().trim().is_empty();
            let asking = !entries(&c.state["asks"]).is_empty();
            let busy = matches!(field(&c.state, "status"), "blocked" | "working");
            body = body.child(
                row()
                    .child(
                        self.button("ssh-create", tr::NEW_THREAD, look, cx)
                            .tooltip(feed::says(tr::SSH_SAME.get().to_owned()))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.post(Call::New, json!({"op":"chat.new","target":new}), w, cx);
                            })),
                    )
                    .when(busy, |d| {
                        d.child(
                            self.button("ssh-stop", tr::STOP, look, cx)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.post(
                                        Call::Stop,
                                        json!({"op":"chat.stop","target":stop}),
                                        w,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(asking, |d| {
                        d.child(
                            self.button("ssh-answer", tr::ANSWER, look, cx)
                                .bg(look.selected)
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.answer(&answer, w, cx)),
                                ),
                        )
                    })
                    .when(can_send, |d| {
                        d.child(
                            self.button("ssh-send", tr::SEND, look, cx)
                                .bg(look.selected)
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.send(&send, w, cx)),
                                ),
                        )
                    }),
            );
        }
        body.into_any_element()
    }
}

impl Render for Chats {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = w.viewport_size();
        let mut body = div()
            .id("ssh-panel")
            .w(px((f32::from(room.width) - 20.).clamp(100., 720.)))
            .max_h(px((f32::from(room.height) - 20.).max(60.)))
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .p(px(if room.width < px(320.) { 6. } else { 14. }))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(SMALL))
            .child(self.header(look, cx));
        if let Some(reason) = self.notice {
            body = body.child(note("ssh-alert", reason).text_color(look.bad));
        }
        if self.waiting.is_some() && self.current.as_ref().is_some_and(|c| c.snapshot) {
            body = body.child(note("ssh-pending", tr::LOADING).text_color(look.muted));
        }
        match &self.link {
            None => body
                .child(input(&self.controls, "ssh-host", &self.host, look, w, cx))
                .child(
                    row().child(
                        self.button("ssh-connect", tr::SSH_CONNECT, look, cx)
                            .bg(look.selected)
                            .on_click(cx.listener(|this, _, w, cx| this.connect(w, cx))),
                    ),
                )
                .child(note("ssh-help", tr::SSH_HELP).text_color(look.muted)),
            Some(link) if !link.online => body.child(note("ssh-connecting", tr::CONNECTING)),
            Some(_) => {
                if let Some(current) = &self.current {
                    body.child(self.thread(current, look, w, cx))
                } else {
                    body.child(self.index(look, w, cx))
                }
            }
        }
    }
}
