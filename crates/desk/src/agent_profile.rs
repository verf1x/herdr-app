//! Per-agent launch settings live in the local Native home. The engine is
//! asked to refresh its inventory, never handed a command through the wire.
use crate::{Model, over};
use client::agent_profile::{Issue, Profile};
use feed::{
    lang::book as tr,
    look::{Look, SMALL, mono},
};
use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, FontWeight, SharedString, WeakEntity, Window,
    div, prelude::*, px,
};
use gpui_base::input::{Input, InputState, Textarea, TextareaState};
use std::path::PathBuf;
use talk::wire::Request;

pub(crate) fn open(model: Entity<Model>, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let state = model.read(cx);
        let Some(home) = state.home_folder().map(PathBuf::from) else {
            return;
        };
        let agents = state
            .desk
            .agents
            .iter()
            .map(|a| (a.agent.clone(), a.name.clone()))
            .collect::<Vec<_>>();
        if agents.is_empty() {
            return;
        }
        let current = state
            .desk
            .agent_here()
            .and_then(|a| agents.iter().position(|(id, _)| id == &a.agent));
        over::open(
            &model,
            "agent-profile",
            over::Place::Center,
            window,
            cx,
            |window, cx| {
                let command = crate::words::search_field(&model, tr::AGENT_DETECTED, window, cx);
                let fields = std::array::from_fn(|_| {
                    cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4))
                });
                let mut editor = Editor {
                    model: model.downgrade(),
                    home,
                    agents,
                    controls: Default::default(),
                    selected: current,
                    command,
                    fields,
                    original: None,
                    problem: None,
                    busy: false,
                };
                if let Some(n) = current {
                    editor.select(n, window, cx);
                }
                editor
            },
        );
    });
}

struct Editor {
    model: WeakEntity<Model>,
    home: PathBuf,
    agents: Vec<(String, String)>,
    controls: over::Controls,
    selected: Option<usize>,
    command: Entity<InputState>,
    fields: [Entity<TextareaState>; 3],
    original: Option<Profile>,
    problem: Option<tr::Text>,
    busy: bool,
}

#[derive(Clone, Copy)]
enum Pick {
    Cancel,
    Other,
    Select(usize),
    Reset,
    Save,
}

fn reason(issue: Issue) -> tr::Text {
    match issue {
        Issue::Changed => tr::AGENT_SETUP_CHANGED,
        Issue::File => tr::AGENT_SETUP_FILE,
        Issue::Command => tr::AGENT_BAD_EXECUTABLE,
        Issue::Arguments => tr::AGENT_BAD_ARGUMENTS,
        Issue::Variables => tr::AGENT_BAD_VARIABLES,
        Issue::Models => tr::AGENT_BAD_MODELS,
    }
}

impl Editor {
    fn select(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(n);
        self.original = None;
        self.busy = true;
        self.problem = None;
        let home = self.home.clone();
        let id = self.agents[n].0.clone();
        let load = cx
            .background_executor()
            .spawn(async move { Profile::load(&home, &id) });
        cx.spawn_in(window, async move |editor, cx| {
            let result = load.await;
            let _ = editor.update_in(cx, |v, window, cx| {
                v.busy = false;
                match result {
                    Ok(original) => {
                        v.fill(&original, window, cx);
                        v.original = Some(original);
                    }
                    Err(error) => v.problem = Some(reason(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fill(&self, value: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        self.command
            .update(cx, |f, cx| f.set_value(value.command.clone(), window, cx));
        let variables = value
            .variables
            .iter()
            .map(|(to, from)| {
                if to == from {
                    to.clone()
                } else {
                    format!("{to} {from}")
                }
            })
            .collect::<Vec<_>>();
        let lines = [&value.arguments, &variables, &value.models];
        for (field, lines) in self.fields.iter().zip(lines) {
            field.update(cx, |f, cx| f.set_value(lines.join("\n"), window, cx));
        }
        self.controls.scroll.set_offset(Default::default());
        self.command.focus_handle(cx).focus(window, cx);
    }

    fn draft(&self, cx: &App) -> Result<Profile, Issue> {
        Profile::from_fields(
            &self.command.read(cx).value(),
            &self.fields[0].read(cx).value(),
            &self.fields[1].read(cx).value(),
            &self.fields[2].read(cx).value(),
        )
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(n), Some(original)) = (self.selected, self.original.clone()) else {
            return;
        };
        let value = match self.draft(cx) {
            Ok(value) => value,
            Err(error) => {
                self.problem = Some(reason(error));
                return;
            }
        };
        let agent = self.agents[n].0.clone();
        let home = self.home.clone();
        let model = self.model.clone();
        self.busy = true;
        let save = cx
            .background_executor()
            .spawn(async move { value.save(&home, &agent, &original) });
        cx.spawn_in(window, async move |editor, cx| {
            let result = save.await;
            if result.is_ok() {
                let _ = model.update(cx, |m, _| m.ask(Request::Agents));
            }
            let _ = editor.update_in(cx, |v, window, cx| {
                v.busy = false;
                if let Err(error) = result {
                    v.problem = Some(reason(error));
                    cx.notify();
                } else if let Some(model) = v.model.upgrade() {
                    over::close(&model, window, cx);
                }
            });
        })
        .detach();
    }

    fn pick(&mut self, choice: Pick, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.problem = None;
        match choice {
            Pick::Cancel => {
                if let Some(model) = self.model.upgrade() {
                    over::close(&model, window, cx)
                }
            }
            Pick::Select(n) => self.select(n, window, cx),
            Pick::Reset => self.fill(&Profile::default(), window, cx),
            Pick::Save => self.save(window, cx),
            Pick::Other => {
                if self
                    .original
                    .as_ref()
                    .is_some_and(|p| self.draft(cx).as_ref() != Ok(p))
                {
                    self.problem = Some(tr::AGENT_SETUP_UNSAVED);
                } else {
                    self.selected = None;
                    self.controls.scroll.set_offset(Default::default());
                }
            }
        }
        cx.notify();
    }

    fn button(&self, id: &str, label: &str, pick: Pick, cx: &Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let save = matches!(pick, Pick::Save);
        let id = format!("profile-{id}");
        self.controls
            .item(SharedString::from(id.clone()), look, cx)
            .debug_selector(|| id)
            .role(gpui::Role::Button)
            .aria_label(label.to_owned())
            .rounded(px(7.))
            .px(px(11.))
            .py(px(7.))
            .min_w_0()
            .cursor_pointer()
            .bg(if save { look.text } else { look.raised })
            .text_color(if save { look.back } else { look.text })
            .hover(move |s| {
                if save {
                    s.opacity(0.85)
                } else {
                    s.bg(look.hover)
                }
            })
            .on_click(cx.listener(move |v, _, window, cx| v.pick(pick, window, cx)))
            .child(div().truncate().child(label.to_owned()))
            .into_any_element()
    }

    fn form(&self, window: &Window, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let field = |id: &'static str, focused: bool| {
            div()
                .debug_selector(|| id.into())
                .w_full()
                .rounded(px(7.))
                .border_1()
                .border_color(if focused { look.focus } else { look.border })
                .bg(look.back)
                .px(px(10.))
                .py(px(7.))
                .font_family(mono())
        };
        let title = |label: tr::Text| {
            div()
                .pt(px(6.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.get())
        };
        let help = |label: tr::Text| {
            div()
                .whitespace_normal()
                .text_color(look.muted)
                .child(label.get())
        };
        let mut fields = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(help(tr::AGENT_SETUP_HINT))
            .child(title(tr::AGENT_EXECUTABLE))
            .child(
                field(
                    "profile-command",
                    self.command.focus_handle(cx).is_focused(window),
                )
                .child(Input::new(&self.command)),
            );
        for (control, (id, label, hint)) in self.fields.iter().zip([
            (
                "profile-args",
                tr::AGENT_ARGUMENTS,
                Some(tr::AGENT_ARGUMENT_HINT),
            ),
            (
                "profile-env",
                tr::AGENT_VARIABLES,
                Some(tr::AGENT_VARIABLE_HINT),
            ),
            ("profile-models", tr::AGENT_MODELS, None),
        ]) {
            fields = fields
                .child(title(label))
                .when_some(hint, |d, t| d.child(help(t)))
                .child(
                    field(id, control.focus_handle(cx).is_focused(window))
                        .child(Textarea::new(control)),
                );
        }
        fields
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let row = || div().flex().items_center().flex_none().gap(px(8.));
        let name = self.selected.map_or_else(
            || tr::AGENT_SETUP.get().trim_end_matches('…'),
            |n| self.agents[n].1.as_str(),
        );
        let header = row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(name.to_owned()),
            )
            .when(self.selected.is_some() && !self.busy, |d| {
                d.child(self.button("other", tr::AGENT_OTHER.get(), Pick::Other, cx))
            });
        let body = if self.busy {
            div().child(tr::LOADING.get())
        } else if self.selected.is_none() {
            div().flex().flex_col().gap(px(6.)).children(
                self.agents
                    .iter()
                    .enumerate()
                    .map(|(n, (id, name))| self.button(id, name, Pick::Select(n), cx)),
            )
        } else if self.original.is_some() {
            self.form(window, cx)
        } else {
            div()
        };
        let editing = self.original.is_some() && self.selected.is_some();
        let foot = row()
            .when(editing, |d| {
                d.child(self.button("reset", tr::RESET.get(), Pick::Reset, cx))
            })
            .child(div().flex_1())
            .child(self.button("cancel", tr::CANCEL.get(), Pick::Cancel, cx))
            .when(editing, |d| {
                d.child(self.button("save", tr::SAVE.get(), Pick::Save, cx))
            });
        div()
            .flex()
            .flex_col()
            .p(px(16.))
            .gap(px(10.))
            .text_size(px(SMALL))
            .w(px((f32::from(room.width) - 24.).clamp(1., 570.)))
            .max_h(px((f32::from(room.height) - 24.).max(1.)))
            .child(header)
            .child(
                div()
                    .id("profile-form")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.controls.scroll)
                    .child(body),
            )
            .when_some(self.problem, |d, message| {
                d.child(
                    div()
                        .debug_selector(|| "profile-error".into())
                        .text_color(look.bad)
                        .whitespace_normal()
                        .child(message.get()),
                )
            })
            .when(!self.busy, |d| d.child(foot))
    }
}
