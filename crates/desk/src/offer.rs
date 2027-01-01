//! The list of commands and files beside a field, with what the engine told in it.

use crate::hints::{self, Kind, List, State};
use crate::menu::Side;
use crate::model::Model;
use crate::words::name;
use feed::icons::{icon, spinner};
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Entity, MouseButton, ScrollStrategy, UniformListScrollHandle, Window,
    deferred, div, px, uniform_list,
};
use gpui_base::input::TextareaState;

pub struct Offer {
    field: Entity<TextareaState>,
    /// The field is only a part of what is sent: nothing in it stands at the
    /// start of a message.
    inner: bool,
    list: Option<List>,
    scroll: UniformListScrollHandle,
}

impl Offer {
    pub fn new(field: Entity<TextareaState>, inner: bool) -> Self {
        Self {
            field,
            inner,
            list: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// The arrows and Enter are the list's.
    pub fn is_open(&self) -> bool {
        self.list.as_ref().is_some_and(List::is_open)
    }

    pub fn close(&mut self) {
        self.list = None;
    }

    pub fn step(&mut self, by: isize) {
        if let Some(list) = &mut self.list {
            list.step(by);
            self.scroll.scroll_to_item(list.at, ScrollStrategy::Nearest);
        }
    }

    /// What the word before the cursor asks for now.
    pub fn look(&mut self, model: &Entity<Model>, cx: &mut App) {
        let mark = model.read(cx).desk.agent_here();
        let mark = mark.map_or('/', |a| a.can.mark);
        let field = self.field.read(cx);
        let cursor = field.selected_range().start;
        let was = self.list.take();
        let Some(mut wanted) = hints::wanted(&field.value(), cursor, mark) else {
            return;
        };
        if field
            .tokens()
            .iter()
            .any(|token| token.range().contains(&wanted.range.start))
        {
            return;
        }
        wanted.first &= !self.inner;
        let list = List::new(wanted, was);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let is_new = !list.is_seen();
        let words = list.wanted.words.clone();
        match list.wanted.kind {
            Kind::Command if is_new => model.update(cx, |model, _| model.ask_commands()),
            Kind::Command => {}
            Kind::File => _ = model.read(cx).ask_files(&words),
        }
        self.list = Some(list);
        self.fill(model.read(cx));
    }

    /// Puts what the engine has told into the open list.
    pub fn fill(&mut self, model: &Model) {
        let Some(list) = &mut self.list else { return };
        let rows = match list.wanted.kind {
            Kind::File => {
                let words = &list.wanted.words;
                let files = model.files(words).map(hints::files);
                let models = if self.inner {
                    Vec::new()
                } else {
                    crate::composer::delegate::suggestions(model, words)
                };
                if models.is_empty() && !list.rows.iter().any(|h| h.delegate.is_some()) {
                    files
                } else {
                    let mut rows = files.unwrap_or_default();
                    rows.extend(models);
                    rows.truncate(hints::MOST);
                    Some(rows)
                }
            }
            Kind::Command => {
                let known = model.commands();
                let options = crate::commands::Options::here(&model.desk);
                let at = list.at;
                list.show_commands(known, options);
                if list.at != at {
                    self.scroll.scroll_to_item(list.at, ScrollStrategy::Nearest);
                }
                None
            }
        };
        if let Some(rows) = rows {
            list.put(rows);
        }
    }

    /// No local actions in comments, in the middle of prose or on Tab.
    pub fn executes(&self, row: Option<usize>, tab: bool, cx: &App) -> bool {
        let Some(list) = self.list.as_ref() else {
            return false;
        };
        let Some(hint) = list.rows.get(row.unwrap_or(list.at)) else {
            return false;
        };
        let text = self.field.read(cx).value();
        let wanted = &list.wanted;
        list.is_open()
            && wanted.range.start == 0
            && hint.action.is_some_and(|action| {
                action.run_on_pick(
                    &wanted.words,
                    &hint.name,
                    tab,
                    wanted.range.end == text.len(),
                )
            })
    }

    pub(crate) fn delegation(
        &self,
        row: Option<usize>,
    ) -> Option<(hints::Wanted, crate::composer::delegate::Pick)> {
        let list = self.list.as_ref()?;
        let pick = list.rows.get(row.unwrap_or(list.at))?.delegate.as_ref()?;
        Some((list.wanted.clone(), pick.clone()))
    }

    /// Puts a row, or the chosen one, in place of the letters. False: there is none.
    pub fn take(&mut self, row: Option<usize>, window: &mut Window, cx: &mut App) -> bool {
        let Some(list) = self.list.take() else {
            return false;
        };
        let range = list.wanted.range.clone();
        let field = self.field.read(cx);
        let value = field.value();
        // An earlier draw can outlive a caret move or the whole draft.
        let Some(word) = value.get(range.clone()) else {
            return false;
        };
        if field.selected_range() != (range.end..range.end)
            || word.strip_prefix(list.wanted.prefix) != Some(&list.wanted.words)
        {
            return false;
        }
        let rest = &value[range.end..];
        let at = row.unwrap_or(list.at);
        let Some(text) = list.text(at, rest) else {
            return false;
        };
        let file = (!self.inner && list.wanted.kind == Kind::File)
            .then(|| crate::composer::chips::file(&list.rows[at].name, &text));
        self.field.update(cx, |field, cx| {
            if let Some(token) = file
                && field
                    .replace_range_with_token(range.clone(), token, window, cx)
                    .is_ok()
            {
                return;
            }
            field.set_selected_range(range, cx);
            field.replace(text, window, cx);
        });
        true
    }

    pub fn draw(
        &self,
        (side, room): (Side, f32),
        look: Look,
        take: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
        close: impl Fn(&mut App) + 'static,
    ) -> Option<AnyElement> {
        let list = self.list.as_ref().filter(|l| l.is_seen())?;
        let kind = list.wanted.kind;
        let selected = list.at;
        let rows = list.rows.clone();
        let state = list.state;
        let count = rows.len() + usize::from(state != State::Ready);
        let height = (30. * count as f32).min((room.min(296.) - 12.).max(30.));
        let row = move |n: usize| {
            let item = rows.get(n);
            let name_key = item
                .map(|h| {
                    if h.delegate.is_some() {
                        format!("delegate-{}", h.name)
                    } else {
                        format!("hint-{}{}", h.sign, h.name)
                    }
                })
                .unwrap_or_else(|| "hint-status".into());
            let line = div()
                .id(gpui::ElementId::Name(name_key.into()))
                .debug_selector(|| {
                    if item.is_some() {
                        format!("hint-{n}")
                    } else {
                        "hint-status".into()
                    }
                })
                .flex()
                .flex_none()
                .w_full()
                .items_center()
                .gap(px(9.))
                .h(px(30.))
                .px(px(9.))
                .rounded(px(7.));
            let Some(hint) = item else {
                let (mark, label) = match state {
                    State::Waits => (
                        spinner(13., look.dim).into_any_element(),
                        tr::READING_COMMANDS.get(),
                    ),
                    _ => (
                        icon("x", 13., look.dim).into_any_element(),
                        tr::COULDNT_GET_AGENTS_COMMANDS.get(),
                    ),
                };
                return line.text_color(look.dim).child(mark).child(label);
            };
            let (called, about) = match kind {
                Kind::File if hint.delegate.is_some() => {
                    (format!("@{}", hint.name), hint.about.as_str())
                }
                Kind::File => (
                    name(&hint.name).to_owned(),
                    hint.name.rsplit_once('/').map_or("", |x| x.0),
                ),
                Kind::Command => (format!("{}{}", hint.sign, hint.name), hint.about.as_str()),
            };
            line.role(gpui::Role::ListBoxOption)
                .aria_label(called.clone())
                .aria_description(about.to_owned())
                .aria_selected(n == selected)
                .cursor_pointer()
                .when(n == selected, |d| d.bg(look.selected))
                .hover(|s| s.bg(look.hover))
                .when(kind == Kind::File, |d| {
                    d.child(icon(
                        if hint.delegate.is_some() {
                            "sparkles"
                        } else {
                            "file-text"
                        },
                        13.,
                        look.dim,
                    ))
                })
                .child(
                    div()
                        .flex_none()
                        .max_w(gpui::relative(0.5))
                        .when(kind == Kind::Command, |d| d.min_w(px(118.)))
                        .truncate()
                        .child(called),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(SMALL))
                        .text_color(look.dim)
                        .child(about.to_owned()),
                )
                .on_click({
                    let take = take.clone();
                    move |_, window, cx| take(n, window, cx)
                })
        };
        let rows = uniform_list("command-rows", count, move |range, _, _| {
            range.map(&row).collect()
        })
        .track_scroll(&self.scroll)
        .h(px(height))
        .w_full();
        let card = div()
            .id("hints")
            .debug_selector(|| "hints".into())
            .occlude()
            .flex()
            .flex_col()
            .max_h(px(room.min(296.)))
            .overflow_hidden()
            .p(px(5.))
            .rounded(px(12.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .shadow_lg()
            .text_size(px(13.))
            // A press on a row leaves the keyboard in the field.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down_out(move |_, _, cx| close(cx))
            .child(rows);
        let place = div().absolute().left_0().right_0();
        let place = match side {
            Side::Over => place.bottom_full().pb(px(7.)),
            Side::Under => place.top_full().pt(px(5.)),
        };
        let layer = deferred(card).with_priority(1);
        Some(place.child(layer).into_any_element())
    }
}
