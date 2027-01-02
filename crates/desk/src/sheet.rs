//! The keyboard sheet reads the effective bindings, including installed panels.
use crate::{Shell, keys};
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{Context, Entity, FontWeight, Role, ScrollHandle, WeakEntity, Window, div, px};

pub struct Sheet {
    owner: WeakEntity<Shell>,
    all: bool,
    scroll: ScrollHandle,
}

impl Sheet {
    pub fn new(owner: Entity<Shell>, cx: &mut Context<Self>) -> Self {
        cx.observe(&owner, |_, _, cx| cx.notify()).detach();
        Self {
            owner: owner.downgrade(),
            all: false,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let width = (f32::from(window.viewport_size().width) - 24.).clamp(1., 720.);
        let height = window.viewport_size().height;
        let room = (f32::from(height) - 2. * crate::over::top(60., height)).max(1.);
        let one = width < 610.;
        let key = |words: &String| {
            div()
                .flex_none()
                .px(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(look.border)
                .bg(look.hover)
                .text_size(px(SMALL))
                .line_height(px(19.))
                .child(words.clone())
        };
        let row = |(i, (words, keys)): (usize, &keys::Named)| {
            div()
                .id(("key-row", i))
                .role(Role::ListItem)
                .aria_label(words.clone())
                .aria_keyshortcuts(keys.join(" "))
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .min_h(px(28.))
                .child(div().flex_1().min_w_0().truncate().child(words.clone()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .max_w(px(if self.all { 175. } else { 218. }))
                        .gap(px(5.))
                        .children(keys.iter().map(key)),
                )
        };
        let part = |(title, rows): &keys::Section| {
            div()
                .id(*title)
                .role(Role::List)
                .aria_label(*title)
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .gap(px(1.))
                .child(
                    div()
                        .h(px(28.))
                        .text_size(px(SMALL))
                        .text_color(look.dim)
                        .child(*title),
                )
                .children(rows.iter().enumerate().map(row))
        };
        let [left, right] = self
            .owner
            .upgrade()
            .map(|shell| {
                let shell = shell.read(cx);
                keys::sheet(
                    self.all,
                    &shell.tabs,
                    shell.model.read(cx).desk.send_modified(),
                )
            })
            .unwrap_or_default();
        let column = || {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(14.))
                .when(one, |d| d.w_full().flex_none())
                .when(!one, |d| d.flex_1())
        };
        let title = if self.all {
            tr::ALL_KEYS_OF_HERDR
        } else {
            tr::KEYBOARD_SHORTCUTS
        }
        .get();
        let next = if self.all {
            tr::BACK
        } else {
            tr::ALL_KEYS_OF_HERDR
        }
        .get();
        div()
            .id("sheet")
            .w(px(width))
            .max_h(px(room))
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(46.))
                    .px(px(18.))
                    .border_b_1()
                    .border_color(look.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("sheet-all")
                            .debug_selector(|| "sheet-all".into())
                            .role(Role::Button)
                            .aria_label(next)
                            .flex()
                            .items_center()
                            .h(px(26.))
                            .px(px(9.))
                            .rounded(px(7.))
                            .text_size(px(12.5))
                            .text_color(look.dim)
                            .cursor_pointer()
                            .hover(|d| d.bg(look.hover).text_color(look.text))
                            .on_click(cx.listener(|sheet, _, _, cx| {
                                sheet.all = !sheet.all;
                                sheet.scroll.set_offset(Default::default());
                                cx.notify();
                            }))
                            .child(next),
                    ),
            )
            .child(
                div()
                    .id("sheet-scroll")
                    .debug_selector(|| "sheet-scroll".into())
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when(one, |d| d.flex_col())
                    .items_start()
                    .gap(px(if one { 14. } else { 28. }))
                    .px(px(18.))
                    .py(px(12.))
                    .when(!left.is_empty(), |d| {
                        d.child(column().children(left.iter().map(part)))
                    })
                    .when(!right.is_empty(), |d| {
                        d.child(column().children(right.iter().map(part)))
                    }),
            )
    }
}
