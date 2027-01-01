//! Overrides live in the private window profile. Opening a repository does
//! not load or execute instructions from its files.
use super::*;
use crate::{Desk, over};
use gpui::{App, FontWeight, Role};

pub(super) fn open(model: &Entity<Model>, project: String, window: &mut Window, cx: &mut App) {
    if model.read(cx).desk.preference_project() != Some(&project) {
        return;
    }
    over::open(
        model,
        "project-settings",
        over::Place::Center,
        window,
        cx,
        |_, cx| {
            cx.observe(model, |_, _, cx| cx.notify()).detach();
            Project {
                model: model.clone(),
                project,
                controls: Default::default(),
            }
        },
    )
}

#[derive(Clone, Copy)]
enum Setting {
    Send,
    Diffs,
    Preview,
}

impl Model {
    fn project_option(
        &mut self,
        project: &str,
        option: Setting,
        value: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if self.desk.preference_project() != Some(project) {
            return;
        }
        let mut settings = self.desk.preferences();
        match option {
            Setting::Send => settings.modified = value,
            Setting::Diffs => settings.row = value,
            Setting::Preview => settings.preview = value,
        }
        let projects = &mut self.desk.kept.per_project;
        if settings == Default::default() {
            projects.remove(project);
        } else {
            projects.insert(project.to_owned(), settings);
        }
        if matches!(option, Setting::Diffs) {
            self.change_panel(|_| {}, cx);
        } else {
            self.save(cx);
            cx.notify();
        }
    }

    /// The toolbar changes the same layer that supplied its current value.
    pub(crate) fn flip_all_diffs(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = self.desk.preferences().row
            && let Some(project) = self.desk.preference_project().map(str::to_owned)
        {
            self.project_option(&project, Setting::Diffs, Some(!value), cx)
        } else {
            self.change_panel(|p| p.row ^= true, cx)
        }
    }

    pub(crate) fn show_markdown(&mut self, preview: bool, cx: &mut Context<Self>) {
        if self.desk.preferences().preview.is_some()
            && let Some(project) = self.desk.preference_project().map(str::to_owned)
        {
            self.project_option(&project, Setting::Preview, Some(preview), cx)
        } else {
            self.fit_panel(|p| p.source = !preview, cx)
        }
    }
}

struct Project {
    model: Entity<Model>,
    project: String,
    controls: over::Controls,
}

impl Project {
    fn option(&self, option: Setting, desk: &Desk, cx: &Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let settings = desk.preferences();
        let panel = &desk.kept.panel;
        let (key, title, base, current) = match option {
            Setting::Send => (
                "send",
                tr::SEND_KEY,
                desk.kept.send_with_modifier,
                settings.modified,
            ),
            Setting::Diffs => ("diffs", tr::SHOW_ALL_DIFFS, panel.row, settings.row),
            Setting::Preview => (
                "preview",
                tr::MARKDOWN_PREVIEW,
                !panel.source,
                settings.preview,
            ),
        };
        let title = title.get();
        let label = |value| match option {
            Setting::Send => crate::keys::send_choice(value),
            _ if value => tr::YES.get().to_owned(),
            _ => tr::NO.get().to_owned(),
        };
        let choices = [("default", None), ("no", Some(false)), ("yes", Some(true))];
        let buttons = choices.into_iter().map(|(suffix, value)| {
            let id = format!("project-{key}-{suffix}");
            let words =
                value.map_or_else(|| format!("{} · {}", tr::DEFAULT.get(), label(base)), label);
            let on = value == current;
            self.controls
                .item(SharedString::from(id.clone()), look, cx)
                .role(Role::RadioButton)
                .aria_label(format!("{title} · {words}"))
                .aria_toggled(on.into())
                .debug_selector(|| id)
                .cursor_pointer()
                .px(px(9.))
                .py(px(6.))
                .rounded(px(7.))
                .min_w_0()
                .bg(if on { look.selected } else { look.raised })
                .when(!on, |d| d.hover(move |s| s.bg(look.hover)))
                .child(div().truncate().child(words))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.model
                        .update(cx, |m, cx| m.project_option(&v.project, option, value, cx))
                }))
        });
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.))
            .child(title)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(5.))
                    .children(buttons),
            )
            .into_any_element()
    }
}

impl Render for Project {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let model = self.model.read(cx);
        let same = model.desk.preference_project() == Some(&self.project);
        let title = tr::PROJECT_SETTINGS.get().trim_end_matches('…');
        let header = div()
            .flex()
            .flex_none()
            .gap(px(8.))
            .items_center()
            .child(
                button("project-back".into(), "arrow-left", tr::BACK.get(), look)
                    .tab_index(0)
                    .debug_selector(|| "project-back".into())
                    .on_click(cx.listener(|v, _, window, cx| open_settings(&v.model, window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(title),
            )
            .child(
                button("project-close".into(), "x", tr::CLOSE.get(), look)
                    .tab_index(0)
                    .on_click(cx.listener(|v, _, window, cx| over::close(&v.model, window, cx))),
            );
        let body = div()
            .id("project-options")
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .child(
                div()
                    .flex_none()
                    .text_color(look.dim)
                    .child(self.project.clone()),
            )
            .when(!same, |d| {
                d.child(
                    div()
                        .text_color(look.bad)
                        .child(tr::SETTINGS_PROJECT_CHANGED.get()),
                )
            })
            .when(same, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(look.dim)
                        .child(tr::SETTINGS_PROJECT_SCOPE.get()),
                )
                .children(
                    [Setting::Send, Setting::Diffs, Setting::Preview]
                        .into_iter()
                        .map(|s| self.option(s, &model.desk, cx)),
                )
                .when(
                    crate::worktrees::actions::available(model, &self.project),
                    |d| {
                        d.child(
                            self.controls
                                .item("project-actions", look, cx)
                                .debug_selector(|| "settings-project-actions".into())
                                .role(Role::Button)
                                .aria_label(tr::PROJECT_ACTIONS.get())
                                .flex()
                                .items_center()
                                .flex_none()
                                .py(px(6.))
                                .cursor_pointer()
                                .rounded(px(7.))
                                .hover(move |s| s.bg(look.hover))
                                .child(div().flex_1().child(tr::PROJECT_ACTIONS.get()))
                                .child(icon("chevron-right", 12., look.dim))
                                .on_click(cx.listener(|v, _, window, cx| {
                                    if v.model.read(cx).desk.preference_project()
                                        == Some(&v.project)
                                    {
                                        crate::worktrees::actions::open(
                                            v.model.clone(),
                                            v.project.clone(),
                                            window,
                                            cx,
                                        )
                                    }
                                })),
                        )
                    },
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(15.))
            .text_size(px(SMALL))
            .w(px((f32::from(room.width) - 18.).clamp(1., 420.)))
            .max_h(px((f32::from(room.height) - 18.).max(1.)))
            .child(header)
            .child(body)
    }
}
