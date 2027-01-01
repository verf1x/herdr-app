//! A local send time or another turn is chosen explicitly. The card belongs to
//! the engine, which remains authoritative when several windows are open.
mod after;
use super::*;
use dispatch::{Destination, Paused, When};
use gpui::{ElementId, Task};
use gpui_base::input::{Input, InputAccessibility, InputState};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Later {
    picker: Option<Picker>,
    tick: Option<(Time, Task<()>)>,
}

struct Picker {
    page: Page,
    to: Destination,
    field: Entity<InputState>,
}

fn stamp(time: Time, pattern: &str) -> String {
    Timestamp::from_millisecond(time as i64)
        .unwrap_or_default()
        .to_zoned_datetime(TimeZone::system())
        .strftime(pattern)
        .to_string()
}

fn parse(words: &str, zone: TimeZone) -> Option<Time> {
    let time = DateTime::strptime("%Y-%m-%d %H:%M", words.trim()).ok()?;
    // Neither occurrence of a repeated hour can be inferred from local input.
    let at = zone.to_ambiguous_timestamp(time).unambiguous().ok()?;
    Time::try_from(at.as_millisecond()).ok()
}

fn label(seconds: u64) -> String {
    let (n, unit) = match seconds {
        0..=60 => (seconds, tr::SECOND_ABBR),
        61..=3599 => (seconds.div_ceil(60), tr::MINUTE_ABBR),
        _ => (seconds.div_ceil(3600), tr::HOUR_ABBR),
    };
    format!("{} {n}{}", tr::IN_TIME.get(), unit.get())
}

impl Composer {
    fn choose_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.later.picker.is_some() {
            self.close_later(window, cx);
            return;
        }
        let model = self.model.read(cx);
        let Some(to) = model.schedule_target() else {
            return;
        };
        let page = model.desk.page.clone();
        self.close_goals(window, cx);
        let initial = stamp(feed::now() + 3_600_000, "%Y-%m-%d %H:%M");
        let field = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            field.set_accessibility(
                InputAccessibility::new(Some(gpui::Role::TextInput))
                    .with_label(Some(tr::SET_SEND_TIME.get().into())),
            );
            field.set_value(initial.clone(), window, cx);
            field.set_selected_range(0..initial.len(), cx);
            field
        });
        cx.subscribe_in(&field, window, |c, field, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && c.later.picker.as_ref().is_some_and(|p| &p.field == field)
            {
                c.confirm_later(None, window, cx);
            }
        })
        .detach();
        field.focus_handle(cx).focus(window, cx);
        self.later.picker = Some(Picker { page, to, field });
        cx.notify();
    }

    pub(super) fn close_later(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.later.picker.take().is_none() {
            return false;
        }
        self.focus(window, cx);
        cx.notify();
        true
    }

    pub(crate) fn in_time_field(&self, window: &Window, cx: &App) -> bool {
        self.later
            .picker
            .as_ref()
            .is_some_and(|p| p.field.focus_handle(cx).is_focused(window))
    }

    fn confirm_later(
        &mut self,
        minutes: Option<Time>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.later.picker.as_ref() else {
            return;
        };
        let at = match minutes {
            Some(m) => Some(feed::now() + m * 60_000),
            None => parse(&p.field.read(cx).value(), TimeZone::system()),
        };
        let Some(at) = at.filter(|at| When::At(*at).deadline(feed::now()).is_some()) else {
            self.model
                .update(cx, |m, cx| m.say(tr::LATER_TOO_LATE.get().into(), cx));
            return;
        };
        if p.page != self.model.read(cx).desk.page || !self.notes(cx).is_empty() {
            self.close_later(window, cx);
            return;
        }
        let (to, draft) = (p.to.clone(), self.draft(cx));
        if self.stage_draft(draft, When::At(at), to, window, cx) {
            self.close_later(window, cx);
        }
    }

    pub(super) fn stage_draft(
        &mut self,
        draft: Draft,
        when: When,
        to: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.delegation_ok(cx) {
            return false;
        }
        self.model
            .update(cx, |model, _| model.desk.keep_draft(Draft::default()));
        if self
            .model
            .update(cx, |m, cx| m.schedule_draft(draft.clone(), when, to, cx))
        {
            self.put(Draft::default(), window, cx);
            true
        } else {
            self.model.update(cx, |m, _| m.desk.keep_draft(draft));
            false
        }
    }

    pub(super) fn undo_send(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.field.focus_handle(cx).is_focused(window) || !self.draft(cx).is_empty() {
            return false;
        }
        let Some(draft) = self
            .model
            .read(cx)
            .here()
            .and_then(|o| o.head.later.as_ref())
            .filter(|p| p.undo)
            .map(|p| p.message.clone())
        else {
            return false;
        };
        self.model.update(cx, |m, cx| m.unqueue(&draft, true, cx));
        true
    }

    pub(super) fn later_button(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        model.schedule_target()?;
        if model.here().is_some_and(|open| open.head.has_schedule())
            || !self.notes(cx).is_empty()
            || !dispatch::ordinary(self.field.read(cx).value().as_ref(), &self.files)
        {
            return None;
        }
        Some(
            button("send-later".into(), "clock", tr::SEND_LATER.get(), look)
                .debug_selector(|| "send-later".into())
                .size(px(28.))
                .on_click(cx.listener(|c, _, window, cx| c.choose_later(window, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn later_picker(
        &mut self,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.later.picker.as_ref()?;
        let model = self.model.read(cx);
        if p.page != model.desk.page
            || model.schedule_target().as_ref() != Some(&p.to)
            || model.here().is_some_and(|o| o.head.has_schedule())
            || !self.notes(cx).is_empty()
        {
            self.later.picker = None;
            return None;
        }
        let quick = [("later-5", 5), ("later-30", 30), ("later-hour", 60)]
            .into_iter()
            .map(|(id, minutes)| {
                let caption = label(minutes * 60);
                pill(id, &caption, look)
                    .debug_selector(|| id.into())
                    .child(caption)
                    .on_click(cx.listener(move |c, _, window, cx| {
                        c.confirm_later(Some(minutes), window, cx)
                    }))
            });
        let name = format!("{} · {}", tr::SET_SEND_TIME.get(), stamp(feed::now(), "%Z"));
        Some(
            div()
                .id("later-picker")
                .debug_selector(|| "later-picker".into())
                .flex()
                .flex_col()
                .p(px(8.))
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .child(div().text_color(look.muted).child(name))
                        .child(div().flex_1())
                        .children(quick)
                        .when(model.can_wait_for_turn(&p.to), |d| {
                            d.child(
                                pill("later-after", tr::AFTER_CHOOSE.get(), look)
                                    .child(tr::AFTER_CHOOSE.get())
                                    .on_click(cx.listener(|c, _, w, cx| c.choose_after(w, cx))),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(6.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(look.hover)
                                .debug_selector(|| "later-time".into())
                                .child(Input::new(&p.field)),
                        )
                        .child(
                            pill("later-confirm", tr::SCHEDULE_DRAFT.get(), look)
                                .debug_selector(|| "later-confirm".into())
                                .bg(look.selected)
                                .child(tr::SCHEDULE_DRAFT.get())
                                .on_click(cx.listener(|c, _, window, cx| {
                                    c.confirm_later(None, window, cx)
                                })),
                        )
                        .child(
                            button("later-cancel".into(), "x", tr::CANCEL.get(), look)
                                .debug_selector(|| "later-cancel".into())
                                .on_click(cx.listener(|c, _, window, cx| {
                                    c.close_later(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn tick_later(&mut self, at: Option<Time>, cx: &mut Context<Self>) {
        let Some(at) = at.filter(|at| *at > feed::now()) else {
            self.later.tick = None;
            return;
        };
        if self.later.tick.as_ref().is_some_and(|(due, _)| *due == at) {
            return;
        }
        let left = at.saturating_sub(feed::now());
        let tick = if left > 60_000 { 60_000 } else { 1_000 };
        let wait = Duration::from_millis(left.saturating_sub(1) % tick + 1);
        let task = cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(wait).await;
            let _ = composer.update(cx, |c, cx| {
                c.later.tick = None;
                cx.notify();
            });
        });
        self.later.tick = Some((at, task));
    }

    pub(super) fn later_card(&mut self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self
            .model
            .read(cx)
            .here()
            .and_then(|o| o.head.later.as_ref())
            .filter(|p| p.paused.is_none() && p.after.is_none())
            .map(|p| p.at);
        self.tick_later(at, cx);
        let draft = self.model.read(cx).here()?.head.later.as_ref()?;
        let chat = self.model.read(cx).desk.open()?.chat.clone();
        let left = draft.at.saturating_sub(feed::now());
        let status = if let Some(after) = &draft.after {
            after::status(self.model.read(cx), after, draft.paused)
        } else {
            match draft.paused {
                Some(Paused::Changed) => tr::LATER_CHANGED.get().into(),
                Some(Paused::Unavailable) => tr::LATER_UNAVAILABLE.get().into(),
                Some(Paused::Interrupted) => tr::LATER_INTERRUPTED.get().into(),
                Some(Paused::Missed) => tr::LATER_MISSED.get().into(),
                None if left == 0
                    && !draft.message.files.is_empty()
                    && self.model.read(cx).here().is_some_and(|o| {
                        o.head.status == Status::Working || !o.head.queue.is_empty()
                    }) =>
                {
                    tr::LATER_AFTER_TURN.get().into()
                }
                None if left == 0 && !draft.message.files.is_empty() => {
                    crate::tray::slot_wait(&self.model.read(cx).work)
                        .unwrap_or(tr::LATER_CHECKING)
                        .get()
                        .into()
                }
                None if left == 0 => tr::LATER_CHECKING.get().into(),
                None if draft.undo => label(left.div_ceil(1000)),
                None => format!(
                    "{} · {}",
                    stamp(draft.at, "%Y-%m-%d %H:%M %Z"),
                    label(left.div_ceil(1000))
                ),
            }
        };
        let words = if draft.message.text.is_empty() {
            format!("{} · {}", tr::FILES_LOWER.get(), draft.message.files.len())
        } else {
            acts::line(&draft.message.text, 180)
        };
        let id = draft.message.id.clone();
        let take = draft.message.clone();
        let active = draft.after.is_none()
            && draft.paused != Some(Paused::Changed)
            && (left != 0 || draft.paused.is_some());
        let dependency = draft.after.is_some();
        let paused = draft.paused.is_some();
        Some(
            div()
                .id(ElementId::Name(format!("later-{id}").into()))
                .role(gpui::Role::ListItem)
                .aria_label(format!("{status} · {words}"))
                .debug_selector(|| "scheduled-draft".into())
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(5.))
                .tooltip(feed::says(status.clone()))
                .child(icon(
                    if dependency {
                        "message-square"
                    } else {
                        "clock"
                    },
                    13.,
                    look.dim,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(words))
                        .child(
                            div()
                                .truncate()
                                .text_color(if paused { look.bad } else { look.muted })
                                .text_size(px(SMALL))
                                .child(status),
                        ),
                )
                .when(active, |line| {
                    line.child(
                        button(
                            ElementId::Name(format!("early-{id}").into()),
                            "arrow-up",
                            tr::SEND_NOW.get(),
                            look,
                        )
                        .debug_selector(|| "later-send-now".into())
                        .on_click(cx.listener(move |c, _, _, cx| {
                            c.model.update(cx, |m, cx| m.early(&chat, &id, cx))
                        })),
                    )
                })
                .child(
                    button(
                        ElementId::Name(format!("take-{}", take.id).into()),
                        "undo-2",
                        tr::TAKE_BACK_DRAFT.get(),
                        look,
                    )
                    .debug_selector(|| "later-return".into())
                    .on_click(cx.listener(move |c, _, _, cx| {
                        c.model.update(cx, |m, cx| m.unqueue(&take, true, cx))
                    })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_unambiguous_local_minute_becomes_a_deadline() {
        let zone = TimeZone::get("America/New_York").unwrap();
        assert_eq!(parse("2026-03-08 02:15", zone.clone()), None);
        assert_eq!(parse("2026-11-01 01:15", zone), None);
        assert_eq!(parse("2026-02-29 12:00", TimeZone::UTC), None);
        assert_eq!(
            parse("2026-03-08 02:15", TimeZone::UTC),
            Some(1_772_936_100_000)
        );
    }
}
