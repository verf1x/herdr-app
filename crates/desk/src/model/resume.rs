//! Explicitly continue interrupted work. The selection describes the exact
//! turns the person reviewed, independent of later changes in list order.
use super::*;
use crate::words::called;
use feed::icons::icon;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{App, Role, WeakEntity, div, px};
use talk::wire::Interrupted;

#[derive(Default)]
pub(super) struct Batch {
    pub(super) pending: BTreeMap<u64, String>,
    accepted: usize,
    skipped: Vec<String>,
    uncertain: bool,
}

struct Choice {
    chat: String,
    title: String,
    folder: String,
    agent: String,
    expected: Interrupted,
    included: bool,
}

impl Model {
    pub(crate) fn has_interruptions(&self) -> bool {
        !self.restarting()
            && self.resume.pending.is_empty()
            && self.desk.rows().iter().any(|r| self.candidate(r).is_some())
    }

    fn candidate(&self, row: &Row) -> Option<Interrupted> {
        let expected = row.interruption()?;
        if !self.desk.agent(&row.agent)?.installed
            || self.editing(&row.chat)
            || self.open.iter().any(|o| {
                o.chat == row.chat && {
                    let h = &o.head;
                    h.status != Status::Idle
                        || !h.queue.is_empty()
                        || !h.asks.is_empty()
                        || !h.jobs.is_empty()
                        || h.hold.is_some()
                }
            })
        {
            return None;
        }
        Some(expected)
    }

    fn start_resume(&mut self, choices: Vec<Choice>, cx: &mut Context<Self>) {
        if self.wait_for_engine(cx) || !self.resume.pending.is_empty() {
            return;
        }
        for choice in choices.into_iter().filter(|c| c.included) {
            let current = self
                .desk
                .row(&choice.chat)
                .filter(|r| r.folder == choice.folder)
                .and_then(|r| self.candidate(r));
            if current.as_ref() != Some(&choice.expected) {
                self.resume.skipped.push(choice.title);
                continue;
            }
            let id = self.request(Request::ResumeInterrupted {
                chat: choice.chat,
                expected: Box::new(choice.expected),
                ticket: new_id(),
                russian: feed::lang::is_russian(),
            });
            self.resume.pending.insert(id, choice.title);
        }
        self.resume_summary(cx);
    }

    pub(super) fn resumed(&mut self, id: u64, error: Option<Refusal>, cx: &mut Context<Self>) {
        let Some(name) = self.resume.pending.remove(&id) else {
            return;
        };
        match error {
            None => self.resume.accepted += 1,
            Some(Refusal::Restarting) => self.resume.uncertain = true,
            Some(_) => self.resume.skipped.push(name),
        }
        self.resume_summary(cx);
    }

    fn resume_summary(&mut self, cx: &mut Context<Self>) {
        if !self.resume.pending.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.resume);
        let accepted = tr::RESUME_ACCEPTED.with(&batch.accepted.to_string());
        if batch.uncertain {
            self.warn(&accepted, tr::CHECK_THREADS_BEFORE_RETRY.get().into(), cx);
        } else if batch.skipped.is_empty() {
            self.say(accepted, cx);
        } else {
            let skipped = tr::RESUME_SKIPPED.with(&batch.skipped.len().to_string());
            let names = batch
                .skipped
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
                .join(", ");
            self.warn(&accepted, format!("{skipped} · {names}"), cx);
        }
    }
}

struct Review {
    model: WeakEntity<Model>,
    controls: over::Controls,
    choices: Vec<Choice>,
}

pub(crate) fn open(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let source = model.read(cx);
    if !source.has_interruptions() {
        return;
    }
    let choices = source
        .desk
        .rows()
        .iter()
        .filter_map(|row| {
            Some(Choice {
                chat: row.chat.clone(),
                title: called(&row.title),
                folder: row.folder.clone(),
                agent: source.desk.agent(&row.agent)?.name.clone(),
                expected: source.candidate(row)?,
                included: true,
            })
        })
        .collect();
    over::open(
        model,
        "resume-interrupted",
        Place::Center,
        window,
        cx,
        |_, _| Review {
            model: model.downgrade(),
            controls: over::Controls::default(),
            choices,
        },
    );
}

impl Review {
    fn finish(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade() else {
            return;
        };
        if !model
            .read(cx)
            .over
            .as_ref()
            .is_some_and(|o| o.contains(cx.entity_id()))
        {
            return;
        }
        over::close(&model, window, cx);
        if confirmed && self.choices.iter().any(|c| c.included) {
            let choices = std::mem::take(&mut self.choices);
            model.update(cx, |m, cx| m.start_resume(choices, cx));
        }
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let size = window.viewport_size();
        let count = self.choices.iter().filter(|c| c.included).count();
        let confirm = format!("{} ({count})", tr::CONTINUE.get());
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .w(px(440.).min(size.width - px(20.)))
            .text_size(px(SMALL))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr::RESUME_INTERRUPTED.get().trim_end_matches('…')),
            )
            .child(div().text_color(look.muted).child(tr::RESUME_PREVIEW.get()))
            .child(tr::QUOTED_TITLE.with(tr::GO_ON_FROM_WHERE_YOU_STOPPED.get()))
            .child(
                div()
                    .id("resume-list")
                    .track_scroll(&self.controls.scroll)
                    .max_h(px(320.).min((size.height - px(192.)).max(px(58.))))
                    .overflow_y_scroll()
                    .children(self.choices.iter().enumerate().map(|(i, c)| {
                        let detail = format!("{} · {}", c.agent, c.folder);
                        let on = c.included;
                        self.controls
                            .item(("resume-choice", i), look, cx)
                            .debug_selector(|| format!("resume-choice-{}", c.chat))
                            .role(Role::CheckBox)
                            .aria_label(format!("{}, {detail}", c.title))
                            .aria_toggled(on.into())
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(7.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(|s| s.bg(look.hover))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(17.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_1()
                                    .rounded(px(4.))
                                    .border_color(if on { look.focus } else { look.dim })
                                    .when(on, |d| {
                                        d.bg(look.selected).child(icon("check", 13., look.text))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(c.title.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(look.muted)
                                            .child(detail.clone()),
                                    ),
                            )
                            .tooltip(feed::says(detail))
                            .on_click(cx.listener(move |review, _, _, cx| {
                                review.choices[i].included = !on;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.controls
                            .item("resume-cancel", look, cx)
                            .debug_selector(|| "resume-cancel".into())
                            .role(Role::Button)
                            .aria_label(tr::CANCEL.get())
                            .px(px(12.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(|s| s.bg(look.hover))
                            .child(tr::CANCEL.get())
                            .on_click(cx.listener(|review, _, window, cx| {
                                review.finish(false, window, cx)
                            })),
                    )
                    .child(
                        self.controls
                            .item("resume-confirm", look, cx)
                            .debug_selector(|| "resume-confirm".into())
                            .role(Role::Button)
                            .aria_label(confirm.clone())
                            .px(px(12.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .bg(look.focus)
                            .text_color(look.over)
                            .child(confirm)
                            .when(count == 0, |d| d.opacity(0.5))
                            .when(count > 0, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(|review, _, window, cx| {
                                        review.finish(true, window, cx)
                                    }))
                            }),
                    ),
            )
    }
}
