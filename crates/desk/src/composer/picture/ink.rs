//! Marks use the oriented image's pixels, independent of the window scale.
//! The thumbnail and the outgoing image share the same line segments.
use image::{Rgba, RgbaImage};

pub(super) const LIMIT: usize = 64;
pub(super) const CRIMSON: u32 = 0xe82346;
pub(super) const PAPER: u32 = 0xffffff;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tool {
    Arrow,
    Box,
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub tool: Tool,
    pub from: (f32, f32),
    pub to: (f32, f32),
}

impl Mark {
    pub fn visible(self) -> bool {
        (self.from.0 - self.to.0).hypot(self.from.1 - self.to.1) >= 1.
    }

    pub fn segments(self, width: f32, mut draw: impl FnMut((f32, f32), (f32, f32))) {
        let ((x, y), (a, b)) = (self.from, self.to);
        match self.tool {
            Tool::Box => {
                draw((x, y), (a, y));
                draw((a, y), (a, b));
                draw((a, b), (x, b));
                draw((x, b), (x, y));
            }
            Tool::Arrow => {
                let (dx, dy) = (a - x, b - y);
                let length = dx.hypot(dy);
                if length < 1. {
                    return;
                }
                let scale = (width * 5. / length).min(0.5);
                draw((x, y), (a, b));
                for factor in [-0.5, 0.5] {
                    draw(
                        (a, b),
                        (
                            a - scale * (dx + dy * factor),
                            b - scale * (dy - dx * factor),
                        ),
                    );
                }
            }
        }
    }
}

pub(super) fn lines(marks: &[Mark], size: (u32, u32), mut draw: impl FnMut(Mark, f32, u32)) {
    let width = (size.0.max(size.1) as f32 / 300.).clamp(2., 18.);
    for &mark in marks {
        if mark.visible() {
            draw(mark, width * 1.6, PAPER);
            draw(mark, width, CRIMSON);
        }
    }
}

pub(super) fn apply(image: &mut RgbaImage, marks: &[Mark]) {
    lines(marks, image.dimensions(), |mark, width, color| {
        let [_, r, g, b] = color.to_be_bytes();
        let ink = Rgba([r, g, b, 255]);
        mark.segments(width, |a, b| segment(image, ink, width / 2., a, b));
    });
}

// Scan the narrow axis of a vertical or horizontal strip. A diagonal across
// a large screenshot never requires a visit to every pixel in its bounds.
fn segment(image: &mut RgbaImage, ink: Rgba<u8>, radius: f32, from: (f32, f32), to: (f32, f32)) {
    let (a, b) = (to.0 - from.0, to.1 - from.1);
    let flip = b.abs() > a.abs();
    let (width, height) = image.dimensions();
    let ((x, y), (dx, dy), max, side) = if flip {
        ((from.1, from.0), (b, a), height, width)
    } else {
        (from, (a, b), width, height)
    };
    let length2 = (dx * dx + dy * dy).max(f32::EPSILON);
    let lo = (x.min(x + dx) - radius).max(0.) as u32;
    let hi = ((x.max(x + dx) + radius).ceil() as u32).min(max);
    for column in lo..hi {
        let u = column as f32 + 0.5 - x;
        let center = y + if dx == 0. {
            0.
        } else {
            (u / dx).clamp(0., 1.) * dy
        };
        let lo = (center - 2. * radius).max(0.) as u32;
        let hi = ((center + 2. * radius).ceil() as u32).min(side);
        for row in lo..hi {
            let v = row as f32 + 0.5 - y;
            let nearest = ((u * dx + v * dy) / length2).clamp(0., 1.);
            let (du, dv) = (u - dx * nearest, v - dy * nearest);
            if du * du + dv * dv <= radius * radius {
                let (ix, iy) = if flip { (row, column) } else { (column, row) };
                image.put_pixel(ix, iy, ink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_clip_at_edges_and_leave_the_other_pixels_alone() {
        let mut image = RgbaImage::new(220, 130);
        let marks = [
            Mark {
                tool: Tool::Box,
                from: (180., 64.),
                to: (0., 0.),
            },
            Mark {
                tool: Tool::Arrow,
                from: (219., 129.),
                to: (208., 16.),
            },
            Mark {
                tool: Tool::Arrow,
                from: (0., 70.),
                to: (192., 118.),
            },
        ];
        apply(&mut image, &marks);
        let red = Rgba([232, 35, 70, 255]);
        for (x, y) in [(0, 0), (179, 16), (12, 64), (218, 128), (208, 16), (96, 94)] {
            assert_eq!(image[(x, y)], red, "at {x} {y}");
        }
        assert_eq!(image[(92, 26)], Rgba([0; 4]));
    }
}
