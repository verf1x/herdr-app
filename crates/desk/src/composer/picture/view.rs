use super::*;
use gpui::{
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Point, Role, canvas, point, rgb,
};

impl Editor {
    fn at(&self, p: Point<Pixels>) -> (f32, f32) {
        let size = self.picture.as_ref().unwrap().size;
        let area = self.bounds.get();
        let pos = p - area.origin;
        let coordinate = |value: Pixels, width: Pixels, n: u32| {
            let fraction = f32::from(value) / f32::from(width).max(1.);
            (fraction * n as f32).clamp(0., (n - 1) as f32)
        };
        (
            coordinate(pos.x, area.size.width, size.0),
            coordinate(pos.y, area.size.height, size.1),
        )
    }

    fn start(&mut self, down: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.marks.len() >= ink::LIMIT {
            return;
        }
        let from = self.at(down.position);
        self.drag = Some(Mark {
            tool: self.tool,
            from,
            to: from,
        });
        cx.stop_propagation();
        cx.notify();
    }

    fn finish(&mut self, up: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(mut mark) = self.drag.take() else {
            return;
        };
        mark.to = self.at(up.position);
        if mark.visible() {
            self.marks.push(mark);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn paper(
        &self,
        picture: &Picture,
        room: (f32, f32),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bounds = self.bounds.clone();
        let size = picture.size;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let zoom = (room.0 / w).min(room.1 / h).min(4.);
        let mut marks = self.marks.clone();
        marks.extend(self.drag);
        let drawing = canvas(
            move |area, _, _| bounds.set(area),
            move |area, _, window, _| {
                let sx = f32::from(area.size.width) / w;
                let sy = f32::from(area.size.height) / h;
                let at = |(x, y): (f32, f32)| area.origin + point(px(x * sx), px(y * sy));
                ink::lines(&marks, size, |mark, width, color| {
                    let mut path = PathBuilder::stroke(px((width * sx).max(0.65)));
                    mark.segments(width, |a, b| {
                        path.move_to(at(a));
                        path.line_to(at(b));
                    });
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                });
            },
        );
        div()
            .id("picture-paper")
            .debug_selector(|| "picture-paper".into())
            .role(Role::Image)
            .aria_label(tr::MARK_PICTURE.get())
            .flex_none()
            .relative()
            .overflow_hidden()
            .w(px((w * zoom).max(1.)))
            .h(px((h * zoom).max(1.)))
            .cursor(gpui::CursorStyle::Crosshair)
            .child(
                img(picture.preview.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .child(drawing.absolute().inset_0())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start))
            .on_mouse_move(cx.listener(|editor, e: &MouseMoveEvent, _, cx| {
                if let Some(mut mark) = editor.drag {
                    if e.pressed_button == Some(MouseButton::Left) {
                        mark.to = editor.at(e.position);
                        editor.drag = Some(mark);
                    } else {
                        editor.drag = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let viewport = window.viewport_size();
        let room = (
            (f32::from(viewport.width) - 52.).clamp(220., 1040.),
            (f32::from(viewport.height) - 166.).clamp(48., 750.),
        );
        let narrow = room.0 < 520.;
        let text = if self.busy {
            tr::DRAWING.get()
        } else if self.failed {
            tr::PASTE_COULD_NOT_BE_SAVED.get()
        } else if self.marks.len() == ink::LIMIT {
            tr::PICTURE_LIMIT.get()
        } else {
            tr::PICTURE_TIP.get()
        };
        let caption = if self.original.is_some() {
            tr::USE_MARKED_COPY.get()
        } else {
            tr::ATTACH_WINDOW.get()
        };
        let item = |id: &'static str, words: &'static str, cx: &App| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(words)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .h(px(30.))
                .px(px(9.))
                .cursor_pointer()
                .when(id != "picture-accept", |d| d.hover(|s| s.bg(look.hover)))
        };
        let tool = |id: &'static str,
                    name: &'static str,
                    label: &'static str,
                    tool: Tool,
                    cx: &mut Context<Self>| {
            let active = self.tool == tool;
            item(id, label, cx)
                .aria_toggled(active.into())
                .tooltip(feed::says(label.to_owned()))
                .when(active, |d| d.bg(look.selected))
                .child(icon(
                    name,
                    15.,
                    if active { look.focus } else { look.muted },
                ))
                .when(!narrow, |d| d.gap(px(5.)).child(label))
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.tool = tool;
                    cx.notify()
                }))
        };
        let tools = div()
            .flex()
            .gap(px(5.))
            .items_center()
            .child(tool(
                "picture-arrow",
                "arrow-right",
                tr::PICTURE_ARROW.get(),
                Tool::Arrow,
                cx,
            ))
            .child(tool(
                "picture-box",
                "square",
                tr::PICTURE_BOX.get(),
                Tool::Box,
                cx,
            ))
            .child(
                item("picture-undo", tr::UNDO_MARK.get(), cx)
                    .tooltip(feed::says(tr::UNDO_MARK.get().to_owned()))
                    .child(icon("undo-2", 15., look.muted))
                    .when(self.marks.is_empty() || self.busy, |d| d.opacity(0.4))
                    .on_click(cx.listener(|editor, _, _, cx| {
                        if !editor.busy {
                            editor.marks.pop();
                            cx.notify()
                        }
                    })),
            )
            .child(
                div()
                    .text_color(look.muted)
                    .child(self.marks.len().to_string())
                    .debug_selector(|| format!("picture-count-{}", self.marks.len())),
            );
        let actions = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .justify_end()
            .child(
                item("picture-cancel", tr::CANCEL.get(), cx)
                    .child(tr::CANCEL.get())
                    .on_click(cx.listener(|editor, _, window, cx| {
                        if let Some(model) = editor.current(window, cx) {
                            over::close(&model, window, cx)
                        }
                    })),
            )
            .child(
                item("picture-accept", caption, cx)
                    .bg(look.focus)
                    .text_color(look.over)
                    .hover(|s| s.bg(look.focus).opacity(0.88))
                    .child(caption)
                    .when(!self.can_save(), |d| d.opacity(0.5))
                    .when(self.can_save(), |d| {
                        d.on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx)))
                    }),
            );
        let mut body = div()
            .flex()
            .flex_col()
            .p(px(12.))
            .gap(px(10.))
            .text_size(px(SMALL))
            .w(px(room.0 + 24.));
        if let Some(picture) = &self.picture {
            body = body
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .items_center()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr::MARK_PICTURE.get()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(if self.failed { look.bad } else { look.muted })
                                .child(text),
                        ),
                )
                .child(
                    div()
                        .rounded(px(7.))
                        .bg(look.side)
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .child(self.paper(picture, room, cx)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(narrow, |d| d.flex_col())
                        .justify_between()
                        .child(tools)
                        .child(actions),
                );
        } else {
            body = body.max_w(px(400.)).child(tr::LOADING.get()).child(actions);
        }
        body
    }
}
