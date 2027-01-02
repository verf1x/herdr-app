//! The space taken above the field. Measure the contents at their natural
//! height even when the visible part is still growing. An outgoing control
//! leaves only its paint, so that a late press cannot reach an old ask.

use feed::look::Look;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, FadingPaint, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Window, canvas, div, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const MOVE: Duration = Duration::from_millis(190);

#[derive(Clone, Copy)]
struct Height {
    from: f32,
    to: f32,
    width: f32,
    began: Instant,
}

impl Height {
    fn at(self, now: Instant) -> f32 {
        let t = (now.duration_since(self.began).as_secs_f32() / MOVE.as_secs_f32()).min(1.);
        self.to + (self.from - self.to) * (1. - t).powi(3)
    }
}

/// Delegate layout and input to the live content. The recorded range excludes
/// the frame, which keeps its rounded corners as the height changes.
struct Contents {
    live: AnyElement,
    paint: FadingPaint,
}

impl Element for Contents {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.live.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.live.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint
            .record(window, bounds.origin, |w| self.live.paint(w, cx));
    }
}

#[derive(Default, Clone)]
struct Slot {
    height: Rc<Cell<Option<Height>>>,
    paint: FadingPaint,
}

impl Slot {
    fn measure(&self, to: f32, width: f32, now: Instant, window: &Window) {
        let mut from = to;
        if let Some(old) = self.height.get() {
            if old.to == to && old.width == width {
                return;
            }
            let shown = old.at(now);
            if shown != to {
                window.request_animation_frame();
            }
            // Follow a dragged divider without starting a new animation
            // for each width. A disappearing slot has no width to measure.
            if width == old.width || old.to == 0. || to == 0. {
                from = shown;
            }
        }
        self.height.set(Some(Height {
            from,
            to,
            width,
            began: now,
        }));
    }

    fn draw(
        &self,
        id: &'static str,
        content: Option<AnyElement>,
        look: Look,
        now: Instant,
        window: &Window,
    ) -> Option<Div> {
        if content.is_none() {
            self.measure(0., 0., now, window);
        }
        let current = self.height.get();
        let height = current.map(|h| h.at(now));
        if content.is_none() && height == Some(0.) {
            return None;
        }
        if current.is_some_and(|h| height != Some(h.to)) {
            window.request_animation_frame();
        }
        let state = self.clone();
        let mut outer = div().w_full().flex_none().debug_selector(move || id.into());
        if let Some(h) = height {
            let frame = if id == "dock-card" { 2. } else { 0. };
            outer = outer.h(px(h + frame)).overflow_hidden();
        }
        if id == "dock-card" {
            outer = outer
                .mb(px(height.unwrap_or(8.).min(8.)))
                .border_1()
                .border_color(look.asks.opacity(0.4))
                .rounded(px(16.))
                .bg(look.back)
                .shadow_md();
        }
        if let Some(el) = content {
            outer = outer
                .flex()
                .flex_col()
                .child(Contents {
                    live: div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .child(el)
                        .into_any_element(),
                    paint: self.paint.clone(),
                })
                .on_children_prepainted(move |children, w, _| {
                    let size = children[0].size;
                    state.measure(size.height.into(), size.width.into(), now, w);
                });
        } else if let Some(h) = current.filter(|h| h.from > 0.) {
            let opacity = h.at(now) / h.from;
            outer = outer.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| state.paint.fade(w, bounds, opacity),
                )
                .size_full(),
            );
        }
        Some(outer)
    }
}

#[derive(Default)]
pub(super) struct Dock {
    chat: Option<String>,
    slots: [Slot; 4],
    note: Slot,
}

impl Dock {
    pub(super) fn draw(
        &mut self,
        chat: Option<&str>,
        parts: [Option<AnyElement>; 4],
        note: Option<AnyElement>,
        look: Look,
        window: &Window,
        cx: &gpui::App,
    ) -> (Vec<Div>, Option<Div>) {
        let now = cx.background_executor().now();
        let active = chat.filter(|_| !cx.reduce_motion());
        if self.chat.as_deref() != active || active.is_none() {
            self.chat = active.map(String::from);
            for slot in self.slots.iter_mut().chain([&mut self.note]) {
                slot.height.set(None);
            }
        }
        let names = ["dock-card", "dock-away", "dock-tray", "dock-issue"];
        let above = self
            .slots
            .iter()
            .zip(names)
            .zip(parts)
            .filter_map(|((slot, id), el)| slot.draw(id, el, look, now, window))
            .collect();
        let inside = self.note.draw("dock-note", note, look, now, window);
        (above, inside)
    }
}
