//! Keep only the most recent shapes for a chart. The time allowance is
//! shared by all the plots in one drawing. The points under the pointer
//! remain available even while the next frame finishes the new paths.
// Plot limits follow KirillSachkov/herdr-kit@2566b4ce7b71f0618f932f6798fbb02423a8b470
// (herdr/mods/kit/plot.js and visual.js, MIT, licenses/herdr-kit-MIT.txt).
use super::*;
use std::time::{Duration, Instant};

const TIME: Duration = Duration::from_millis(6);

#[derive(Default)]
pub(in crate::view::visual) struct Shapes {
    plots: HashMap<usize, Vec<Slot>>,
    spent: Duration,
    waiting: bool,
    pub(in crate::view::visual) built: usize,
}

#[derive(Default)]
struct Slot {
    origin: gpui::Point<Pixels>,
    shape: Option<Shape>,
    path: Option<gpui::Path>,
}

#[derive(Debug, PartialEq)]
enum Shape {
    Line(Vec<Point>, f32),
    Dots(Vec<Point>),
}

impl Shape {
    fn build(&self, origin: gpui::Point<Pixels>) -> Option<gpui::Path> {
        let at = |x, y| origin + point(px(x), px(y));
        match self {
            Self::Line(points, width) => {
                let mut path = if *width > 0. {
                    PathBuilder::stroke(px(*width))
                } else {
                    PathBuilder::fill()
                };
                let &(x, y) = points.first()?;
                path.move_to(at(x, y));
                for &(x, y) in &points[1..] {
                    path.line_to(at(x, y))
                }
                if *width == 0. {
                    path.close()
                }
                path.build().ok()
            }
            Self::Dots(dots) => {
                // One closed contour per dot, one path per series. A
                // circumradius of 4 px also matches the small round dots.
                // All hexagons use the same winding. Coincident points
                // stay filled, including an even number of identical points.
                let mut path =
                    PathBuilder::fill().with_style(gpui::PathStyle::Fill(gpui::FillOptions {
                        fill_rule: gpui::FillRule::NonZero,
                    }));
                let h = 2. * 3_f32.sqrt();
                for &(x, y) in dots {
                    path.move_to(at(x + 4., y));
                    for (dx, dy) in [(2., h), (-2., h), (-4., 0.), (-2., -h), (2., -h)] {
                        path.line_to(at(x + dx, y + dy));
                    }
                    path.close();
                }
                path.build().ok()
            }
        }
    }
}

impl Shapes {
    pub(in crate::view::visual) fn begin(&mut self) {
        self.spent = Duration::ZERO;
        self.waiting = false;
    }

    fn draw(
        &mut self,
        id: usize,
        origin: gpui::Point<Pixels>,
        paths: Vec<(Shape, Hsla)>,
        limit: Duration,
        mut paint: impl FnMut(gpui::Path, Hsla),
    ) {
        let last = self.plots.entry(id).or_default();
        last.resize_with(paths.len(), Slot::default);
        for (slot, (shape, color)) in last.iter_mut().zip(paths) {
            if slot.origin != origin || slot.shape.as_ref() != Some(&shape) {
                if self.spent >= limit {
                    // Show the preceding shape at its own position only.
                    self.waiting = true;
                    if slot.origin != origin {
                        continue;
                    }
                } else {
                    let start = Instant::now();
                    slot.path = shape.build(origin);
                    slot.shape = Some(shape);
                    slot.origin = origin;
                    self.spent += start.elapsed();
                    self.built += 1;
                }
            }
            if let Some(path) = &slot.path {
                paint(path.clone(), color)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Ink {
    rects: Vec<(Point, Point, gpui::Corners<Pixels>, Hsla)>,
    paths: Vec<(Shape, Hsla)>,
}

impl Ink {
    pub(super) fn rect(&mut self, at: Point, size: Point, r: f32, c: Hsla) {
        self.rects.push((at, size, gpui::Corners::all(px(r)), c))
    }
    pub(super) fn bar(&mut self, x: f32, w: f32, base: f32, end: f32, outer: bool, color: Hsla) {
        let h = (end - base).abs();
        if h == 0. {
            return;
        }
        let r = if outer {
            px(3f32.min(w * 0.5).min(h * 0.5))
        } else {
            px(0.)
        };
        let (top, bottom) = if end < base { (r, px(0.)) } else { (px(0.), r) };
        let corners = gpui::Corners {
            top_left: top,
            top_right: top,
            bottom_left: bottom,
            bottom_right: bottom,
        };
        self.rects
            .push(((x, base.min(end)), (w, h), corners, color))
    }
    pub(super) fn dot(&mut self, x: f32, y: f32, r: f32, c: Hsla) {
        self.rect((x - r, y - r), (r * 2., r * 2.), r, c)
    }
    pub(super) fn path(&mut self, points: Vec<Point>, weight: f32, c: Hsla) {
        if points.len() >= 2 {
            self.paths.push((Shape::Line(points, weight), c))
        }
    }

    pub(super) fn series(&mut self, dots: Vec<Point>, c: Hsla) {
        if dots.len() > 60 {
            self.paths.push((Shape::Dots(dots), c));
        } else {
            for (x, y) in dots {
                self.dot(x, y, 4., c)
            }
        }
    }

    pub(super) fn paint(
        self,
        id: usize,
        shapes: &mut Shapes,
        b: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let waiting = shapes.waiting;
        shapes.draw(id, b.origin, self.paths, TIME, |path, c| {
            window.paint_path(path, c)
        });
        if !waiting && shapes.waiting {
            window.request_animation_frame()
        }
        for ((x, y), (w, h), r, c) in self.rects {
            let bounds = Bounds::new(
                b.origin + point(px(x), px(y)),
                size(px(w.max(0.)), px(h.max(0.))),
            );
            window.paint_quad(fill(bounds, c).corner_radii(r))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_column_rounds_only_the_outer_end_away_from_zero() {
        let mut ink = Ink::default();
        let c = rgb(0x001122).into();
        ink.bar(0., 20., 50., 20., true, c);
        ink.bar(30., 20., 50., 90., true, c);
        ink.bar(60., 20., 50., 40., false, c);
        ink.bar(90., 20., 50., 50., true, c);
        assert_eq!(ink.rects.len(), 3);
        let [(a, wh, up, _), (b, size, down, _), (_, _, inside, _)] = ink.rects.as_slice() else {
            unreachable!()
        };
        assert_eq!((*a, *wh), ((0., 20.), (20., 30.)));
        assert_eq!((*b, *size), ((30., 50.), (20., 40.)));
        assert_eq!((up.top_left, up.bottom_right), (px(3.), px(0.)));
        assert_eq!((down.top_left, down.bottom_right), (px(0.), px(3.)));
        assert_eq!(*inside, gpui::Corners::all(px(0.)));
    }

    #[test]
    fn only_a_long_series_uses_one_path_for_all_its_dots() {
        let mut ink = Ink::default();
        let c: Hsla = rgb(0x001122).into();
        ink.series(vec![(0., 0.); 60], c);
        ink.series((0..61).map(|i| (i as f32, 0.)).collect(), c);
        assert_eq!(ink.rects.len(), 60);
        assert_eq!(ink.paths.len(), 1);
        assert!(matches!(&ink.paths[0].0,Shape::Dots(dots) if dots.len()==61));
        assert!(ink.paths[0].0.build(gpui::Point::default()).is_some());
    }

    #[test]
    fn the_clock_is_shared_and_reused_paths_do_not_spend_it() {
        let mut cache = Shapes::default();
        let at = point(px(10.), px(10.));
        let paths = |end: f32| {
            vec![(
                Shape::Line(vec![(0., 0.), (end, 20.)], 2.),
                rgb(0x001122).into(),
            )]
        };
        let count = Cell::new(0);
        let ink = |_, _| count.set(count.get() + 1);
        cache.draw(1, at, paths(50.), TIME, ink);
        cache.draw(2, at, paths(60.), TIME, ink);
        assert_eq!((cache.built, count.get()), (2, 2));
        cache.begin();
        cache.spent = TIME;
        cache.draw(1, at, paths(50.), TIME, ink);
        assert!(!cache.waiting);
        cache.draw(2, at, paths(75.), TIME, ink);
        assert!(cache.waiting);
        assert_eq!((cache.built, count.get()), (2, 4));
        cache.draw(2, point(px(11.), px(10.)), paths(75.), TIME, ink);
        assert_eq!(count.get(), 4);
        cache.begin();
        cache.draw(1, at, paths(50.), TIME, ink);
        cache.draw(2, at, paths(75.), TIME, ink);
        assert_eq!((cache.built, count.get()), (3, 6));
        assert!(!cache.waiting);
    }
}
