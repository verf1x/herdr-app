//! What lies over the window, one at a time: it takes the keyboard and gives it back.

use crate::model::Model;
use feed::look::Look;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Context, ElementId, Entity, FocusHandle, KeyBinding, ScrollHandle,
    Stateful, Window, actions, div, px,
};
use std::cell::RefCell;
use std::collections::HashMap;

actions!(desk, [CloseOver]);

/// Where it lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// In the middle, so far from the top.
    Top(f32),
    Center,
    /// Over the line under the list.
    Corner,
    /// Under the search of the list.
    List,
}

pub struct Over {
    /// Which one it is.
    pub of: &'static str,
    view: AnyView,
    place: Place,
    focus: FocusHandle,
    end: Option<FocusHandle>,
    back: Option<FocusHandle>,
}

impl Over {
    pub(crate) fn contains(&self, id: gpui::EntityId) -> bool {
        self.view.entity_id() == id
    }
}

/// Tab stops in a scrollable settings form. Keep the focus when the choice
/// itself changes the view, for example when changing the window zoom.
#[derive(Default)]
pub struct Controls {
    pub scroll: ScrollHandle,
    handles: RefCell<HashMap<ElementId, FocusHandle>>,
}

impl Controls {
    fn handle(&self, id: ElementId, cx: &App) -> FocusHandle {
        self.handles
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub(crate) fn focus(&self, id: &'static str, window: &mut Window, cx: &mut App) {
        self.handle(id.into(), cx).focus(window, cx);
    }

    pub fn item(&self, id: impl Into<ElementId>, look: Look, cx: &App) -> Stateful<gpui::Div> {
        let id = id.into();
        let focus = self.handle(id.clone(), cx);
        self.field(focus.clone())
            .id(id)
            .track_focus(&focus)
            .focus_visible(|s| s.bg(look.focus).text_color(look.over))
    }

    /// Input entities already own their tab stop. Reveal that stop without
    /// inserting another one on the surrounding box.
    pub(crate) fn field(&self, here: FocusHandle) -> gpui::Div {
        let scroll = self.scroll.clone();
        div().on_paint(move |bounds, window, _| {
            if !here.is_focused(window) || !window.last_input_was_keyboard() {
                return;
            }
            let area = scroll.bounds();
            let mut offset = scroll.offset();
            let top = bounds.top() - area.top();
            let bottom = bounds.bottom() - area.bottom();
            let shift = top.min(px(0.)) + bottom.max(px(0.));
            let y = (offset.y - shift).clamp(-scroll.max_offset().y, px(0.));
            if offset.y != y {
                offset.y = y;
                scroll.set_offset(offset);
                window.request_animation_frame();
            }
        })
    }
}

pub fn keys(cx: &mut App) {
    // Before the field, which takes Esc for itself.
    let keys = ["Over", "Over > Input"].map(|c| KeyBinding::new("escape", CloseOver, Some(c)));
    cx.bind_keys(keys);
}

/// A replacement borrows the original focus, even when switching between
/// a popup and a dialog. Never restore focus to a dismissed search field.
pub(crate) fn replace(model: &Entity<Model>, window: &Window, cx: &mut App) -> Option<FocusHandle> {
    let previous = model.update(cx, |m, _| {
        let over = m.over.take();
        let menu = m.menu.take();
        over.map(|o| o.back).or_else(|| menu.map(|m| m.back))
    });
    previous.unwrap_or_else(|| window.focused(cx))
}

/// `make` may take the keyboard for a field of its own.
pub fn open<V: Render>(
    model: &Entity<Model>,
    of: &'static str,
    place: Place,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) {
    let back = replace(model, window, cx);
    let form = matches!(
        of,
        "look"
            | "agent-profile"
            | "app-settings"
            | "edit-shortcuts"
            | "project-settings"
            | "agent-tools"
            | "remote-chats"
            | "storage"
            | "thread-ports"
            | "limits"
            | "fonts"
            | "themes"
            | "project-actions"
            | "resume-interrupted"
            | "share-text"
            | "after-turn"
            | "rewind"
            | "rename"
            | "private-form"
            | "delegate-review"
            | "picture-editor"
    );
    let focus = cx.focus_handle().tab_stop(form);
    focus.focus(window, cx);
    let view = cx.new(|cx| make(window, cx)).into();
    let over = Over {
        of,
        view,
        place,
        focus,
        end: form.then(|| cx.focus_handle().tab_stop(true)),
        back,
    };
    model.update(cx, |model, cx| {
        model.over = Some(over);
        cx.notify();
    });
}

pub fn close(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let over = model.update(cx, |model, cx| {
        cx.notify();
        model.over.take()
    });
    if let Some(back) = over.and_then(|o| o.back) {
        back.focus(window, cx);
    }
}

/// Spend the decorative top margin first when zoom leaves little room for
/// the dialog. Its content uses this same inset on every resize.
pub(crate) fn top(wanted: f32, height: gpui::Pixels) -> f32 {
    wanted.min(((f32::from(height) - 220.) / 2.).max(6.))
}

/// Keep list settings under their button unless the tabs would leave no
/// room to scroll a whole control into view.
pub(crate) fn list_top(height: gpui::Pixels) -> f32 {
    (crate::side::BAR + crate::side::SEARCH).min((f32::from(height) - 128.).max(6.))
}

pub fn draw(model: &Entity<Model>, height: gpui::Pixels, cx: &App) -> Option<AnyElement> {
    let look = Look::of(cx);
    let over = model.read(cx).over.as_ref()?;
    let (esc, out) = (model.clone(), model.clone());
    let card = div()
        .id("over")
        .debug_selector(|| over.of.into())
        .key_context("Over")
        .track_focus(&over.focus)
        .occlude()
        .rounded(px(14.))
        .border_1()
        .border_color(look.border)
        .bg(look.over)
        .shadow_lg()
        .text_color(look.text)
        .overflow_hidden()
        .on_action(move |_: &CloseOver, window, cx| close(&esc, window, cx))
        .on_mouse_down_out(move |event, window, cx| {
            if !out.read(cx).hits_notice(event.position) {
                close(&out, window, cx);
            }
        })
        .child(over.view.clone())
        .when_some(over.end.as_ref(), |d, end| {
            // Two stops bracket the form. Wrap within it even if the draft
            // or another input behind it also belongs to the window's order.
            let (first, last) = (over.focus.clone(), end.clone());
            d.tab_group()
                .child(div().absolute().track_focus(end))
                .on_key_down(move |event, window, cx| {
                    let k = &event.keystroke;
                    let m = k.modifiers;
                    if k.key != "tab" || m.control || m.alt || m.platform || m.function {
                        return;
                    }
                    cx.stop_propagation();
                    if m.shift {
                        if !first.is_focused(window) {
                            window.focus_prev(cx);
                        }
                        if first.is_focused(window) {
                            last.focus(window, cx);
                            window.focus_prev(cx);
                        }
                    } else {
                        window.focus_next(cx);
                        if last.is_focused(window) {
                            first.focus(window, cx);
                            window.focus_next(cx);
                        }
                    }
                })
        });
    let layer = div().absolute().inset_0().flex();
    let layer = match over.place {
        Place::Center => layer.justify_center().items_center(),
        Place::Top(wanted) => layer
            .justify_center()
            .items_start()
            .pt(px(top(wanted, height))),
        Place::List => layer.items_start().pl(px(8.)).pt(px(list_top(height))),
        Place::Corner => layer.items_end().pl(px(8.)).pb(px(crate::side::FOOT + 6.)),
    };
    Some(layer.child(card).into_any_element())
}
