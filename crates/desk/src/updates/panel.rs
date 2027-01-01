// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (updates.js and ru.js, MIT, see licenses/herdr-kit-MIT.txt).
use super::*;
use feed::look::Look;
use gpui::{AnyElement, Div, FontWeight, Role, SharedString, div, px};
use refresh::{Change, Channel, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Install,
    Queue,
    Restore,
}

#[derive(Clone)]
enum Press {
    Channel(Channel),
    Run(Action),
    Confirm(Choice, Build),
}

pub(super) struct Panel {
    model: Entity<Model>,
    confirm: Option<(Choice, Build)>,
}

fn row() -> Div {
    div().flex().flex_none().items_center().gap(px(5.))
}

fn stamp(time: u64) -> String {
    let Ok(time) = jiff::Timestamp::from_second(time.try_into().unwrap_or(i64::MAX)) else {
        return String::new();
    };
    time.to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%d.%m.%Y  %H:%M")
        .to_string()
}

impl Panel {
    pub(super) fn new(model: Entity<Model>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&model, |panel: &mut Self, _, ev, cx| {
            if matches!(ev, Happened::Updates) {
                let updates = &panel.model.read(cx).updates;
                if let Some((choice, b)) = &panel.confirm {
                    let current = match choice {
                        Choice::Restore => updates.state.backups.first(),
                        _ => updates.state.offer(),
                    };
                    if current != Some(b) {
                        panel.confirm = None;
                    }
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            model,
            confirm: None,
        }
    }

    fn press(&mut self, what: Press, _window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).updates.busy.is_some() {
            return;
        }
        let previous = self.confirm.take();
        cx.notify();
        let action = match what {
            Press::Confirm(choice, b) => {
                if !previous.is_some_and(|(key, build)| key == choice && build == b) {
                    self.confirm = Some((choice, b));
                    return;
                }
                match choice {
                    Choice::Install => Action::Install(b),
                    Choice::Queue => Action::Queue(b),
                    Choice::Restore => Action::Restore(b),
                }
            }
            Press::Channel(channel) => {
                Action::Preferences(Settings {
                    channel,
                    ..self.model.read(cx).updates.state.settings.clone()
                })
            }
            Press::Run(action) => action,
        };
        self.model
            .update(cx, |model, cx| model.update_build(action, cx));
    }

    fn button(
        &self,
        key: &'static str,
        text: impl Into<SharedString>,
        press: Press,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let text = if matches!(&press,Press::Confirm(choice,b) if self.confirm.as_ref().is_some_and(|(other,build)|other==choice && build==b))
        {
            tr::CONFIRM.get().into()
        } else {
            text.into()
        };
        let primary = key == "install";
        let enabled = self.model.read(cx).updates.busy.is_none();
        let id = SharedString::from(format!("upd-{key}"));
        div()
            .id(id)
            .debug_selector(move || format!("upd-{key}"))
            .role(Role::Button)
            .aria_label(text.clone())
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .h(px(28.))
            .px(px(9.))
            .rounded(px(7.))
            .bg(if primary {
                look.works
            } else if chosen {
                look.selected
            } else {
                look.raised
            })
            .text_color(if primary {
                look.back
            } else if chosen {
                look.works
            } else {
                look.text
            })
            .when(!enabled, |d| d.opacity(0.55))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| {
                        if primary {
                            s.opacity(0.86)
                        } else {
                            s.bg(look.hover)
                        }
                    })
                    .on_click(
                        cx.listener(move |v, _, window, cx| v.press(press.clone(), window, cx)),
                    )
            })
            .child(text)
            .into_any_element()
    }

    fn channels(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let mut choices = row().flex_wrap();
        for (id, label, channel) in [
            ("release", tr::UP_RELEASES, Channel::Release),
            ("off", tr::UP_MANUAL, Channel::Off),
        ] {
            let on = channel == settings.channel;
            let press = Press::Channel(channel);
            choices = choices.child(self.button(id, label.get(), press, on, cx));
        }
        choices
    }

    fn interval(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let mut content = row().flex_wrap().child(tr::UP_EVERY.get());
        for (key, hours) in [("h1", 1), ("h6", 6), ("h12", 12), ("h24", 24)] {
            let next = Settings {
                hours,
                ..settings.clone()
            };
            let text = tr::UP_HOURS.with(&hours.to_string());
            content = content.child(self.button(
                key,
                text,
                Press::Run(Action::Preferences(next)),
                settings.hours == hours,
                cx,
            ));
        }
        content
    }

    fn toggles(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let mut content = row().flex_wrap();
        for (key, label, on) in [
            ("notify", tr::UP_NOTIFY, settings.notify),
            ("prefetch", tr::UP_PREFETCH, settings.prefetch),
        ] {
            let mut next = settings.clone();
            if key == "notify" {
                next.notify = !on;
            } else {
                next.prefetch = !on;
            }
            let text = format!("{} {}", if on { "✓" } else { "○" }, label.get());
            content = content.child(self.button(
                key,
                text,
                Press::Run(Action::Preferences(next)),
                on,
                cx,
            ));
        }
        content
    }

    fn commands(&self, state: &State, cx: &mut Context<Self>) -> Div {
        let mut commands = row().flex_wrap();
        if let Some(b) = state.pending.as_ref() {
            return commands
                .child(self.button(
                    "cancel",
                    tr::UP_CANCEL.get(),
                    Press::Run(Action::Cancel(b.clone())),
                    false,
                    cx,
                ))
                .child(div().truncate().child(short(b)));
        }
        let Some(build) = state.offer() else {
            return commands;
        };
        let act = |choice| Press::Confirm(choice, build.clone());
        commands = commands
            .child(self.button(
                "install",
                tr::UP_INSTALL.get(),
                act(Choice::Install),
                true,
                cx,
            ))
            .child(self.button("queue", tr::UP_IDLE.get(), act(Choice::Queue), true, cx))
            .child(self.button(
                "later",
                tr::UP_LATER.get(),
                Press::Run(Action::Later(build.clone())),
                false,
                cx,
            ))
            .child(self.button(
                "skip",
                tr::UP_SKIP.get(),
                Press::Run(Action::Skip(build.clone())),
                false,
                cx,
            ));
        commands
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let width = (f32::from(window.viewport_size().width) - 24.).clamp(1., 576.);
        let height = (f32::from(window.viewport_size().height) - 32.).clamp(40., 546.);
        let model = self.model.clone();
        let updates = &model.read(cx).updates;
        let state = updates.state.clone();
        let managed = updates.run.is_some();
        let failure = updates.failure.clone();
        let busy = updates.busy;
        let close = feed::button("upd-close".into(), "x", tr::CLOSE.get(), look)
            .debug_selector(|| "upd-close".into())
            .on_click(cx.listener(|v, _, window, cx| over::close(&v.model, window, cx)));
        let head = row()
            .gap(px(10.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(tr::UPDATES.get()),
            )
            .child(
                div()
                    .debug_selector(|| "upd-current".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.muted)
                    .child(state.installed.as_ref().map(short).unwrap_or_default()),
            )
            .child(close);
        let panel = div()
            .flex()
            .flex_col()
            .w(px(width))
            .max_h(px(height))
            .p(px(18.))
            .gap(px(12.))
            .text_color(look.text)
            .text_size(px(13.))
            .child(head);
        if !managed {
            return panel.child(
                div()
                    .text_color(look.muted)
                    .debug_selector(|| "upd-trial".into())
                    .child(reason(failure.as_ref().unwrap_or(&Problem::Installation))),
            );
        }
        let settings = &state.settings;
        let status = match busy {
            Some(Phase::Checking) => tr::UP_CHECKING.get().into(),
            Some(Phase::Fetching) => tr::UP_DOWNLOADING.get().into(),
            Some(Phase::Verifying) => tr::UP_VERIFYING.get().into(),
            Some(Phase::Installing) => tr::UP_INSTALLING.get().into(),
            None => state
                .checked
                .map(|at| format!("{}  {}", tr::UP_CHECKED.get(), stamp(at)))
                .unwrap_or_default(),
        };
        let check = row()
            .child(self.button(
                "check",
                tr::UP_CHECK.get(),
                Press::Run(Action::Check),
                true,
                cx,
            ))
            .child(
                div()
                    .debug_selector(move || {
                        format!(
                            "upd-{}",
                            match busy {
                                Some(Phase::Checking) => "checking",
                                Some(Phase::Fetching) => "downloading",
                                Some(Phase::Verifying) => "verifying",
                                Some(Phase::Installing) => "installing",
                                None => "last",
                            }
                        )
                    })
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.muted)
                    .child(status),
            );
        let mut notes = div()
            .id("update-notes")
            .flex()
            .flex_col()
            .gap(px(7.))
            .min_h(px(76.))
            .flex_1()
            .overflow_y_scroll();
        if let Some(problem) = failure {
            notes = notes.child(
                div()
                    .flex_none()
                    .debug_selector(|| "upd-error".into())
                    .text_color(look.bad)
                    .child(reason(&problem)),
            );
        }
        if let Some(offer) = &state.available {
            let build = &offer.build;
            let info = format!("{}@{}", build.repo, short(build));
            notes = notes
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "upd-offer".into())
                        .text_color(look.works)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(info),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "upd-notes".into())
                        .child(offer.notes.clone()),
                );
        } else if state.checked.is_some() {
            notes = notes.child(
                div()
                    .flex_none()
                    .debug_selector(|| "upd-latest".into())
                    .child(tr::UP_CURRENT.get()),
            );
        }
        for item in &state.history {
            let verb = match item.change {
                Change::Installed => tr::UPDATED,
                Change::Restored => tr::UP_RESTORED,
                Change::Reverted => tr::UP_REVERTED,
            };
            notes = notes.child(
                div()
                    .flex_none()
                    .text_color(look.muted)
                    .debug_selector(|| "upd-history".into())
                    .child(format!(
                        "{} · {} · {}",
                        stamp(item.at),
                        verb.get(),
                        short(&item.build)
                    )),
            );
        }
        let mut content = div()
            .id("update-content")
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .gap(px(12.))
            .overflow_y_scroll()
            .child(self.channels(settings, cx))
            .child(self.interval(settings, cx))
            .child(self.toggles(settings, cx))
            .child(check)
            .child(notes);
        if state.offer().is_some() || state.pending.is_some() {
            content = content.child(self.commands(&state, cx));
        }
        let mut bottom = row().flex_wrap();
        let backup = state.backups.first();
        if let Some(build) = backup {
            let label = format!("{} · {}", tr::UP_RESTORE.get(), short(build));
            bottom = bottom.child(self.button(
                "rollback",
                label,
                Press::Confirm(Choice::Restore, build.clone()),
                true,
                cx,
            ));
        }
        if let Some(build) = state.offer() {
            if state.cached.as_ref() == Some(build) {
                bottom = bottom.child(
                    div()
                        .debug_selector(|| "upd-cached".into())
                        .text_color(look.muted)
                        .child(tr::UP_FETCHED.get()),
                );
            } else {
                bottom = bottom.child(self.button(
                    "fetch",
                    tr::UP_FETCH.get(),
                    Press::Run(Action::Fetch(build.clone())),
                    false,
                    cx,
                ));
            }
        }
        if state.offer().is_some() || backup.is_some() {
            content = content.child(bottom);
        }
        panel.h(px(height)).child(content)
    }
}
