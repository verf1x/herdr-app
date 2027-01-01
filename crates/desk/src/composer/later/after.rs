//! A dependency on the current turn, not on whichever turn is next in a chat.
//! The picker takes a snapshot. A new completion token needs a new choice.
use super::*;
use crate::{model::DraftTarget, over, words};
use gpui::{Role, WeakEntity};
use talk::{dispatch::After, wire::Row};

struct Choice {
    after: After,
    heading: String,
    detail: String,
    search: String,
}

fn heading(row: &Row, turn: u64) -> String {
    format!(
        "{} · {} {turn}",
        words::called(&row.title),
        tr::TURN_NUMBER.get()
    )
}

impl Choice {
    fn new(row: &Row, target: Option<&Row>) -> Option<Self> {
        let after = After::new(row, target)?;
        let heading = heading(row, after.turn);
        let detail = format!("{} · {} · {}", row.agent, row.folder, row.chat);
        let search = format!("{heading} {detail}").to_lowercase();
        Some(Self {
            after,
            heading,
            detail,
            search,
        })
    }
}

pub(super) fn status(m: &Model, after: &After, paused: Option<Paused>) -> String {
    let source = m.desk.row(&after.chat).map_or_else(
        || format!("{} · {} {}", after.chat, tr::TURN_NUMBER.get(), after.turn),
        |r| heading(r, after.turn),
    );
    let state = match paused {
        Some(Paused::Changed) => tr::LATER_CHANGED,
        Some(Paused::Unavailable) => tr::LATER_UNAVAILABLE,
        Some(_) => tr::AFTER_PAUSED,
        None => tr::AFTER_WAITING,
    };
    format!("{} · {source}", state.get())
}

struct Review {
    model: WeakEntity<Model>,
    composer: WeakEntity<Composer>,
    target: DraftTarget,
    to: Destination,
    draft: Draft,
    search: Entity<InputState>,
    controls: over::Controls,
    choices: Vec<Choice>,
    selected: Option<usize>,
}

impl Composer {
    pub(super) fn choose_after(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.later.picker else {
            return;
        };
        let m = self.model.read(cx);
        let Some(target) = m.draft_target() else {
            return;
        };
        if picker.page != m.desk.page
            || m.schedule_target().as_ref() != Some(&picker.to)
            || !m.can_wait_for_turn(&picker.to)
            || !self.notes(cx).is_empty()
        {
            self.close_later(w, cx);
            return;
        }
        let to = picker.to.clone();
        let draft = self.draft(cx);
        let choices = m
            .desk
            .rows()
            .iter()
            .filter_map(|row| Choice::new(row, m.desk.open()))
            .collect();
        let composer = cx.weak_entity();
        self.close_later(w, cx);
        let model = &self.model;
        over::open(
            model,
            "after-turn",
            over::Place::Center,
            w,
            cx,
            |w, cx: &mut Context<Review>| {
                let search = words::search_field(model, tr::AFTER_FIND, w, cx);
                cx.subscribe_in(&search, w, |view, _, event, w, cx| match event {
                    InputEvent::Change => {
                        view.controls.scroll.set_offset(Default::default());
                        cx.notify()
                    }
                    InputEvent::PressEnter { .. } => w.focus_next(cx),
                    _ => {}
                })
                .detach();
                search.focus_handle(cx).focus(w, cx);
                cx.observe(model, |_, _, cx| cx.notify()).detach();
                Review {
                    model: model.downgrade(),
                    composer,
                    target,
                    to,
                    draft,
                    search,
                    controls: Default::default(),
                    choices,
                    selected: None,
                }
            },
        );
    }
}

impl Review {
    fn current(&self, m: &Model, choice: &Choice) -> bool {
        m.draft_target().as_ref() == Some(&self.target)
            && m.schedule_target().as_ref() == Some(&self.to)
            && m.can_wait_for_turn(&self.to)
            && m.waits_for(&choice.after)
    }

    fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade().filter(|m| {
            m.read(cx)
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
        }) else {
            return;
        };
        let Some(choice) = self.selected.take().and_then(|i| self.choices.get(i)) else {
            return;
        };
        let valid = self.current(model.read(cx), choice);
        over::close(&model, w, cx);
        let updated = valid
            && self.composer.upgrade().is_some_and(|c| {
                c.update(cx, |c, cx| {
                    if !c.notes(cx).is_empty() || c.draft(cx) != self.draft {
                        return false;
                    }
                    c.stage_draft(
                        self.draft.clone(),
                        When::After(choice.after.clone()),
                        self.to.clone(),
                        w,
                        cx,
                    );
                    true
                })
            });
        if !updated {
            model.update(cx, |m, cx| m.say(tr::AFTER_CHANGED.get().into(), cx));
        }
    }

    fn row(&self, i: usize, choice: &Choice, look: Look, cx: &Context<Self>) -> AnyElement {
        let label = format!("{}\n{}", choice.heading, choice.detail);
        self.controls
            .item(("after-source", i), look, cx)
            .debug_selector(|| format!("after-source-{i}"))
            .role(Role::Button)
            .aria_label(label.clone())
            .tooltip(feed::says(label))
            .flex()
            .flex_none()
            .flex_col()
            .min_w_0()
            .p(px(7.))
            .gap(px(3.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|s| s.bg(look.hover))
            .child(div().truncate().child(choice.heading.clone()))
            .child(
                div()
                    .truncate()
                    .text_color(look.muted)
                    .child(choice.detail.clone()),
            )
            .on_click(cx.listener(move |v, _, w, cx| {
                v.selected = Some(i);
                v.controls.scroll.set_offset(Default::default());
                v.controls.focus("after-back", w, cx);
                cx.notify()
            }))
            .into_any_element()
    }

    fn address(&self, m: &Model) -> String {
        let title = m.desk.open().map_or_else(
            || tr::NEW_THREAD.get().to_owned(),
            |r| words::called(&r.title),
        );
        let agent = &self.to.agent;
        let model = self
            .to
            .settings
            .model
            .as_deref()
            .unwrap_or_else(|| tr::AS_CONFIGURED.get());
        let access = words::agent_access(Some(agent), self.to.settings.allows()).0;
        format!(
            "{title} · {agent} · {model} · {access} · {}",
            self.to.folder
        )
    }
}

impl Render for Review {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(model) = self.model.upgrade() else {
            return div();
        };
        let m = model.read(cx);
        let look = Look::of(cx);
        let size = w.viewport_size();
        let selected = self.selected.and_then(|i| self.choices.get(i));
        let empty = div().text_color(look.muted).p(px(8.));
        let ready = selected.is_some_and(|choice| self.current(m, choice));
        let list = div()
            .id("after-list")
            .track_scroll(&self.controls.scroll)
            .max_h(px(345.).min(size.height * 0.52))
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));
        let list = if let Some(source) = selected {
            let excerpt = acts::line(&self.draft.text, 280);
            let text = format!(
                "{excerpt}  ·  {} {}",
                tr::FILES.get(),
                self.draft.files.len()
            );
            list.child(
                div()
                    .flex_none()
                    .text_color(look.muted)
                    .child(tr::AFTER_FROM.get()),
            )
            .child(div().flex_none().child(source.heading.clone()))
            .child(
                div()
                    .flex_none()
                    .text_color(look.muted)
                    .child(source.detail.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(7.))
                    .text_color(look.muted)
                    .child(tr::AFTER_TO.get()),
            )
            .child(div().flex_none().child(self.address(m)))
            .child(
                div()
                    .flex_none()
                    .bg(look.hover)
                    .rounded(px(6.))
                    .p(px(7.))
                    .child(text),
            )
            .when(!ready, |d| {
                d.child(
                    div()
                        .id("after-changed")
                        .debug_selector(|| "after-changed".into())
                        .flex_none()
                        .text_color(look.bad)
                        .child(tr::AFTER_CHANGED.get()),
                )
            })
        } else {
            let query = self.search.read(cx).value().trim().to_lowercase();
            let matches =
                self.choices.iter().enumerate().filter(|(_, choice)| {
                    choice.search.contains(&query) && m.waits_for(&choice.after)
                });
            list.when(matches.clone().next().is_none(), |d| {
                d.child(empty.child(tr::AFTER_NONE.get()))
            })
            .children(matches.map(|(i, choice)| self.row(i, choice, look, cx)))
        };
        let button = |id: &'static str, text: tr::Text| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text.get())
                .child(text.get())
                .cursor_pointer()
                .rounded(px(7.))
                .px(px(9.))
                .py(px(6.))
                .hover(|s| s.bg(look.hover))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .text_size(px(SMALL))
            .w(px(525.).min(size.width - px(20.)))
            .max_h(size.height - px(20.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::AFTER_TITLE.get()),
            )
            .child(div().text_color(look.muted).child(tr::AFTER_NOTE.get()))
            .when(selected.is_none(), |d| {
                d.child(
                    div()
                        .id("after-query")
                        .debug_selector(|| "after-query".into())
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if self.search.focus_handle(cx).is_focused(w) {
                            look.focus
                        } else {
                            look.border
                        })
                        .child(Input::new(&self.search)),
                )
            })
            .child(list)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(5.))
                    .when(selected.is_some(), |d| {
                        d.child(button("after-back", tr::BACK).on_click(cx.listener(
                            |v, _, w, cx| {
                                v.selected = None;
                                v.search.focus_handle(cx).focus(w, cx);
                                cx.notify()
                            },
                        )))
                    })
                    .child(
                        button("after-cancel", tr::CANCEL)
                            .on_click(move |_, w, cx| over::close(&model, w, cx)),
                    )
                    .when(ready, |d| {
                        d.child(
                            button("after-confirm", tr::SCHEDULE_DRAFT)
                                .bg(look.selected)
                                .on_click(cx.listener(|v, _, w, cx| v.send(w, cx))),
                        )
                    }),
            )
    }
}
