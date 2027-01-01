//! Small parts that the rows are made of.

use crate::icons::icon;
use crate::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{AnyElement, AnyView, App, Context, ElementId, SharedString, Stateful, Window, div, px};

/// The widest a line of words gets.
pub const WIDTH: f32 = 760.;
/// Beside it.
pub const SIDE: f32 = 16.;

/// A row in the middle of the window.
pub(super) fn wide(part: impl IntoElement) -> AnyElement {
    with_margin(div().child(part))
}

pub(super) fn with_margin(body: gpui::Div) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .child(body.w_full().max_w(px(WIDTH)).px(px(SIDE)))
        .into_any_element()
}

pub(super) fn named(id: &str, what: &str) -> ElementId {
    ElementId::Name(format!("{id}-{what}").into())
}

pub(super) fn small(look: Look) -> gpui::Div {
    div().text_size(px(SMALL)).text_color(look.dim)
}

/// Words that can be pressed.
pub(super) fn quiet(id: impl Into<ElementId>, look: Look) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .px(px(6.))
        .mx(px(-6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(look.dim)
        .hover(|s| s.bg(look.hover).text_color(look.text))
}

/// A small button of one icon.
pub fn button(id: ElementId, name: &str, tip: &str, look: Look) -> Stateful<gpui::Div> {
    let (label, shortcut) = match tip.split_once("  ") {
        Some((label, key)) => (label, Some(key)),
        None => (tip, None),
    };
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.to_owned())
        .when_some(shortcut, |d, key| d.aria_keyshortcuts(key.to_owned()))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(look.hover))
        .child(icon(name, 13., look.dim))
        .tooltip(says(tip.to_owned()))
}

/// A file in one word.
pub(super) fn chip(id: ElementId, name: &str, look: Look) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(name.to_owned())
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(27.))
        .max_w(px(280.))
        .px(px(9.))
        .rounded(px(8.))
        .border_1()
        .border_color(look.border)
        .cursor_pointer()
        .text_size(px(12.))
        .hover(|s| s.bg(look.hover))
        .child(icon("file-text", 12., look.dim))
        .child(div().min_w_0().truncate().child(name.to_owned()))
}

/// Words that come under the pointer.
pub fn says(words: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let words: SharedString = words.into();
    move |_, cx| cx.new(|_| Tip(words.clone())).into()
}

/// What a button says about itself.
pub struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        div()
            .debug_selector(|| format!("tip: {}", self.0))
            .max_w(px(480.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(7.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .shadow_md()
            .text_size(px(SMALL))
            .text_color(look.text)
            .child(self.0.clone())
    }
}
