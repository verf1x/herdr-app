//! Window preferences and the separate live preview of sidebar layouts.

mod editor;
mod project;
mod search;
mod tools;

use crate::model::Model;
use crate::shape::{LARGEST, SMALLEST, Setting, Shape, ready, settings};
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use feed::{Tip, button};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, SharedString, Window, div, px};

const WIDTH: f32 = 336.;
/// Percents, for one press.
const STEP: u32 = 5;

pub(crate) fn open_settings(model: &Entity<Model>, window: &mut Window, cx: &mut gpui::App) {
    crate::over::open(
        model,
        "app-settings",
        crate::over::Place::Center,
        window,
        cx,
        |window, cx| {
            let mut settings = Tune::new(model.clone(), cx);
            settings.app = true;
            settings.search = Some(search::field(model, window, cx));
            settings
        },
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    List,
    Fonts,
    Language,
}

pub struct Tune {
    section: Section,
    model: Entity<Model>,
    controls: crate::over::Controls,
    app: bool,
    search: Option<Entity<gpui_base::input::InputState>>,
    /// All settings are shown, not the first two alone.
    all: bool,
}

impl Tune {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Self {
            model,
            controls: Default::default(),
            section: Section::List,
            all: false,
            app: false,
            search: None,
        }
    }

    fn change(&self, change: impl FnOnce(&mut Shape), cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.change_list(|desk| change(&mut desk.kept.list.shape), cx)
        });
    }

    fn looks(&self, shape: &Shape, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let all = ready();
        let now = all.iter().find(|r| r.is(shape));
        let own = now.is_none();
        let about = now.map_or(tr::CUSTOM_LAYOUT_HINT.get(), |r| r.about);
        let now = now.map(|r| r.id);
        let pill = |id: &'static str, words: &str, on: bool| {
            let pill = if id == "own" {
                div().id(id)
            } else {
                self.controls.item(id, look, cx)
            };
            pill.debug_selector(|| format!("look-{id}"))
                .role(gpui::Role::RadioButton)
                .aria_label(words.to_owned())
                .aria_toggled(on.into())
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(if on { look.focus } else { look.border })
                .text_color(if on { look.text } else { look.muted })
                .when(on, |d| d.bg(look.selected))
                .child(words.to_owned())
        };
        let looks = all.iter().enumerate().map(|(n, r)| {
            let tip = SharedString::from(r.about);
            pill(r.id, r.name, now == Some(r.id))
                .cursor_pointer()
                .hover(|s| s.text_color(look.text))
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
                .on_click(cx.listener(move |tune, _, _, cx| {
                    tune.change(|shape| *shape = ready()[n].of(*shape), cx);
                }))
        });
        let looks: Vec<_> = looks.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .children(looks)
                    .children(own.then(|| pill("own", tr::YOUR_OWN.get(), true))),
            )
            .child(div().text_color(look.dim).child(about))
            .into_any_element()
    }

    fn setting(
        &self,
        setting: &Setting,
        part: usize,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = setting.id;
        let choices = setting.choices.iter().enumerate().map(|(n, words)| {
            let on = setting.at == Some(n);
            self.controls
                .item(gpui::ElementId::Name(format!("{id}-{n}").into()), look, cx)
                .debug_selector(|| format!("{id}-{n}"))
                .role(gpui::Role::RadioButton)
                .aria_label(format!("{}: {words}", setting.name))
                .aria_toggled(on.into())
                .when_some(setting.about, |d, hint| d.aria_description(hint))
                .flex()
                .flex_auto()
                .items_center()
                .justify_center()
                .h(px(22.))
                .px(px(4.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if on { look.text } else { look.dim })
                .hover(|s| s.text_color(look.text))
                .child(words.to_string())
                .on_click(cx.listener(move |tune, _, _, cx| {
                    tune.change(
                        |shape| {
                            let all = settings(&shape.sound());
                            if let Some(setting) = all[part].iter().find(|s| s.id == id) {
                                (setting.set)(shape, n);
                            }
                        },
                        cx,
                    );
                }))
        });
        let choices: Vec<_> = choices.collect();
        let about = setting.about;
        div()
            .flex()
            .items_center()
            .h(px(30.))
            .child(
                div()
                    .id(gpui::ElementId::Name(format!("of-{id}").into()))
                    .w(px(82.))
                    .flex_none()
                    .text_color(look.muted)
                    .child(setting.name)
                    .when_some(about, |d, about| {
                        d.tooltip(move |_, cx| cx.new(|_| Tip(about.into())).into())
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .p(px(2.))
                    .gap(px(1.))
                    .rounded(px(8.))
                    .bg(look.hover)
                    .children(choices)
                    .map(|d| crate::pill::track(d, id, setting.at, look.selected)),
            )
            .into_any_element()
    }

    fn send_key(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let current = self.model.read(cx).desk.kept.send_with_modifier;
        let choices = [("send-enter", false), ("send-modified", true)];
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .py(px(4.))
            .child(div().min_w_0().flex_1().child(tr::SEND_KEY.get()));
        crate::pill::track(
            row,
            "send-key-track",
            Some(1 + usize::from(current)),
            look.selected,
        )
        .children(choices.into_iter().map(|(id, modified)| {
            let key = crate::keys::send_choice(modified);
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(gpui::Role::RadioButton)
                .aria_label(tr::SEND_WITH_KEY.with(&key))
                .aria_toggled((current == modified).into())
                .cursor_pointer()
                .rounded(px(6.))
                .px(px(8.))
                .py(px(5.))
                .child(key)
                .on_click(cx.listener(move |tune, _, _, cx| {
                    tune.model.update(cx, |m, cx| {
                        m.desk.kept.send_with_modifier = modified;
                        m.save(cx);
                        cx.notify();
                    });
                }))
        }))
        .into_any_element()
    }

    fn preferences(
        &self,
        window: &Window,
        look: Look,
        filter: &search::Filter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let send_key = self.send_key(look, cx);
        let zoom = window.content_zoom();
        let control = |id: &'static str, step: i32, label: String| {
            let tip = match step {
                -1 => tr::ZOOM_OUT.get(),
                1 => tr::ZOOM_IN.get(),
                _ => tr::ACTUAL_SIZE.get(),
            };
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(gpui::Role::Button)
                .aria_label(tip)
                .when(step == 0, |d| d.aria_value(label.clone()))
                .tooltip(feed::says(tip.into()))
                .flex()
                .items_center()
                .justify_center()
                .h(px(28.))
                .min_w(px(28.))
                .px(px(6.))
                .rounded(px(7.))
                .bg(look.hover)
                .hover(|s| s.bg(look.selected))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |_, _, window, cx| {
                    window.dispatch_action(Box::new(crate::shell::Zoom(step)), cx);
                    cx.notify();
                }))
        };
        let row = |id: &'static str, title: &'static str| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .flex()
                .flex_none()
                .h(px(32.))
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .rounded(px(7.))
                .hover(|s| s.bg(look.hover))
                .child(div().flex_1().child(title))
        };
        let check = |(id, title, on): (&'static str, &'static str, bool)| {
            row(id, title)
                .role(gpui::Role::CheckBox)
                .aria_label(title)
                .aria_toggled(on.into())
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .items_center()
                        .size(px(17.))
                        .border_1()
                        .border_color(if on { look.focus } else { look.dim })
                        .rounded(px(5.))
                        .when(on, |d| {
                            d.bg(look.selected).child(icon("check", 13., look.text))
                        }),
                )
                .on_click(cx.listener(move |tune, _, _, cx| {
                    tune.model.update(cx, |m, cx| match id {
                        "settings-interface" => {
                            if let Some(on) = m.classic_interface {
                                m.set_classic_interface(!on);
                                cx.emit(crate::Happened::ClassicInterface(!on));
                                cx.notify();
                            }
                        }
                        "settings-undo-send" => {
                            m.desk.kept.undo_send = !m.desk.kept.undo_send;
                            m.save(cx);
                            cx.notify();
                        }
                        "settings-notifications" => {
                            m.desk.kept.system_notifications = Some(!m.system_notifications());
                            m.save(cx);
                            cx.notify();
                        }
                        "settings-badge" => {
                            m.desk.kept.dock_badge = Some(m.desk.kept.dock_badge == Some(false));
                            m.save(cx);
                            cx.notify();
                        }
                        "settings-tree" => m.change_panel(|p| p.tree = !p.tree, cx),
                        "settings-long-answers" => m.toggle_long_answers(cx),
                        "settings-panel-files" => m.toggle_panel_files(cx),
                        "settings-viewer-commands" => m.toggle_viewer_commands(cx),
                        "settings-web-preview" => m.toggle_web_preview(cx),
                        "settings-terminal-resume" => m.toggle_terminal_resume(cx),
                        "settings-math" => m.toggle_math(cx),
                        "settings-markdown-drafts" => {
                            m.desk.kept.markdown_drafts = !m.desk.kept.markdown_drafts;
                            m.save(cx);
                            cx.notify();
                        }
                        "settings-all" => m.change_panel(|p| p.row = !p.row, cx),
                        _ => m.fit_panel(|p| p.source = !p.source, cx),
                    })
                }))
        };
        let desk = &self.model.read(cx).desk;
        let services = tools::folder(desk)
            .filter(|_| {
                filter.matches(
                    &[
                        tr::AGENT_TOOLS,
                        tr::COMMAND,
                        tr::SKILL,
                        tr::AGENT_TOOLS_KEYWORD,
                    ],
                    &[],
                )
            })
            .map(str::to_owned);
        let project = desk
            .preference_project()
            .filter(|path| filter.matches(&[tr::PROJECT_SETTINGS, tr::PROJECT_ACTIONS], &[path]))
            .map(str::to_owned);
        let panel = &desk.kept.panel;
        let switches = [
            ("settings-tree", tr::CHANGED_FILES_AS_TREE, panel.tree),
            ("settings-all", tr::SHOW_ALL_DIFFS, panel.row),
            ("settings-preview", tr::MARKDOWN_PREVIEW, !panel.source),
        ]
        .into_iter()
        .filter(|(_, name, _)| filter.has(&[tr::FILES_AND_CHANGES, *name]))
        .map(|(id, name, on)| (id, name.get(), on))
        .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .when_some(project, |d, path| {
                let name = crate::words::name(&path).to_owned();
                d.child(
                    row("settings-project", tr::PROJECT_SETTINGS.get())
                        .role(gpui::Role::Button)
                        .aria_label(tr::PROJECT_SETTINGS.get())
                        .aria_description(path.clone())
                        .child(
                            div()
                                .max_w(px(125.))
                                .truncate()
                                .text_color(look.dim)
                                .child(name),
                        )
                        .child(icon("chevron-right", 12., look.dim))
                        .tooltip(feed::says(path.clone()))
                        .on_click(cx.listener(move |tune, _, window, cx| {
                            project::open(&tune.model, path.clone(), window, cx)
                        })),
                )
            })
            .when(filter.matches(&[tr::REMOTE_CHATS], &["SSH"]), |d| {
                d.child(
                    row("settings-remote-chats", tr::REMOTE_CHATS.get())
                        .role(gpui::Role::Button)
                        .aria_label(tr::REMOTE_CHATS.get())
                        .child(icon("chevron-right", 12., look.dim))
                        .on_click(cx.listener(|tune, _, w, cx| {
                            crate::remote::chats::open(&tune.model, w, cx)
                        })),
                )
            })
            .when_some(services, |d, folder| {
                d.child(
                    row("settings-tools", tr::AGENT_TOOLS.get())
                        .role(gpui::Role::Button)
                        .aria_label(tr::AGENT_TOOLS.get())
                        .aria_description(folder.clone())
                        .child(icon("chevron-right", 12., look.dim))
                        .on_click(cx.listener(move |tune, _, window, cx| {
                            tools::open(&tune.model, folder.clone(), window, cx)
                        })),
                )
            })
            .when(
                filter.has(&[tr::WINDOW_ZOOM, tr::ZOOM_IN, tr::ZOOM_OUT, tr::ACTUAL_SIZE]),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(36.))
                            .gap(px(5.))
                            .child(div().flex_1().child(tr::WINDOW_ZOOM.get()))
                            .child(control("settings-smaller", -1, "−".into()))
                            .child(control("settings-reset", 0, format!("{:.0}%", zoom * 100.)))
                            .child(control("settings-larger", 1, "+".into())),
                    )
                },
            )
            .when_some(
                self.model.read(cx).classic_interface.filter(|_| {
                    filter.matches(&[tr::CLASSIC_INTERFACE_AFTER_RESTART], &["Kit", "Classic"])
                }),
                |d, on| {
                    d.child(check((
                        "settings-interface",
                        tr::CLASSIC_INTERFACE_AFTER_RESTART.get(),
                        on,
                    )))
                },
            )
            .when(filter.matches(&[tr::SEND_KEY], &["Enter"]), |d| {
                d.child(send_key)
            })
            .when(filter.has(&[tr::UNDO_SEND_WINDOW]), |d| {
                d.child(check((
                    "settings-undo-send",
                    tr::UNDO_SEND_WINDOW.get(),
                    desk.kept.undo_send,
                )))
            })
            .when(filter.has(&[tr::KEYBOARD_SHORTCUTS]), |d| {
                d.child(
                    row("settings-keys", tr::KEYBOARD_SHORTCUTS.get())
                        .role(gpui::Role::Button)
                        .aria_label(tr::KEYBOARD_SHORTCUTS.get())
                        .child(crate::keys::hint("keys"))
                        .child(icon("chevron-right", 12., look.dim))
                        .on_click(cx.listener(|_, _, window, cx| {
                            window.dispatch_action(Box::new(crate::shell::ListKeys), cx)
                        })),
                )
            })
            .when(
                self.model.read(cx).keyboard.is_some() && filter.has(&[tr::EDIT_SHORTCUTS]),
                |d| {
                    d.child(
                        row("settings-edit-keys", tr::EDIT_SHORTCUTS.get())
                            .role(gpui::Role::Button)
                            .aria_label(tr::EDIT_SHORTCUTS.get())
                            .child(icon("chevron-right", 12., look.dim))
                            .on_click(cx.listener(|tune, _, window, cx| {
                                crate::keys::edit(&tune.model, window, cx)
                            })),
                    )
                },
            )
            .when(filter.list(&desk.kept.list.shape), |d| {
                d.child(
                    row("settings-list", tr::LOOK_OF_LIST.get())
                        .role(gpui::Role::Button)
                        .aria_label(tr::LOOK_OF_LIST.get())
                        .child(icon("chevron-right", 12., look.dim))
                        .on_click(cx.listener(|tune, _, window, cx| {
                            let model = tune.model.clone();
                            crate::over::open(
                                &model,
                                "look",
                                crate::over::Place::List,
                                window,
                                cx,
                                |_, cx| Tune::new(model.clone(), cx),
                            );
                        })),
                )
            })
            .when(
                self.model.read(cx).home_folder().is_some() && filter.has(&[tr::STORAGE]),
                |d| {
                    d.child(
                        row("settings-storage", tr::STORAGE.get())
                            .role(gpui::Role::Button)
                            .aria_label(tr::STORAGE.get())
                            .child(icon("chevron-right", 12., look.dim))
                            .on_click(cx.listener(|tune, _, window, cx| {
                                crate::storage::open(&tune.model, window, cx)
                            })),
                    )
                },
            )
            .when(filter.has(&[tr::SYSTEM_NOTIFICATIONS]), |d| {
                d.child(check((
                    "settings-notifications",
                    tr::SYSTEM_NOTIFICATIONS.get(),
                    self.model.read(cx).system_notifications(),
                )))
            })
            .when(
                cfg!(target_os = "macos") && filter.has(&[tr::DOCK_BADGE]),
                |d| {
                    d.child(check((
                        "settings-badge",
                        tr::DOCK_BADGE.get(),
                        self.model.read(cx).desk.kept.dock_badge != Some(false),
                    )))
                },
            )
            .when(
                filter.matches(&[tr::HOLD_LONG_ANSWERS, tr::SCROLL_KEYWORD], &[]),
                |d| {
                    d.child(check((
                        "settings-long-answers",
                        tr::HOLD_LONG_ANSWERS.get(),
                        self.model.read(cx).desk.kept.hold_long_answers,
                    )))
                },
            )
            .when(filter.has(&[tr::OPEN_PANEL_FILE_REQUESTS]), |d| {
                d.child(check((
                    "settings-panel-files",
                    tr::OPEN_PANEL_FILE_REQUESTS.get(),
                    !self.model.read(cx).desk.kept.ignore_panel_files,
                )))
            })
            .when(filter.has(&[tr::OPEN_VIEWER_COMMANDS]), |d| {
                d.child(check((
                    "settings-viewer-commands",
                    tr::OPEN_VIEWER_COMMANDS.get(),
                    !self.model.read(cx).desk.kept.ignore_viewer_commands,
                )))
            })
            .when(filter.has(&[tr::PREVIEW_LOCAL_HTML_PAGES]), |d| {
                d.child(check((
                    "settings-web-preview",
                    tr::PREVIEW_LOCAL_HTML_PAGES.get(),
                    !self.model.read(cx).desk.kept.disable_web_preview,
                )))
            })
            .when(filter.has(&[tr::CONTINUE_CHATS_IN_TERMINAL]), |d| {
                d.child(check((
                    "settings-terminal-resume",
                    tr::CONTINUE_CHATS_IN_TERMINAL.get(),
                    !self.model.read(cx).desk.kept.disable_terminal_resume,
                )))
            })
            .when(filter.has(&[tr::RENDER_MATH]), |d| {
                d.child(check((
                    "settings-math",
                    tr::RENDER_MATH.get(),
                    self.model.read(cx).desk.kept.render_math,
                )))
            })
            .when(filter.has(&[tr::MARKDOWN_DRAFTS]), |d| {
                d.child(check((
                    "settings-markdown-drafts",
                    tr::MARKDOWN_DRAFTS.get(),
                    self.model.read(cx).desk.kept.markdown_drafts,
                )))
            })
            .when(!switches.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(10.))
                        .border_t_1()
                        .border_color(look.border)
                        .pt(px(12.))
                        .pb(px(5.))
                        .text_color(look.muted)
                        .child(tr::FILES_AND_CHANGES.get()),
                )
            })
            .children(switches.into_iter().map(check))
            .children(self.editors(look, filter, cx))
            .into_any_element()
    }

    fn tabs(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let sections = [
            (Section::List, "look-list", tr::LIST.get()),
            (Section::Fonts, "look-fonts", tr::FONTS.get()),
            (Section::Language, "look-language", tr::LANGUAGE.get()),
        ];
        let fonts = self.model.read(cx).font_options.is_some();
        let keys = tr::KEYS.get();
        let selected = sections
            .iter()
            .filter(|(tab, _, _)| fonts || *tab != Section::Fonts)
            .position(|(tab, _, _)| *tab == self.section);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .pb(px(8.))
            .map(|d| crate::pill::track(d, "setting-tabs", selected, look.selected))
            .children(
                sections
                    .into_iter()
                    .filter(|(tab, _, _)| fonts || *tab != Section::Fonts)
                    .map(|(tab, id, label)| {
                        let active = tab == self.section;
                        div()
                            .id(id)
                            .debug_selector(|| id.into())
                            .tab_index(0)
                            .focus_visible(|s| s.bg(look.focus).text_color(look.over))
                            .role(gpui::Role::Tab)
                            .aria_label(label)
                            .aria_selected(active)
                            .cursor_pointer()
                            .rounded(px(7.))
                            .px(px(7.))
                            .py(px(5.))
                            .text_color(look.dim)
                            .when(active, |d| d.text_color(look.text))
                            .hover(|s| s.text_color(look.text))
                            .child(label)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.section = tab;
                                view.controls.scroll.set_offset(Default::default());
                                cx.notify();
                            }))
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("look-keys")
                    .debug_selector(|| "look-keys".into())
                    .tab_index(0)
                    .focus_visible(|s| s.bg(look.focus).text_color(look.over))
                    .role(gpui::Role::Button)
                    .aria_label(tr::KEYBOARD_SHORTCUTS.get())
                    .text_color(look.dim)
                    .hover(|s| s.text_color(look.text))
                    .cursor_pointer()
                    .px(px(5.))
                    .py(px(5.))
                    .child(keys)
                    .tooltip(|_, cx| {
                        cx.new(|_| {
                            Tip(crate::keys::tip(tr::KEYBOARD_SHORTCUTS.get(), "keys").into())
                        })
                        .into()
                    })
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(crate::shell::ListKeys), cx)
                    })),
            )
            .into_any_element()
    }

    const BUNDLED_THEMES: [(&'static str, &'static str, crate::launch::WindowTheme); 3] = {
        use crate::launch::WindowTheme::*;
        [
            ("theme-glass", "Stillglass", Stillglass),
            ("theme-atom", "Atom One Dark", AtomOneDark),
            ("theme-win98", "Win98", Win98),
        ]
    };

    fn themes(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        use crate::launch::WindowTheme::*;
        let now = self.model.read(cx).desk.kept.window_theme;
        let choices = [
            ("theme-auto", tr::SYSTEM.get(), System),
            ("theme-light", tr::LIGHT_THEME.get(), Light),
            ("theme-dark", tr::DARK_THEME.get(), Dark),
        ];
        let bundled = Self::BUNDLED_THEMES;
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(4.))
            .py(px(6.))
            .child(div().text_color(look.muted).child(tr::WINDOW_THEME.get()))
            .children(
                [("themes-track", choices), ("bundled-themes-track", bundled)]
                    .into_iter()
                    .map(|(track, choices)| {
                        crate::pill::track(
                            div().flex().items_center().gap(px(2.)),
                            track,
                            choices.iter().position(|(_, _, theme)| *theme == now),
                            look.selected,
                        )
                        .children(choices.into_iter().map(
                            |(id, label, theme)| {
                                self.controls
                                    .item(id, look, cx)
                                    .debug_selector(move || id.into())
                                    .role(gpui::Role::RadioButton)
                                    .aria_label(label)
                                    .aria_toggled((theme == now).into())
                                    .cursor_pointer()
                                    .rounded(px(6.))
                                    .px(px(4.))
                                    .py(px(5.))
                                    .hover(|s| s.text_color(look.text))
                                    .child(label)
                                    .on_click(cx.listener(move |tune, _, window, cx| {
                                        tune.model.update(cx, |m, cx| {
                                            m.choose_window_theme(theme, cx);
                                        });
                                        theme
                                            .resolve(crate::launch::desktop_look(window.appearance(), cx))
                                            .install(cx);
                                        cx.refresh_windows();
                                    }))
                            },
                        ))
                    }),
            )
            .into_any_element()
    }

    fn language(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let now = self.model.read(cx).desk.kept.language.as_deref();
        let choices = [
            ("auto", tr::SYSTEM.get()),
            ("ru", tr::RUSSIAN),
            ("en", tr::ENGLISH),
        ];
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .py(px(6.))
            .child(
                div()
                    .flex_1()
                    .text_color(look.muted)
                    .child(tr::LANGUAGE.get()),
            )
            .map(|d| {
                crate::pill::track(
                    d,
                    "language-track",
                    choices
                        .iter()
                        .position(|(id, _)| *id == now.unwrap_or("auto"))
                        .map(|i| i + 1),
                    look.selected,
                )
            })
            .children(choices.into_iter().map(|(id, label)| {
                self.controls
                    .item(id, look, cx)
                    .debug_selector(move || format!("language-{id}"))
                    .role(gpui::Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled((id == now.unwrap_or("auto")).into())
                    .cursor_pointer()
                    .rounded(px(6.))
                    .px(px(6.))
                    .py(px(5.))
                    .hover(|s| s.text_color(look.text))
                    .child(label)
                    .on_click(cx.listener(move |tune, _, _, cx| {
                        let lang = (id != "auto").then_some(id);
                        tune.model.update(cx, |m, cx| {
                            m.set_language(lang, cx);
                            m.sync_language(false);
                        });
                    }))
            }))
            .into_any_element()
    }

    fn foot(&self, shape: &Shape, tight: bool, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let scale = shape.scale.clamp(SMALLEST, LARGEST);
        let size = |id: &'static str, glyph, tip: &'static str, to: u32| {
            self.controls
                .item(id, look, cx)
                .role(gpui::Role::Button)
                .aria_label(tip)
                .aria_value(format!("{scale}%"))
                .tooltip(feed::says(tip.into()))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
                .child(icon(glyph, 13., look.dim))
                .debug_selector(|| id.into())
                .on_click(cx.listener(move |tune, _, _, cx| {
                    tune.change(|shape| shape.scale = to, cx);
                }))
        };
        let less = (scale - STEP).max(SMALLEST);
        let more = (scale + STEP).min(LARGEST);
        div()
            .flex()
            .items_center()
            .h(px(38.))
            .mt(px(6.))
            .pt(px(6.))
            .border_t_1()
            .border_color(look.border)
            .when(!tight, |d| {
                d.child(
                    div()
                        .w(px(78.))
                        .text_color(look.muted)
                        .child(tr::SIZE.get().to_owned()),
                )
            })
            .child(size("smaller", "minus", tr::SMALLER.get(), less))
            .child(div().w(px(44.)).text_center().child(format!("{scale}%")))
            .child(size("larger", "plus", tr::LARGER.get(), more))
            .child(div().flex_1())
            .child(
                self.controls
                    .item("look-reset", look, cx)
                    .debug_selector(|| "look-reset".into())
                    .role(gpui::Role::Button)
                    .aria_label(tr::RESET.get())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_color(look.dim)
                    .hover(|s| s.bg(look.hover).text_color(look.text))
                    .child(icon("undo-2", 12., look.dim))
                    .when(!tight, |d| d.child(tr::RESET.get().to_owned()))
                    .when(tight, |d| d.tooltip(feed::says(tr::RESET.get().into())))
                    .on_click(cx.listener(|tune, _, _, cx| {
                        tune.change(|shape| *shape = Shape::default(), cx);
                    })),
            )
            .into_any_element()
    }
}

impl Render for Tune {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("settings", cx);
        let filter = search::Filter::new(self.search.as_ref(), cx);
        let look = Look::of(cx);
        // No taller than the room under its button.
        let top = if self.app {
            0.
        } else {
            crate::over::list_top(window.viewport_size().height)
        };
        let tight = window.viewport_size().width < px(295.);
        let room = f32::from(window.viewport_size().height) - top - 14.;
        div()
            .id("tune")
            .debug_selector(|| "tune".into())
            .w(px((if self.app { 390. } else { WIDTH }).min(
                (f32::from(window.viewport_size().width) - 20.).max(1.),
            )))
            .max_h(px(room.max(1.)))
            .p(px(13.))
            .flex()
            .flex_col()
            .text_size(px(SMALL))
            .when(self.app, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .pb(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(16.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(tr::SETTINGS.get()),
                        )
                        .child(
                            button("close-settings".into(), "x", tr::CLOSE.get(), look)
                                .tab_index(0)
                                .focus_visible(|s| s.bg(look.focus))
                                .on_click(cx.listener(|tune, _, window, cx| {
                                    crate::over::close(&tune.model, window, cx)
                                })),
                        ),
                )
            })
            .when_some(self.search.as_ref(), |d, field| {
                d.child(search::bar(field, window, look, cx))
            })
            .when(!self.app, |d| d.child(self.tabs(look, cx)))
            .child(
                div()
                    .id(match self.section {
                        Section::List => "tune-list",
                        Section::Fonts => "tune-fonts",
                        Section::Language => "tune-language",
                    })
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.controls.scroll)
                    .when(
                        self.app
                            && self.section == Section::List
                            && !self.model.read(cx).terminal
                            && filter.matches(
                                &[
                                    tr::WINDOW_THEME,
                                    tr::LIGHT_THEME,
                                    tr::DARK_THEME,
                                    tr::SYSTEM,
                                ],
                                &Self::BUNDLED_THEMES.map(|(_, name, _)| name),
                            ),
                        |d| d.child(self.themes(look, cx)),
                    )
                    .when(
                        self.section == Section::List
                            && self.model.read(cx).terminal
                            && filter.has(&[tr::WINDOW_THEME, tr::LIGHT_THEME, tr::DARK_THEME]),
                        |d| {
                            d.child(
                                self.controls
                                    .item("themes", look, cx)
                                    .debug_selector(|| "window-themes".into())
                                    .role(gpui::Role::Button)
                                    .aria_label(tr::WINDOW_THEME.get())
                                    .aria_value(if look.dark {
                                        tr::DARK_THEME.get()
                                    } else {
                                        tr::LIGHT_THEME.get()
                                    })
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .h(px(28.))
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .rounded(px(6.))
                                    .hover(|s| s.bg(look.hover))
                                    .child(div().flex_1().child(tr::WINDOW_THEME.get()))
                                    .child(if look.dark {
                                        tr::DARK_THEME.get()
                                    } else {
                                        tr::LIGHT_THEME.get()
                                    })
                                    .child(icon("chevron-right", 12., look.dim))
                                    .on_click(cx.listener(|tune, _, _, cx| {
                                        tune.model
                                            .update(cx, |_, cx| cx.emit(crate::Happened::Themes))
                                    })),
                            )
                        },
                    )
                    .when(
                        self.app
                            && self.model.read(cx).terminal
                            && filter.has(&[tr::FONTS, tr::SYSTEM_FONT]),
                        |d| {
                            d.child(
                                self.controls
                                    .item("fonts", look, cx)
                                    .debug_selector(|| "window-fonts".into())
                                    .role(gpui::Role::Button)
                                    .aria_label(tr::FONTS.get())
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .h(px(28.))
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .rounded(px(6.))
                                    .hover(|s| s.bg(look.hover))
                                    .child(div().flex_1().child(tr::FONTS.get()))
                                    .child(if feed::look::sans().as_ref() == feed::look::SANS {
                                        gpui::SharedString::from(tr::SYSTEM_FONT.get())
                                    } else {
                                        feed::look::sans()
                                    })
                                    .child(icon("chevron-right", 12., look.dim))
                                    .on_click(cx.listener(|tune, _, _, cx| {
                                        tune.model
                                            .update(cx, |_, cx| cx.emit(crate::Happened::Fonts))
                                    })),
                            )
                        },
                    )
                    .when(
                        self.app
                            && filter
                                .matches(&[tr::LANGUAGE, tr::SYSTEM], &[tr::ENGLISH, tr::RUSSIAN])
                            || self.section == Section::Language,
                        |d| d.child(self.language(look, cx)),
                    )
                    .when(self.section == Section::Language, |d| {
                        d.child(
                            div()
                                .text_color(look.dim)
                                .py(px(6.))
                                .child(tr::EARLIER_MESSAGES_KEEP_LANGUAGE.get()),
                        )
                    })
                    .when(self.section == Section::Fonts, |d| {
                        d.children(self.model.read(cx).font_options.clone())
                    })
                    .children(self.model.read(cx).save_error.as_ref().map(|reason| {
                        let detail = reason.clone();
                        div()
                            .id("settings-save-error")
                            .flex_none()
                            .debug_selector(|| "settings-save-error".into())
                            .py(px(4.))
                            .text_color(look.bad)
                            .child(
                                tr::HOVER_FOR_DETAILS
                                    .with(tr::SAVE_WINDOW_FAILED.get().trim_end_matches('.')),
                            )
                            .tooltip(move |_, cx| {
                                cx.new(|_| feed::Tip(detail.clone().into())).into()
                            })
                    }))
                    .when(self.app, |d| {
                        d.child(self.preferences(window, look, &filter, cx))
                    })
                    .when(filter.empty(), |d| {
                        d.child(
                            div()
                                .debug_selector(|| "no-settings".into())
                                .text_color(look.dim)
                                .child(tr::NOTHING_FOUND.get()),
                        )
                    })
                    .when(!self.app && self.section == Section::List, |d| {
                        let shape = self.model.read(cx).desk.kept.list.shape;
                        let looks = self.looks(&shape, look, cx);
                        let titles = ["", tr::THREADS.get(), tr::PROJECTS.get()];
                        let mut lines: Vec<AnyElement> = vec![];
                        let parts = settings(&shape.sound());
                        let shown = if self.all { 3 } else { 1 };
                        for (n, part) in parts.iter().enumerate().take(shown) {
                            if part.is_empty() {
                                continue;
                            }
                            if n > 0 {
                                let title = div().pt(px(8.)).pb(px(3.)).text_color(look.dim);
                                lines.push(title.child(titles[n]).into_any_element());
                            }
                            for setting in part {
                                lines.push(self.setting(setting, n, look, cx));
                            }
                        }
                        let (words, glyph) = match self.all {
                            true => (tr::FEWER_SETTINGS.get(), "chevron-down"),
                            false => (tr::ALL_SETTINGS.get(), "chevron-right"),
                        };
                        let all = self
                            .controls
                            .item("look-all", look, cx)
                            .debug_selector(|| "look-all".into())
                            .role(gpui::Role::Button)
                            .aria_label(words)
                            .aria_expanded(self.all)
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .h(px(28.))
                            .cursor_pointer()
                            .text_color(look.dim)
                            .hover(|s| s.text_color(look.text))
                            .child(words.to_owned())
                            .child(icon(glyph, 11., look.dim))
                            .on_click(cx.listener(|tune, _, _, cx| {
                                tune.all ^= true;
                                cx.notify();
                            }));
                        d.child(looks)
                            .child(div().h(px(6.)))
                            .children(lines)
                            .child(all)
                            .child(self.foot(&shape, tight, look, cx))
                    }),
            )
    }
}
