//! A searchable editor of window commands and installed tabs. Capture is
//! confined to the focused control and runs before command dispatch.
use super::{
    commands,
    config::{Failure, Keyboard, Settings},
    plain, titles,
};
use crate::{Model, over};
use feed::{
    lang::book as tr,
    look::{Look, SMALL},
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Keystroke, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use talk::Sought;

struct Entry {
    id: String,
    en: String,
    ru: String,
}
impl Entry {
    fn title(&self) -> &str {
        if feed::lang::is_russian() {
            &self.ru
        } else {
            &self.en
        }
    }
}
fn entries(keyboard: &Keyboard) -> Vec<Entry> {
    let mut list = Vec::new();
    for command in commands() {
        let id = command.id;
        let number = id.strip_prefix("go-");
        let text = match id {
            "above" => tr::KEY_PANE_ABOVE,
            "below" => tr::KEY_PANE_BELOW,
            _ if number.is_some() => tr::THREAD_BY_ITS_PLACE_IN_LIST,
            _ => titles(id).expect("every window command has a label"),
        };
        let label = |title: &str| {
            number.map_or_else(|| title.to_owned(), |digit| format!("{title} · {digit}"))
        };
        list.push(Entry {
            id: id.to_owned(),
            en: label(text.en),
            ru: label(text.ru),
        });
    }
    list.extend(super::message::MESSAGES.into_iter().map(|action| {
        let title = action.title();
        Entry {
            id: action.id().to_owned(),
            en: title.en.to_owned(),
            ru: title.ru.to_owned(),
        }
    }));
    for (id, en, ru) in &keyboard.tabs {
        list.push(Entry {
            id: format!("tab-{id}"),
            en: en.clone(),
            ru: ru.clone(),
        });
    }
    list
}

struct Editor {
    model: Entity<Model>,
    keyboard: Keyboard,
    entries: Vec<Entry>,
    query: Entity<InputState>,
    capture: FocusHandle,
    _intercept: Subscription,
    controls: over::Controls,
    map: Option<Settings>,
    selected: Option<usize>,
    recording: Option<Recording>,
    busy: bool,
    problem: Option<tr::Text>,
}
struct Recording {
    old: Option<String>,
    key: Option<String>,
}

#[derive(Clone)]
enum Pick {
    Back,
    Close,
    Select(usize),
    Retry,
    Start(Option<String>),
    Remove(String),
    Reset,
    Cancel,
    Save,
}

pub(crate) fn edit(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let Some(keyboard) = model.read(cx).keyboard.clone() else {
        return;
    };
    over::open(
        model,
        "edit-shortcuts",
        over::Place::Center,
        window,
        cx,
        |window, cx| {
            let query = crate::words::search_field(model, tr::KEY_SEARCH, window, cx);
            query.focus_handle(cx).focus(window, cx);
            cx.subscribe_in(
                &query,
                window,
                |editor: &mut Editor, _, event, window, cx| match event {
                    InputEvent::Change => {
                        editor.controls.scroll.set_offset(Default::default());
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } if editor.selected.is_none() => {
                        if let Some((n, _)) = editor.results(cx).first() {
                            editor.pick(Pick::Select(*n), window, cx)
                        }
                    }
                    _ => {}
                },
            )
            .detach();
            let capture = cx.focus_handle();
            let focus = capture.clone();
            let editor = cx.weak_entity();
            let intercept = cx.intercept_keystrokes(move |event, window, cx| {
                if !focus.is_focused(window) {
                    return;
                }
                let _ = editor.update(cx, |v: &mut Editor, cx| {
                    if v.recording.is_none()
                        || !v
                            .model
                            .read(cx)
                            .over
                            .as_ref()
                            .is_some_and(|o| o.contains(cx.entity_id()))
                    {
                        return;
                    }
                    cx.stop_propagation();
                    window.prevent_default();
                    v.stroke(&event.keystroke, window, cx);
                });
            });
            let mut editor = Editor {
                model: model.clone(),
                entries: entries(&keyboard),
                keyboard,
                query,
                capture,
                _intercept: intercept,
                controls: Default::default(),
                map: None,
                selected: None,
                recording: None,
                busy: false,
                problem: None,
            };
            editor.read_or_write(None, window, cx);
            editor
        },
    )
}

impl Editor {
    fn read_or_write(
        &mut self,
        changed: Option<Settings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.problem = None;
        self.recording = None;
        let mut keyboard = self.keyboard.clone();
        keyboard.modified = self.model.read(cx).desk.send_modified();
        let task = cx.background_executor().spawn(async move {
            match changed {
                Some(next) => next.save(&keyboard),
                None => keyboard.load(),
            }
        });
        cx.spawn_in(window, async move |editor, cx| {
            let result = task.await;
            let _ = editor.update_in(cx, |v, window, cx| {
                v.busy = false;
                match result {
                    Ok(settings) => v.map = Some(settings),
                    Err(error) => {
                        v.map = None;
                        v.problem = Some(match error {
                            Failure::Read => tr::KEY_READ_ERROR,
                            Failure::Changed => tr::KEY_CHANGED,
                            Failure::Write => tr::KEY_WRITE_ERROR,
                        })
                    }
                }
                if v.model
                    .read(cx)
                    .over
                    .as_ref()
                    .is_some_and(|o| o.contains(cx.entity_id()))
                {
                    if v.map.is_none() {
                        v.controls.focus("shortcut-retry", window, cx)
                    } else if v.selected.is_some() {
                        v.controls.focus("shortcut-add", window, cx)
                    } else {
                        v.query.focus_handle(cx).focus(window, cx)
                    }
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }

    fn stroke(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if key.key == "escape" {
            self.pick(Pick::Cancel, window, cx);
            return;
        }
        if matches!(
            key.key.as_str(),
            "shift" | "control" | "alt" | "platform" | "function"
        ) {
            return;
        }
        let Some(record) = &mut self.recording else {
            return;
        };
        let owner = self.selected.map(|index| self.entries[index].id.as_str());
        if let Some(value) =
            super::candidate(key).filter(|k| owner.is_none_or(|id| super::message::valid(id, k)))
        {
            record.key = Some(value);
            self.problem = None;
            self.controls.focus("shortcut-save", window, cx);
        } else {
            self.problem = Some(tr::KEY_NEEDS_MODIFIER)
        }
        cx.notify()
    }

    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(pick, Pick::Close) {
            over::close(&self.model, window, cx);
            return;
        }
        if self.busy {
            return;
        }
        self.problem = None;
        match pick {
            Pick::Back => {
                self.selected = None;
                self.recording = None;
                self.query.focus_handle(cx).focus(window, cx);
            }
            Pick::Select(index) => {
                self.selected = Some(index);
                self.controls.focus("shortcut-add", window, cx);
            }
            Pick::Retry => self.read_or_write(None, window, cx),
            Pick::Start(old) => {
                self.recording = Some(Recording { old, key: None });
                self.capture.focus(window, cx);
            }
            Pick::Cancel => {
                self.recording = None;
                self.controls.focus("shortcut-add", window, cx);
            }
            Pick::Save | Pick::Remove(_) | Pick::Reset => {
                let (Some(index), Some(mut changed)) = (self.selected, self.map.clone()) else {
                    return;
                };
                let id = &self.entries[index].id;
                match pick {
                    Pick::Save => {
                        let Some(record) = self.recording.as_ref().filter(|r| r.key.is_some())
                        else {
                            return;
                        };
                        changed.assign(id, record.old.as_deref(), record.key.as_deref());
                    }
                    Pick::Remove(key) => changed.assign(id, Some(&key), None),
                    _ => changed.reset(id),
                }
                self.read_or_write(Some(changed), window, cx)
            }
            Pick::Close => unreachable!(),
        }
        self.controls.scroll.set_offset(Default::default());
        cx.notify()
    }

    fn results(&self, cx: &App) -> Vec<(usize, String)> {
        let Some(map) = &self.map else {
            return Vec::new();
        };
        let query = Sought::new(&self.query.read(cx).value());
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(n, row)| {
                let keys = map.assigned(&row.id);
                let display = keys
                    .iter()
                    .map(|k| plain(k))
                    .collect::<Vec<_>>()
                    .join("   ");
                query
                    .in_any(&[&row.id, &row.en, &row.ru, &display, &keys.join(" ")])
                    .then_some((n, display))
            })
            .collect()
    }

    fn button(&self, id: &str, label: &str, pick: Pick, cx: &Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let primary = matches!(pick, Pick::Save);
        let id = format!("shortcut-{id}");
        self.controls
            .item(SharedString::from(id.clone()), look, cx)
            .debug_selector(|| id)
            .role(Role::Button)
            .aria_label(label.to_owned())
            .rounded(px(7.))
            .px(px(11.))
            .py(px(7.))
            .min_w_0()
            .cursor_pointer()
            .bg(if primary { look.text } else { look.raised })
            .text_color(if primary { look.back } else { look.text })
            .hover(move |s| {
                if primary {
                    s.opacity(0.85)
                } else {
                    s.bg(look.hover)
                }
            })
            .on_click(cx.listener(move |v, _, window, cx| v.pick(pick.clone(), window, cx)))
            .child(div().truncate().child(label.to_owned()))
            .into_any_element()
    }

    fn list(&self, window: &Window, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let results = self.results(cx);
        let field = div()
            .flex_none()
            .w_full()
            .rounded(px(7.))
            .border_1()
            .border_color(if self.query.focus_handle(cx).is_focused(window) {
                look.focus
            } else {
                look.border
            })
            .child(Input::new(&self.query));
        let list = div()
            .id("shortcut-commands")
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .when(results.is_empty(), |d| {
                d.child(
                    div()
                        .py(px(8.))
                        .text_color(look.dim)
                        .child(tr::NOTHING_FOUND.get()),
                )
            })
            .children(results.into_iter().map(|(n, keys)| {
                let row = &self.entries[n];
                let id = format!("shortcut-{}", row.id);
                let name = row.title().to_owned();
                self.controls
                    .item(("shortcut", n), look, cx)
                    .debug_selector(|| id)
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .when(!keys.is_empty(), |d| d.aria_description(keys.clone()))
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(look.hover))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(210.))
                            .text_color(look.dim)
                            .truncate()
                            .child(keys),
                    )
                    .child(feed::icons::icon("chevron-right", 12., look.dim))
                    .on_click(
                        cx.listener(move |v, _, window, cx| v.pick(Pick::Select(n), window, cx)),
                    )
            }));
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .max_h(px(408.))
            .gap(px(8.))
            .child(field)
            .child(list)
    }

    fn details(&self, index: usize, map: &Settings, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let id = &self.entries[index].id;
        let look = Look::of(cx);
        let line = || div().flex().flex_none().items_center().gap(px(8.));
        let form = div()
            .id("shortcut-details")
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .flex()
            .flex_col()
            .gap(px(8.));
        if let Some(record) = &self.recording {
            let key = record.key.as_deref();
            let conflict = key.and_then(|k| {
                if let Some(owner) = map.conflict(id, k) {
                    return self
                        .entries
                        .iter()
                        .find(|r| r.id == owner)
                        .map(Entry::title);
                }
                // Another project may use the shifted chord to steer a turn.
                (id != "now" && k == super::send_key(true, true) && super::message_key_free(k))
                    .then(|| tr::SEND_NOW_IN_MIDDLE_OF_WORK.get())
            });
            let word = key
                .map(plain)
                .unwrap_or_else(|| tr::KEY_PRESS.get().to_owned());
            return form
                .child(
                    div()
                        .id("record-shortcut")
                        .flex_none()
                        .track_focus(&self.capture)
                        .role(Role::Label)
                        .aria_label(word.clone())
                        .debug_selector(|| "shortcut-recording".into())
                        .rounded(px(8.))
                        .border_1()
                        .border_color(look.focus)
                        .p(px(12.))
                        .child(word),
                )
                .when_some(conflict, |d, title| {
                    d.child(
                        div()
                            .text_color(look.bad)
                            .child(tr::KEY_ASSIGNED.with(title)),
                    )
                })
                .child(
                    line()
                        .child(div().flex_1())
                        .child(self.button("cancel", tr::CANCEL.get(), Pick::Cancel, cx))
                        .when(key.is_some(), |d| {
                            let label = if conflict.is_some() {
                                tr::KEY_REASSIGN
                            } else {
                                tr::SAVE
                            };
                            d.child(self.button("save", label.get(), Pick::Save, cx))
                        }),
                );
        }
        let keys = map.assigned(id);
        form.child(
            line()
                .child(self.button("add", tr::KEY_ADD.get(), Pick::Start(None), cx))
                .child(div().flex_1())
                .child(self.button("reset", tr::RESET.get(), Pick::Reset, cx)),
        )
        .when(keys.is_empty(), |d| {
            d.child(div().text_color(look.dim).child(tr::KEY_UNBOUND.get()))
        })
        .children(keys.into_iter().enumerate().map(|(n, k)| {
            let label = plain(k);
            line()
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .child(self.button(
                    &format!("replace-{n}"),
                    &tr::KEY_CHANGE.with(&label),
                    Pick::Start(Some(k.to_owned())),
                    cx,
                ))
                .child(self.button(
                    &format!("remove-{n}"),
                    &tr::KEY_REMOVE.with(&label),
                    Pick::Remove(k.to_owned()),
                    cx,
                ))
        }))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let name = self
            .selected
            .map(|n| self.entries[n].title().to_owned())
            .unwrap_or_else(|| tr::EDIT_SHORTCUTS.get().trim_end_matches('…').to_owned());
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .when(
                self.selected.is_some()
                    && self.recording.is_none()
                    && !self.busy
                    && self.map.is_some(),
                |d| d.child(self.button("back", tr::BACK.get(), Pick::Back, cx)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(name),
            )
            .child(
                feed::button("shortcut-close".into(), "x", tr::CLOSE.get(), look)
                    .tab_index(0)
                    .on_click(cx.listener(|v, _, window, cx| v.pick(Pick::Close, window, cx))),
            );
        let body = if self.busy {
            div()
                .text_color(look.dim)
                .child(tr::LOADING.get())
                .into_any_element()
        } else if let Some(map) = &self.map {
            match self.selected {
                Some(index) => self.details(index, map, cx).into_any_element(),
                None => self.list(window, cx).into_any_element(),
            }
        } else {
            self.button("retry", tr::TRY_AGAIN.get(), Pick::Retry, cx)
        };
        div()
            .flex()
            .flex_col()
            .w(px((f32::from(room.width) - 18.).clamp(1., 548.)))
            .max_h(px((f32::from(room.height) - 18.).max(1.)))
            .text_size(px(SMALL))
            .p(px(16.))
            .gap(px(10.))
            .child(header)
            .when_some(self.problem, |d, error| {
                d.child(
                    div()
                        .debug_selector(|| "shortcut-problem".into())
                        .text_color(look.bad)
                        .child(error.get()),
                )
            })
            .child(body)
    }
}
