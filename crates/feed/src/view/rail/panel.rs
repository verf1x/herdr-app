// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (prompts.js, rail.js and chat/outline.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! The indicators and the hover/search panel. Both consume their own wheel
//! events. They are absolutely positioned over the list and do not resize it.
use super::*;
use gpui::{MouseButton, ScrollEvent};
use gpui_base::input::Input;
use ticks::{arc, snippet, ticks};

impl Feed {
    fn hover_area(&mut self, area: usize, over: bool, cx: &mut Context<Self>) {
        self.rail.over[area] = over;
        self.rail.leave = None;
        if !self.rail.over.iter().any(|b| *b) && self.rail.find.is_none() {
            self.rail.leave = Some(cx.spawn(async move |feed, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let _ = feed.update(cx, |feed, cx| {
                    if feed.rail.find.is_none() && feed.rail.hover.take().is_some() {
                        cx.notify();
                    }
                });
            }));
        }
    }

    fn wheel_prompts(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let delta = -f32::from(event.delta.pixel_delta(px(20.)).y);
        if delta == 0. {
            return;
        }
        if self.rail.wheel * delta < 0. {
            self.rail.wheel = 0.;
        }
        self.rail.wheel += delta;
        if self.rail.wheel.abs() >= 14. {
            self.rail.wheel = 0.;
            self.step_prompt(delta.signum() as isize, cx);
        }
    }

    pub(in crate::view) fn message_rail(
        &mut self,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.rail.enabled || self.large.is_some() {
            return vec![];
        }
        let (width, high) = (f32::from(self.size.width), f32::from(self.size.height));
        let search = self.rail.find.is_some();
        let over = self.rail.hover.as_ref();
        if !search && (width < 512. || high < 90. || self.rail.list.is_empty()) {
            return vec![];
        }
        let open = over.is_some() || search;
        let (length, active) = if let Some(find) = self.rail.find.as_ref() {
            (find.matches.len(), find.choice)
        } else {
            (
                self.rail.list.len(),
                over.map_or_else(|| self.current_prompt(), |o| o.index),
            )
        };
        let marks = over
            .and_then(|o| o.marks.clone())
            .unwrap_or_else(|| ticks(length, high, active, over.map(|o| o.slot)));
        let mut elements = Vec::new();
        if !marks.is_empty() {
            let at = ((high - marks.len() as f32 * 11.) / 2.).round();
            let mut rail = div()
                .id("message-rail")
                .debug_selector(|| "message-rail".into())
                .absolute()
                .right(px(9.))
                .top(px(at))
                .w(px(24.))
                .flex()
                .flex_col()
                .occlude()
                .on_hover(cx.listener(|feed, on: &bool, _, cx| feed.hover_area(0, *on, cx)))
                .on_scroll(cx.listener(|feed, event, _, cx| feed.wheel_prompts(event, cx)))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation()
                });
            let held = std::rc::Rc::new(marks);
            for (slot, &mark) in held.iter().enumerate() {
                let (height, depth) = arc(slot, held.len());
                let tick = div()
                    .w_full()
                    .h(px(height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none();
                let Some(i) = mark else {
                    rail = rail.child(tick);
                    continue;
                };
                let n = self.rail.find.as_ref().map_or(i, |s| s.matches[i]);
                let Some(row) = self.rail.list.get(n) else {
                    continue;
                };
                let lit = active == i;
                let (wide, alpha) = match (lit, open) {
                    (true, true) => (19., 1.),
                    (true, false) => (12., 0.55),
                    (false, true) => (5. + 4. * depth, 0.45 * depth),
                    (false, false) => (5. + 4. * depth, 0.23 * depth),
                };
                let id = row.id.clone();
                let label = if row.text.is_empty() {
                    tr::FILES.get().to_owned()
                } else {
                    row.text.clone()
                };
                let marks = held.clone();
                rail = rail.child(
                    tick.id(("prompt-mark", slot))
                        .debug_selector(|| format!("prompt-mark-{slot}"))
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .cursor_pointer()
                        .on_mouse_move(cx.listener(move |feed, _, _, cx| {
                            if feed.rail.find.is_some()
                                || feed.rail.hover.as_ref().is_some_and(|o| o.index == n)
                            {
                                return;
                            }
                            feed.rail.hover = Some(Hover {
                                index: n,
                                slot,
                                marks: Some((*marks).clone()),
                            });
                            feed.rail.wheel = 0.;
                            feed.ask_outline(cx);
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |feed, _, _, cx| feed.pick_prompt(&id, cx)))
                        .child(
                            div()
                                .w(px(wide))
                                .h(px(2.))
                                .rounded(px(1.))
                                .when(lit, |d| d.debug_selector(|| format!("active-prompt-{n}")))
                                .bg(if lit && open { look.works } else { look.text })
                                .opacity(alpha),
                        ),
                );
            }
            elements.push(rail.into_any_element());
        }
        if open {
            elements.push(self.prompt_panel(width, high, look, window, cx));
        }
        elements
    }

    fn prompt_panel(
        &mut self,
        width: f32,
        high: f32,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search = self.rail.find.is_some();
        let (count, selected) = match &self.rail.find {
            Some(find) => (find.matches.len(), find.choice),
            None => (
                self.rail.list.len(),
                self.rail.selected().unwrap_or_default(),
            ),
        };
        let radius = (((high - 150.) / 60.) as usize).min(3);
        let visible = count.min(2 * radius + 1);
        let from = selected.saturating_sub(radius).min(count - visible);
        let tall = if count == 0 {
            84.
        } else {
            138. + (visible - 1) as f32 * 30.
        };
        let mark = self.rail.hover.as_ref().map_or(0., |over| {
            let n = ticks(count, high, selected, None).len();
            (over.slot as f32 + 0.5 - n as f32 / 2.) * 11.
        });
        let top = (high / 2. + mark - (selected - from) as f32 * 30. - 85.)
            .min(high - tall - 6.)
            .max(4.);
        let mut head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .w_full()
            .h(px(32.))
            .text_size(px(12.))
            .text_color(look.muted);
        if let Some(find) = self.rail.find.as_mut() {
            if find.language != lang::is_russian() {
                find.language = lang::is_russian();
                find.field.update(cx, |field, cx| {
                    field.set_placeholder(tr::FIND_YOUR_MESSAGES.get(), window, cx)
                });
            }
            head = head.child(icon("search", 13., look.dim)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .text_color(look.text)
                    .child(Input::new(&find.field)),
            );
        } else {
            head = head.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::YOUR_MESSAGES.get()),
            );
        }
        if count > 0 && self.branch {
            let n = self
                .rail
                .find
                .as_ref()
                .map_or(selected, |f| f.matches[selected]);
            let p = &self.rail.list[n];
            if self.head.asks.is_empty() {
                let id = p.id.clone();
                let shortcut = if cfg!(target_os = "macos") {
                    "⌥↩"
                } else {
                    "Alt+Enter"
                };
                let tip = format!("{}  {shortcut}", tr::REUSE_PROMPT.get());
                head = head.child(
                    button("reuse-prompt".into(), "message-square-plus", &tip, look)
                        .debug_selector(|| "reuse-prompt".into())
                        .on_click(cx.listener(move |feed, _, _, cx| feed.reuse_prompt(&id, cx))),
                );
            }
            let branch = Branch {
                through: kit::Through {
                    id: p.id.clone(),
                    at: p.at,
                },
                excerpt: p.text.clone(),
            };
            head = head.child(
                button(
                    "continue-prompt".into(),
                    "arrow-right",
                    tr::CONTINUE_FROM_MESSAGE.get(),
                    look,
                )
                .debug_selector(|| "continue-prompt".into())
                .on_click(cx.listener(move |feed, _, _, cx| {
                    feed.exit_prompts(cx);
                    cx.emit(FeedEvent::Branch(branch.clone()));
                })),
            );
        }
        if count > 0 {
            let counter = format!("{} {} {count}", selected + 1, tr::OF.get());
            head = head.child(
                div()
                    .flex_none()
                    .debug_selector(|| format!("prompt-count: {counter}"))
                    .child(counter),
            );
        }
        if search {
            head = head.child(
                button("close-prompts".into(), "x", tr::CLOSE_ESC.get(), look)
                    .debug_selector(|| "close-prompts".into())
                    .on_click(cx.listener(|feed, _, _, cx| feed.exit_prompts(cx))),
            );
        } else {
            head = head.child(
                button(
                    "find-prompts".into(),
                    "search",
                    tr::FIND_YOUR_MESSAGES.get(),
                    look,
                )
                .debug_selector(|| "find-prompts".into())
                .on_click(cx.listener(|feed, _, window, cx| feed.find_prompts(window, cx))),
            );
        }
        let container = div()
            .id("prompts")
            .debug_selector(|| "prompts".into())
            .key_context("Prompts")
            .absolute()
            .right(px(32.))
            .top(px(top))
            .pr(px(6.))
            .w(px((width - 48.).clamp(150., 366.)))
            .occlude()
            .on_hover(cx.listener(|feed, on: &bool, _, cx| feed.hover_area(1, *on, cx)))
            .on_scroll(cx.listener(|feed, event, _, cx| feed.wheel_prompts(event, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|feed, _: &PreviousPrompt, _, cx| feed.step_prompt(-1, cx)))
            .on_action(cx.listener(|feed, _: &NextPrompt, _, cx| feed.step_prompt(1, cx)))
            .on_action(cx.listener(|feed, _: &GoToPrompt, _, cx| {
                if let Some(id) = feed.rail.anchor() {
                    feed.pick_prompt(&id, cx)
                }
            }))
            .on_action(cx.listener(|feed, _: &ReusePrompt, _, cx| {
                if let Some(id) = feed.rail.anchor() {
                    feed.reuse_prompt(&id, cx)
                }
            }))
            .on_action(cx.listener(|feed, _: &ClosePrompts, _, cx| feed.exit_prompts(cx)));
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .p(px(5.))
            .rounded(px(12.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .shadow_lg()
            .child(head);
        if count == 0 {
            panel = panel.child(
                div()
                    .debug_selector(|| "no-prompts".into())
                    .h(px(40.))
                    .p(px(8.))
                    .text_size(px(13.))
                    .text_color(look.dim)
                    .child(tr::NONE_FOUND.get()),
            );
        }
        for index in from..from + visible {
            let n = self.rail.find.as_ref().map_or(index, |f| f.matches[index]);
            let p = &self.rail.list[n];
            let on = index == selected;
            let name = if p.text.is_empty() {
                tr::FILES.get().to_owned()
            } else {
                snippet(
                    &p.text,
                    self.rail.find.as_ref().and_then(|f| f.phrase.as_ref()),
                    ((width / 10.) as usize).min(42),
                )
            };
            let id = p.id.clone();
            let mut line = div()
                .id(("prompt", n))
                .debug_selector(|| format!("prompt-{n}"))
                .role(gpui::Role::Button)
                .aria_label(name.clone())
                .flex()
                .flex_col()
                .w_full()
                .flex_none()
                .h(px(if on { 94. } else { 30. }))
                .justify_center()
                .px(px(10.))
                .gap(px(4.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_color(if on { look.text } else { look.muted })
                .text_size(px(if on { 13. } else { 12. }))
                .hover(|style| style.bg(look.hover))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |feed, _, _, cx| feed.pick_prompt(&id, cx)))
                .when(on, |d| d.bg(look.selected))
                .child(
                    div()
                        .w_full()
                        .when(on, |d| {
                            d.font_weight(FontWeight::SEMIBOLD)
                                .line_height(px(17.))
                                .max_h(px(34.))
                                .overflow_hidden()
                        })
                        .when(!on, |d| d.truncate())
                        .child(name),
                );
            if on {
                let reply = self.preview_reply(p);
                line = line.child(
                    div()
                        .flex()
                        .w_full()
                        .items_end()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(look.muted)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .line_height(px(16.))
                                .max_h(px(32.))
                                .overflow_hidden()
                                .debug_selector(|| format!("prompt-reply: {reply}"))
                                .child(reply),
                        )
                        .child(div().flex_none().child(lang::ago(p.at, now()))),
                );
            }
            panel = panel.child(line);
        }
        container.child(panel).into_any_element()
    }
}
