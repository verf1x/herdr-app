//! No click in the picker can dispatch. Only the separate preview has a
//! send button. Results outlive the dialog, even after an uncertain reply.
use super::*;
use feed::icons::icon;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{App, Focusable, Role, WeakEntity, div, px};
use gpui_base::input::{Input, InputEvent, InputState};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Choose,
    Preview,
    Results,
}

struct Review {
    model: WeakEntity<Model>,
    controls: over::Controls,
    search: Entity<InputState>,
    source: Option<Source>,
    choices: Vec<Target>,
    step: Step,
    selected: BTreeSet<usize>,
}

pub(crate) fn open(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let m = model.read(cx);
    let source = if m.has_receipts() {
        None
    } else if let Some(s) = m.share_source() {
        Some(s)
    } else {
        model.update(cx, |m, cx| m.say(tr::SHARE_PLAIN.get().into(), cx));
        return;
    };
    let choices = source.as_ref().map(|s| m.recipients(s)).unwrap_or_default();
    let step = if source.is_some() {
        Step::Choose
    } else {
        Step::Results
    };
    over::open(
        model,
        "share-text",
        Place::Center,
        window,
        cx,
        |window, cx: &mut Context<Review>| {
            let search = crate::words::search_field(model, tr::SHARE_FIND, window, cx);
            cx.subscribe_in(&search, window, |view, _, event, window, cx| match event {
                InputEvent::Change => {
                    view.controls.scroll.set_offset(Default::default());
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => window.focus_next(cx),
                _ => {}
            })
            .detach();
            if step == Step::Choose {
                search.focus_handle(cx).focus(window, cx);
            }
            cx.observe(model, |_, _, cx| cx.notify()).detach();
            Review {
                model: model.downgrade(),
                controls: Default::default(),
                search,
                source,
                choices,
                step,
                selected: BTreeSet::new(),
            }
        },
    );
}

impl Review {
    fn current(&self, cx: &Context<Self>) -> Option<Entity<Model>> {
        self.model.upgrade().filter(|m| {
            m.read(cx)
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
        })
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Preview || self.selected.is_empty() {
            return;
        }
        let Some(model) = self.current(cx) else {
            return;
        };
        let Some(source) = self.source.take() else {
            return;
        };
        let targets = std::mem::take(&mut self.choices)
            .into_iter()
            .enumerate()
            .filter_map(|(i, target)| self.selected.contains(&i).then_some(target))
            .collect();
        model.update(cx, |m, cx| m.share_text(source, targets, cx));
        if !model.read(cx).has_receipts() {
            return over::close(&model, window, cx);
        }
        self.selected.clear();
        self.step = Step::Results;
        self.controls.scroll.set_offset(Default::default());
        self.controls.focus("share-close", window, cx);
        cx.notify();
    }

    fn inspect(&mut self, rows: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.current(cx) else {
            return;
        };
        let m = model.read(cx);
        if self.step != Step::Results || (rows.len() == 2 && m.windows.single()) {
            return;
        }
        let mut chats = rows.iter().filter_map(|i| {
            let r = m.share.receipts.get(*i)?;
            r.inspectable(m).then(|| r.target.chat.clone())
        });
        let Some(first) = chats.next() else { return };
        let second = chats.next();
        if rows.len() == 2 && second.is_none() {
            return;
        }
        over::close(&model, window, cx);
        model.update(cx, |m, cx| m.inspect_chats(first, second, window, cx));
    }

    fn row(
        &self,
        i: usize,
        target: &Target,
        result: Option<(&'static str, bool)>,
        look: Look,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected.contains(&i);
        let step = self.step;
        let view = step == Step::Results;
        let available = result.is_none_or(|(_, can)| can);
        let pick = step != Step::Preview && available;
        let title = if target.existing.is_none() {
            format!("{} · {}", tr::NEW_THREAD.get(), target.title)
        } else {
            target.title.clone()
        };
        let details = format!("{title}\n{}\n{}", target.detail, target.chat);
        let line = self
            .controls
            .item(("share-choice", i), look, cx)
            .debug_selector(|| format!("share-choice-{i}"))
            .role(if pick { Role::CheckBox } else { Role::Group })
            .aria_label(details.clone())
            .when_some(result, |d, (status, _)| d.aria_description(status))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .flex_1()
            .p(px(7.))
            .rounded(px(7.))
            .when(pick, |d| {
                d.aria_toggled(selected.into())
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if selected { look.focus } else { look.dim })
                            .when(selected, |d| {
                                d.bg(look.selected).child(icon("check", 13., look.text))
                            }),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.step == step
                            && !v.selected.remove(&i)
                            && (!view || v.selected.len() < 2)
                        {
                            v.selected.insert(i);
                        }
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .when(step == Step::Choose, |d| d.truncate())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_color(look.muted)
                            .when(step == Step::Choose, |d| d.truncate())
                            .child(target.detail.clone()),
                    )
                    .when_some(result, |d, (status, _)| {
                        d.child(
                            div()
                                .text_color(if available { look.works } else { look.asks })
                                .debug_selector(|| format!("share-status-{i}: {status}"))
                                .child(status),
                        )
                    }),
            )
            .tooltip(feed::says(details));
        div()
            .flex_none()
            .flex()
            .items_center()
            .child(line)
            .when(view && available, |d| {
                d.child(
                    self.controls
                        .item(("inspect", i), look, cx)
                        .debug_selector(|| format!("share-open-{i}"))
                        .role(Role::Button)
                        .aria_label(tr::SHARE_OPEN.get())
                        .cursor_pointer()
                        .p(px(8.))
                        .rounded(px(7.))
                        .hover(|s| s.bg(look.hover))
                        .child(icon("arrow-right", 15., look.text))
                        .tooltip(feed::says(tr::SHARE_OPEN.get().into()))
                        .on_click(
                            cx.listener(move |view, _, window, cx| view.inspect(&[i], window, cx)),
                        ),
                )
            })
    }
}

impl Receipt {
    fn inspectable(&self, model: &Model) -> bool {
        matches!(self.state, State::Accepted | State::Unknown) && self.target.still_there(model)
    }

    fn label(&self, model: &Model) -> &'static str {
        match self.state {
            State::Creating(_) | State::Scheduling => tr::SHARE_WAIT.get(),
            State::Accepted => {
                let pending = model
                    .open
                    .iter()
                    .find(|o| o.chat == self.target.chat)
                    .and_then(|o| o.head.later.as_ref());
                if pending.is_some_and(|p| p.message.id == self.id && p.paused.is_some()) {
                    tr::SHARE_PAUSED.get()
                } else {
                    tr::SHARE_ACCEPTED.get()
                }
            }
            State::Refused(why) => why,
            State::Unknown => tr::CHECK_THREADS_BEFORE_RETRY.get(),
        }
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(model) = self.model.upgrade() else {
            return div();
        };
        let m = model.read(cx);
        let look = Look::of(cx);
        let size = window.viewport_size();
        let choosing = self.step == Step::Choose;
        let preview = self.step == Step::Preview;
        let results = self.step == Step::Results;
        let count = self.selected.len();
        let prompt = self
            .source
            .as_ref()
            .map_or_else(|| m.share.text.clone(), |s| s.text.clone());
        let search = self.search.read(cx).value().trim().to_lowercase();
        let rows = self.choices.iter().enumerate().filter(|(i, target)| {
            if preview {
                return self.selected.contains(i);
            }
            search.is_empty()
                || target.title.to_lowercase().contains(&search)
                || target.detail.to_lowercase().contains(&search)
        });
        let note = if results && m.windows.single() {
            tr::SHARE_MAIN
        } else if results {
            tr::SHARE_RESULTS
        } else if preview {
            tr::SHARE_PREVIEW
        } else {
            tr::SHARE_CHOOSE
        };
        let action = |id: &'static str, text: String| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text.clone())
                .cursor_pointer()
                .rounded(px(7.))
                .px(px(11.))
                .py(px(7.))
                .hover(|s| s.bg(look.hover))
                .child(text)
        };
        let (key, label) = match self.step {
            Step::Choose => ("share-next", tr::NEXT),
            Step::Preview => ("share-confirm", tr::SEND),
            Step::Results => ("share-compare", tr::SHARE_COMPARE),
        };
        let active = if results {
            count == 2 && !m.windows.single()
        } else {
            count > 0
        };
        let step = self.step;
        div()
            .flex()
            .flex_col()
            .p(px(15.))
            .gap(px(9.))
            .text_size(px(SMALL))
            .w(px(530.).min(size.width - px(20.)))
            .max_h(size.height - px(20.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr::SHARE_TEXT.get().trim_end_matches('…')),
            )
            .child(div().text_color(look.muted).child(note.get()))
            .when(choosing, |d| {
                d.child(
                    div()
                        .id("share-search")
                        .debug_selector(|| "share-search".into())
                        .border_1()
                        .rounded(px(7.))
                        .border_color(if self.search.focus_handle(cx).is_focused(window) {
                            look.focus
                        } else {
                            look.border
                        })
                        .child(Input::new(&self.search)),
                )
            })
            .child(
                div()
                    .id("share-list")
                    .min_h_0()
                    .max_h(px(345.).min(size.height * 0.53))
                    .track_scroll(&self.controls.scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when(!choosing, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .mb(px(8.))
                                .rounded(px(7.))
                                .bg(look.hover)
                                .p(px(8.))
                                .child(prompt),
                        )
                    })
                    .when(choosing && rows.clone().next().is_none(), |d| {
                        d.child(div().p(px(9.)).child(tr::SHARE_NONE.get()))
                    })
                    .children(rows.map(|(i, t)| self.row(i, t, None, look, cx)))
                    .children(m.share.receipts.iter().enumerate().map(|(i, r)| {
                        self.row(i, &r.target, Some((r.label(m), r.inspectable(m))), look, cx)
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .when(results && m.share.pending.is_empty(), |d| {
                        d.child(
                            action("share-again", tr::SHARE_AGAIN.get().into()).on_click(
                                cx.listener(|v, _, window, cx| {
                                    if let Some(model) = v.current(cx)
                                        && model.read(cx).share.pending.is_empty()
                                    {
                                        model.update(cx, |m, cx| {
                                            m.share.text.clear();
                                            m.share.receipts.clear();
                                            cx.notify();
                                        });
                                        over::close(&model, window, cx);
                                        open(&model, window, cx);
                                    }
                                }),
                            ),
                        )
                    })
                    .child(
                        action(
                            "share-close",
                            if preview { tr::BACK } else { tr::CLOSE }.get().into(),
                        )
                        .on_click(cx.listener(move |v, _, window, cx| {
                            if v.step != step {
                                return;
                            }
                            if preview {
                                v.step = Step::Choose;
                                v.search.focus_handle(cx).focus(window, cx);
                                cx.notify();
                            } else if let Some(model) = v.current(cx) {
                                over::close(&model, window, cx);
                            }
                        })),
                    )
                    .when(!results || !m.windows.single(), |d| {
                        d.child(
                            action(key, format!("{} ({count})", label.get()))
                                .bg(look.focus)
                                .text_color(look.over)
                                .when(!active, |d| d.opacity(0.5).cursor_default())
                                .when(active, |d| {
                                    d.on_click(cx.listener(move |v, _, window, cx| {
                                        if v.step != step {
                                            return;
                                        }
                                        match step {
                                            Step::Choose => {
                                                v.step = Step::Preview;
                                                v.controls.scroll.set_offset(Default::default());
                                                v.controls.focus("share-close", window, cx);
                                                cx.notify();
                                            }
                                            Step::Preview => v.send(window, cx),
                                            Step::Results => {
                                                let rows: Vec<_> =
                                                    v.selected.iter().copied().collect();
                                                if rows.len() == 2 {
                                                    v.inspect(&rows, window, cx)
                                                }
                                            }
                                        }
                                    }))
                                }),
                        )
                    }),
            )
    }
}

impl Model {
    pub(crate) fn inspect_chats(
        &mut self,
        first: String,
        second: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::shell::thread_tabs::checkout;
        let separate = second.as_deref().is_some_and(|id| {
            self.desk.row(&first).map(checkout) != self.desk.row(id).map(checkout)
        });
        self.go(Page::Chat(first), cx);
        if let Some(other) = second {
            if separate {
                self.thread_window(other, window, cx);
            } else {
                self.go(Page::Chat(other), cx);
            }
        }
    }
}
