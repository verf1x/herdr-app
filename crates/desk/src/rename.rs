//! The name of a thread, in one field over the window.

use crate::Happened;
use crate::model::Model;
use crate::over;
use crate::words::called;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, TEXT};
use gpui::prelude::*;
use gpui::{Context, Entity, Focusable, Window, div, px};
use gpui_base::input::{Enter, Input, InputEvent, InputState};

mod suggest;

pub struct Rename {
    model: Entity<Model>,
    chat: String,
    console: bool,
    past: Option<Box<talk::Past>>,
    field: Entity<InputState>,
    pending: Option<(u64, String)>,
    controls: over::Controls,
    review: Option<suggest::Review>,
}

impl Rename {
    pub fn new(
        model: Entity<Model>,
        chat: String,
        past: Option<Box<talk::Past>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let desk = &model.read(cx).desk;
        let shell = desk.consoles.iter().find(|r| r.chat == chat);
        let console = shell.is_some() && past.is_none();
        let title = past
            .as_ref()
            .map(|p| p.title.clone())
            .or_else(|| shell.map(|r| desk.console_title(r)))
            .or_else(|| desk.row(&chat).map(|r| called(&r.title)))
            .unwrap_or_default();
        let field = cx.new(|cx| InputState::new(window, cx));
        field.update(cx, |field, cx| {
            field.set_accessibility(
                gpui_base::input::InputAccessibility::new(Some(gpui::Role::TextInput))
                    .with_label(Some(tr::NAME_OF_THREAD.get().into())),
            );
            let end = title.len();
            field.set_value(title, window, cx);
            field.set_selected_range(0..end, cx);
        });
        field.focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&field, window, |rename: &mut Self, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                rename.done(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&model, window, |rename: &mut Self, _, event, window, cx| {
            if let Happened::TitleSuggestion(ticket, result) = event {
                rename.received(*ticket, result.clone(), cx);
                return;
            }
            let Happened::RenameResult(to, ok) = event else {
                return;
            };
            let Some((_, sent)) = rename.pending.take_if(|(id, _)| id == to) else {
                return;
            };
            if *ok && rename.field.read(cx).value().trim() == sent {
                over::close(&rename.model, window, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&model, |_: &mut Self, _, cx| cx.notify())
            .detach();
        cx.subscribe(&field, |_: &mut Self, _, _: &InputEvent, cx| cx.notify())
            .detach();
        Self {
            model,
            chat,
            field,
            console,
            past,
            pending: None,
            controls: Default::default(),
            review: None,
        }
    }

    /// An empty name changes nothing.
    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let name = self.field.read(cx).value().trim().to_owned();
        if self.console {
            self.model.update(cx, |m, cx| {
                if !name.is_empty() && m.desk.kept.consoles.contains_key(&self.chat) {
                    m.desk.kept.console_names.insert(self.chat.clone(), name);
                    m.save(cx);
                    cx.notify();
                }
            });
            over::close(&self.model, window, cx);
            return;
        }
        let had = self.past.as_ref().map(|p| p.title.clone()).or_else(|| {
            self.model
                .read(cx)
                .desk
                .row(&self.chat)
                .map(|r| called(&r.title))
        });
        if name.is_empty() || had.is_none_or(|old| old == name) {
            over::close(&self.model, window, cx);
            return;
        }
        self.pending = self.model.update(cx, |m, cx| {
            if m.wait_for_engine(cx) {
                return None;
            }
            let id = m.rename_request(self.chat.clone(), self.past.clone(), name.clone());
            Some((id, name))
        });
    }
}

impl Render for Rename {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let height = window.viewport_size().height;
        div()
            .id("rename")
            .w(px(420.))
            .max_w(window.viewport_size().width - px(20.))
            .max_h((height - px(over::top(140., height) + 18.)).max(px(1.)))
            .track_scroll(&self.controls.scroll)
            .overflow_y_scroll()
            .text_size(px(SMALL))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .text_size(px(SMALL))
                    .text_color(look.muted)
                    .child(tr::NAME_OF_THREAD.get().to_owned()),
            )
            .child(
                div()
                    .debug_selector(|| "rename-field".into())
                    .flex_none()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(look.border)
                    .bg(look.back)
                    .text_size(px(TEXT))
                    .on_action(|_: &Enter, _, _| {})
                    .child(Input::new(&self.field)),
            )
            .children(self.suggestion(cx))
    }
}
