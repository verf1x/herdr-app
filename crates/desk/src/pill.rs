//! A sliding selection behind the buttons. Measure the actual labels, including
//! translated ones. The buttons themselves never move with the selection.

use gpui::{Bounds, Div, ElementId, Hsla, Pixels, fill, px};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(130);

#[derive(Clone, Copy, PartialEq, Debug)]
struct Span {
    left: Pixels,
    width: Pixels,
}

#[derive(Clone, Copy)]
struct Slide {
    at: usize,
    from: Span,
    to: Span,
    began: Instant,
}

impl Slide {
    fn sample(self, now: Instant) -> Span {
        let passed = now.duration_since(self.began).as_secs_f32() / SLIDE.as_secs_f32();
        let k = (1. - passed.min(1.)).powi(3);
        Span {
            left: self.to.left + (self.from.left - self.to.left) * k,
            width: self.to.width + (self.from.width - self.to.width) * k,
        }
    }

    fn step(old: Option<Self>, at: usize, to: Span, now: Instant, still: bool) -> Self {
        if let Some(old) = old
            && !still
        {
            if old.at != at {
                return Self {
                    at,
                    from: old.sample(now),
                    to,
                    began: now,
                };
            }
            if old.to == to {
                return old;
            }
        }
        Self {
            at,
            from: to,
            to,
            began: now,
        }
    }
}

pub(crate) fn track(
    row: Div,
    id: impl Into<ElementId>,
    selected: Option<usize>,
    color: Hsla,
) -> Div {
    let Some(at) = selected else {
        return row;
    };
    let id = id.into();
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let measured = bounds.clone();
    row.on_children_prepainted(move |children, _, _| measured.set(children.get(at).copied()))
        .on_paint(move |strip, w, cx| {
            let Some(mut target) = bounds.get() else {
                return;
            };
            let now = cx.background_executor().now();
            let to = Span {
                left: target.left() - strip.left(),
                width: target.size.width,
            };
            w.with_global_id(id, |key, w| {
                w.with_element_state(key, |old, w| {
                    let slide = Slide::step(old, at, to, now, cx.reduce_motion());
                    let span = slide.sample(now);
                    if span != to {
                        w.request_animation_frame();
                    }
                    target.origin.x = strip.left() + span.left;
                    target.size.width = span.width;
                    w.paint_quad(fill(target, color).corner_radii(px(6.)));
                    ((), slide)
                })
            });
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_slides_between_measured_labels_and_can_turn_around() {
        let t = Instant::now();
        let a = Span {
            left: px(2.),
            width: px(36.),
        };
        let b = Span {
            left: px(40.),
            width: px(78.),
        };
        let start = Slide::step(None, 0, a, t, false);
        assert_eq!(start.sample(t), a);
        let change = Slide::step(Some(start), 1, b, t, false);
        assert_eq!(change.sample(t), a);
        let half = t + SLIDE / 2;
        let mid = change.sample(half);
        assert!(a.left < mid.left && mid.left < b.left);
        assert!(a.width < mid.width && mid.width < b.width);
        assert_eq!(
            Slide::step(Some(change), 0, a, half, false).sample(half),
            mid
        );
        assert_eq!(Slide::step(Some(change), 0, a, half, true).sample(half), a);
        assert_eq!(Slide::step(Some(change), 1, a, half, false).sample(half), a);
        assert_eq!(change.sample(t + SLIDE), b);
    }
}
