// Behaviour adapted from KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (viewport.js and image-view.js, MIT, see licenses/herdr-kit-MIT.txt).
//! A picture in the thread and the same picture in Files use the same lens.
//! Coordinates in the transform are logical pixels from the centre of the frame.

use crate::lang::book as tr;
use crate::{button, look::Look, prints::Print, says};
use gpui::prelude::*;
use gpui::{
    Context, CursorStyle, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Pixels, Point, ScrollEvent, Size, Stateful, canvas, div, img, point, px, size,
};
use std::cell::Cell;
use std::rc::Rc;

const STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Transform {
    scale: f32,
    x: f32,
    y: f32,
}

#[derive(Clone, Copy)]
struct Frame {
    room: Size<f32>,
    image: Size<f32>,
}

impl Frame {
    fn fit(self) -> f32 {
        (self.room.width / self.image.width)
            .min(self.room.height / self.image.height)
            .min(1.)
    }

    fn limit(self, scale: f32) -> f32 {
        scale.clamp(self.fit().min(0.1), 8.)
    }

    fn bounds(self, t: Transform) -> Size<f32> {
        size(
            (self.image.width * t.scale).round().max(1.),
            (self.image.height * t.scale).round().max(1.),
        )
    }

    fn pan(self, mut t: Transform) -> Transform {
        t.scale = self.limit(t.scale);
        let image = self.bounds(t);
        let edge = |offset: f32, space: f32| {
            let far = (space / 2.).max(0.);
            offset.clamp(-far, far)
        };
        t.x = edge(t.x, image.width - self.room.width);
        t.y = edge(t.y, image.height - self.room.height);
        t
    }

    fn placed(self, t: Option<Transform>) -> Transform {
        t.map(|t| self.pan(t)).unwrap_or_else(|| Transform {
            scale: self.fit(),
            ..Default::default()
        })
    }

    /// The pixel beneath the pointer stays there until an edge meets the frame.
    fn magnify(self, t: Transform, by: f32, at: Point<f32>) -> Transform {
        let scale = self.limit(t.scale * by);
        let ratio = scale / t.scale;
        self.pan(Transform {
            scale,
            x: at.x + (t.x - at.x) * ratio,
            y: at.y + (t.y - at.y) * ratio,
        })
    }
}

#[derive(Clone, Copy)]
struct Drag {
    start: Point<Pixels>,
    before: Transform,
    moved: bool,
}

#[derive(Default)]
struct State {
    at: Cell<Option<Transform>>,
    drag: Cell<Option<Drag>>,
    centre: Cell<Point<Pixels>>,
}

/// One per open document. Reset on changing pictures. Fit follows the
/// size of the window until the person chooses a magnification.
#[derive(Clone, Default)]
pub struct Zoom(Rc<State>);

impl Zoom {
    pub fn reset(&self) {
        self.0.at.set(None);
        self.0.drag.set(None);
    }

    pub fn view(&self, image: &Print, room: Size<f32>) -> View {
        let frame = Frame {
            room: size(room.width.max(1.), room.height.max(1.)),
            image: size(image.width.max(1.), image.height.max(1.)),
        };
        View {
            zoom: self.clone(),
            frame,
            placed: frame.placed(self.0.at.get()),
        }
    }
}

#[derive(Clone)]
pub struct View {
    zoom: Zoom,
    frame: Frame,
    placed: Transform,
}

impl View {
    fn change(&self, by: f32, at: Option<Point<Pixels>>) {
        let state = &self.zoom.0;
        let focal = at
            .map(|pos| {
                let relative = pos - state.centre.get();
                point(f32::from(relative.x), f32::from(relative.y))
            })
            .unwrap_or_default();
        let before = self.frame.placed(state.at.get());
        state.at.set(Some(self.frame.magnify(before, by, focal)));
    }

    pub fn controls<T: 'static>(&self, look: Look, cx: &mut Context<T>) -> Div {
        let step = |name: &'static str, glyph, hint, by| {
            let lens = self.clone();
            button(name.into(), glyph, hint, look)
                .debug_selector(|| name.into())
                .on_click(cx.listener(move |_, _, _, cx| {
                    lens.change(by, None);
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        let actual = self.zoom.clone();
        let fit = self.zoom.clone();
        let percent = format!("{}%", (self.placed.scale * 100.).round());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(step(
                "picture-minus",
                "minus",
                tr::PICTURE_SMALLER.get(),
                1. / STEP,
            ))
            .child(
                div()
                    .id("picture-actual")
                    .debug_selector(|| "picture-actual".into())
                    .role(gpui::Role::Button)
                    .aria_label(tr::PICTURE_ACTUAL.get())
                    .tooltip(says(tr::PICTURE_ACTUAL.get().into()))
                    .flex()
                    .justify_center()
                    .items_center()
                    .w(px(49.))
                    .h(px(24.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(look.hover))
                    .text_size(px(12.))
                    .text_color(look.dim)
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        actual.0.at.set(Some(Transform {
                            scale: 1.,
                            ..Default::default()
                        }));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .debug_selector({
                                let p = percent.clone();
                                move || format!("picture: {p}")
                            })
                            .child(percent),
                    ),
            )
            .child(step("picture-plus", "plus", tr::PICTURE_LARGER.get(), STEP))
            .child(
                button("picture-fit".into(), "fit", tr::PICTURE_FIT.get(), look)
                    .debug_selector(|| "picture-fit".into())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        fit.reset();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }

    pub fn image<T: 'static>(
        &self,
        image: Print,
        id: &'static str,
        cx: &mut Context<T>,
    ) -> Stateful<Div> {
        let Self {
            frame, placed: t, ..
        } = *self;
        let shown = frame.bounds(t);
        let pan = shown.width > frame.room.width || shown.height > frame.room.height;
        let state = self.zoom.0.clone();
        let down = state.clone();
        let moving = state.clone();
        let out = state.clone();
        let up = self.clone();
        let pinch = self.clone();
        let scroll = self.clone();
        let cursor = match (pan, state.drag.get().is_some()) {
            (true, true) => CursorStyle::ClosedHand,
            (true, false) => CursorStyle::OpenHand,
            _ => CursorStyle::PointingHand,
        };
        div()
            .id("zoom-frame")
            .debug_selector(|| "zoom-frame".into())
            .flex_none()
            .w(px(frame.room.width))
            .h(px(frame.room.height))
            .relative()
            .overflow_hidden()
            .on_pinch(cx.listener(move |_, event: &PinchEvent, _, cx| {
                pinch.change(1. + event.delta, Some(event.position));
                cx.stop_propagation();
                cx.notify();
            }))
            .on_scroll(cx.listener(move |_, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(20.));
                if event.modifiers.platform || event.modifiers.control {
                    let step = (f32::from(delta.y) / 180.).clamp(-1., 1.);
                    scroll.change(step.exp(), Some(event.position));
                } else if pan {
                    let state = &scroll.zoom.0;
                    let old = frame.placed(state.at.get());
                    state.at.set(Some(frame.pan(Transform {
                        x: old.x + f32::from(delta.x),
                        y: old.y + f32::from(delta.y),
                        ..old
                    })));
                } else {
                    return;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |_, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let Some(mut drag) = moving.drag.get() else {
                    return;
                };
                let delta = event.position - drag.start;
                let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                if !drag.moved && dx.abs() + dy.abs() < 4. {
                    return;
                }
                drag.moved = true;
                moving.drag.set(Some(drag));
                if pan {
                    moving.at.set(Some(frame.pan(Transform {
                        x: drag.before.x + dx,
                        y: drag.before.y + dy,
                        ..drag.before
                    })));
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| out.drag.set(None))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseUpEvent, _, cx| {
                    let Some(drag) = up.zoom.0.drag.take() else {
                        return;
                    };
                    if !drag.moved {
                        if up.zoom.0.at.get().is_some() {
                            up.zoom.reset();
                        } else {
                            let factor = if t.scale < 1. { 1. / t.scale } else { 2. };
                            up.change(factor, Some(event.position));
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| state.centre.set(bounds.center()),
                    |_, _, _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .child(
                img(image.image)
                    .id(id)
                    .debug_selector(move || id.into())
                    .absolute()
                    .left(px(((frame.room.width - shown.width) / 2. + t.x).round()))
                    .top(px(((frame.room.height - shown.height) / 2. + t.y).round()))
                    .w(px(shown.width))
                    .h(px(shown.height))
                    .cursor(cursor)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                            down.drag.set(Some(Drag {
                                start: e.position,
                                before: t,
                                moved: false,
                            }));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_changes_with_the_room_and_leaves_small_images_sharp() {
        let mut frame = Frame {
            room: size(350., 400.),
            image: size(700., 200.),
        };
        assert_eq!(frame.placed(None).scale, 0.5);
        frame.room.width = 1050.;
        assert_eq!(frame.placed(None).scale, 1.);
        assert_eq!(frame.limit(50.), 8.);
        frame.room.width = 35.;
        assert_eq!(frame.limit(0.), 0.05);
    }
    #[test]
    fn zoom_preserves_the_point_and_pan_stops_at_each_edge() {
        let frame = Frame {
            room: size(400., 300.),
            image: size(800., 200.),
        };
        let at = point(70., -80.);
        let enlarged = frame.magnify(frame.placed(None), 2., at);
        assert_eq!((enlarged.scale, enlarged.x, enlarged.y), (1., -70., 0.));
        let edge = frame.pan(Transform {
            x: 900.,
            y: -600.,
            scale: 2.,
        });
        assert_eq!((edge.x, edge.y), (600., -50.));
        assert_eq!(
            frame.magnify(edge, 0.01, at),
            Transform {
                scale: 0.1,
                x: 0.,
                y: 0.
            }
        );
    }
}
