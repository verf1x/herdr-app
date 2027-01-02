// HERDR: A disappearing control may leave its paint, never its hitboxes,
// accessibility nodes, focus or callbacks. Remember a range instead of
// rasterizing the window or copying glyphs while the control is at rest.
use super::{PaintOperation, Primitive, Scene, SpriteAnimationId, TransformationMatrix};
use crate::{Bounds, Pixels, Point, ScaledPixels, Window};
use std::cell::Cell;
use std::ops::Range;
use std::rc::{Rc, Weak};

struct Part {
    frame: Weak<()>,
    range: Range<usize>,
    origin: Point<ScaledPixels>,
    scale: f32,
    opacity: f32,
}

/// A one-frame reference to the drawing of text and ordinary controls.
/// Replaying it for a closing animation can only reduce the clip and opacity.
/// Vector paths, images in external surfaces and native views are omitted.
#[derive(Clone, Default)]
pub struct FadingPaint(Rc<Cell<Option<Part>>>);

impl FadingPaint {
    /// Record the primitives painted by this element. A skipped frame, a
    /// different window or a scale change invalidates the reference.
    pub fn record(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        draw: impl FnOnce(&mut Window),
    ) {
        let start = window.next_frame.scene.len();
        draw(window);
        self.remember(window, start, origin, 1.);
    }

    fn remember(&self, window: &mut Window, start: usize, origin: Point<Pixels>, opacity: f32) {
        let scale = window.scale_factor();
        let scene = &mut window.next_frame.scene;
        let end = scene.len();
        let frame = Rc::downgrade(scene.fade_frame.get_or_insert_with(Default::default));
        self.0.set(Some(Part {
            frame,
            range: start..end,
            origin: origin.scale(scale).map(|p| p.round()),
            scale,
            opacity,
        }));
    }

    /// Repaint the visible part in this frame, without registering input.
    pub fn fade(&self, window: &mut Window, bounds: Bounds<Pixels>, opacity: f32) {
        let Some(old) = self.0.take() else { return };
        let scale = window.scale_factor();
        if scale != old.scale || !(0. < opacity && opacity <= old.opacity) {
            return;
        }
        let source = &window.rendered_frame.scene;
        let Some(frame) = &source.fade_frame else {
            return;
        };
        if !old.frame.ptr_eq(&Rc::downgrade(frame)) {
            return;
        }
        let clip = window.content_mask().bounds.intersect(&bounds).scale(scale);
        let delta = bounds.origin.scale(scale).map(|p| p.round()) - old.origin;
        let target = &mut window.next_frame.scene;
        let start = target.len();
        for operation in &source.paint_operations[old.range] {
            match operation {
                PaintOperation::StartLayer => target.push_layer(),
                PaintOperation::EndLayer => target.pop_layer(),
                PaintOperation::Primitive(p) => {
                    target.insert_faded(p, clip, delta, opacity / old.opacity);
                }
            }
        }
        self.remember(window, start, bounds.origin, opacity);
    }
}

impl Scene {
    fn insert_faded(
        &mut self,
        primitive: &Primitive,
        clip: Bounds<ScaledPixels>,
        delta: Point<ScaledPixels>,
        alpha: f32,
    ) {
        let mut primitive = primitive.clone();
        let (bounds, mask) = match &mut primitive {
            Primitive::Quad(q) | Primitive::AnimatedFill(q, _) => {
                let mut q = *q;
                q.bounds.origin += delta;
                q.content_mask.bounds.origin += delta;
                q.content_mask.bounds = q.content_mask.bounds.intersect(&clip);
                q.background = q.background.opacity(alpha);
                q.border_color = q.border_color.opacity(alpha);
                self.insert_primitive(q);
                return;
            }
            Primitive::Shadow(s) => {
                s.shape_bounds.origin += delta;
                s.color = s.color.opacity(alpha);
                (&mut s.bounds, &mut s.content_mask)
            }
            Primitive::Underline(u) => {
                u.color = u.color.opacity(alpha);
                (&mut u.bounds, &mut u.content_mask)
            }
            Primitive::MonochromeSprite(s) => {
                // Animation identifiers belong to the scene that made them.
                if s.animation != SpriteAnimationId::NONE {
                    s.animation = SpriteAnimationId::NONE;
                    s.transformation = TransformationMatrix::unit();
                }
                s.color = s.color.opacity(alpha);
                (&mut s.bounds, &mut s.content_mask)
            }
            Primitive::SubpixelSprite(s) => {
                s.color = s.color.opacity(alpha);
                (&mut s.bounds, &mut s.content_mask)
            }
            Primitive::PolychromeSprite(s) => {
                s.opacity *= alpha;
                (&mut s.bounds, &mut s.content_mask)
            }
            Primitive::Path(_) | Primitive::Surface(_) | Primitive::NativeView(_) => return,
        };
        bounds.origin += delta;
        mask.bounds.origin += delta;
        mask.bounds = mask.bounds.intersect(&clip);
        self.insert_primitive(primitive);
    }
}
