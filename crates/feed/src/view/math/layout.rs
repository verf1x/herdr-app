//! All positions are relative to the surrounding alphabetic baseline.
//! Measure the actual system glyphs, including fallback fonts for operators.
use super::parse::Expression;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Hsla, IntoElement, PathBuilder, Role, ShapedLine, TextAlign, TextStyle, Window,
    canvas, div, fill, point, px, size,
};

struct Piece {
    x: f32,
    y: f32,
    kind: Kind,
}
enum Kind {
    Text(Box<ShapedLine>),
    Rule { width: f32, thickness: f32 },
    Radical { height: f32, scale: f32 },
}

#[derive(Default)]
pub(super) struct Layout {
    pub width: f32,
    pub above: f32,
    below: f32,
    pieces: Vec<Piece>,
}

impl Layout {
    fn insert(&mut self, child: Self, x: f32, y: f32) {
        self.width = self.width.max(x + child.width);
        self.above = self.above.max(child.above - y);
        self.below = self.below.max(child.below + y);
        self.pieces.extend(child.pieces.into_iter().map(|mut p| {
            p.x += x;
            p.y += y;
            p
        }));
    }

    fn rule(&mut self, x: f32, y: f32, thickness: f32) {
        self.pieces.push(Piece {
            x,
            y,
            kind: Kind::Rule {
                width: self.width - x,
                thickness,
            },
        });
    }

    pub fn new(expr: &Expression, style: &TextStyle, em: f32, window: &Window) -> Self {
        let em = em.max(8.);
        let mut line = Self::default();
        match expr {
            Expression::Word(word) => {
                let mut run = style.to_run(word.len());
                run.font.family = crate::look::sans();
                let shaped =
                    window
                        .text_system()
                        .shape_line(word.clone().into(), px(em), &[run], None);
                line.width = f32::from(shaped.width());
                line.above = f32::from(shaped.ascent);
                line.below = f32::from(shaped.descent);
                line.pieces.push(Piece {
                    x: 0.,
                    y: -line.above,
                    kind: Kind::Text(Box::new(shaped)),
                });
            }
            Expression::Row(children) => {
                for child in children {
                    line.insert(Self::new(child, style, em, window), line.width, 0.);
                }
            }
            Expression::Fraction(top, bottom) => {
                let top = Self::new(top, style, em * 0.84, window);
                let bottom = Self::new(bottom, style, em * 0.84, window);
                line.width = top.width.max(bottom.width) + 0.34 * em;
                let axis = -0.27 * em;
                let gap = 0.15 * em;
                let (x, y) = ((line.width - top.width) / 2., axis - gap - top.below);
                line.insert(top, x, y);
                let (x, y) = ((line.width - bottom.width) / 2., axis + gap + bottom.above);
                line.insert(bottom, x, y);
                line.rule(0., axis, (em * 0.056).max(1.));
                line.width += 0.08 * em;
            }
            Expression::Root(body) | Expression::Bar(body) => {
                let radical = matches!(expr, Expression::Root(_));
                let body = Self::new(body, style, em, window);
                let sign = if radical { 0.72 * em } else { 0. };
                line.insert(body, sign + 0.07 * em, 0.);
                line.width += 0.08 * em;
                line.above += em * 0.18;
                let y = -line.above + 0.04 * em;
                line.rule(sign, y, (em * 0.056).max(1.));
                if radical {
                    line.pieces.push(Piece {
                        x: 0.,
                        y,
                        kind: Kind::Radical {
                            height: line.below - y,
                            scale: em,
                        },
                    });
                }
                line.width += 0.06 * em;
            }
            Expression::Scripts { main, above, below } => {
                let body = Self::new(main, style, em, window);
                let x = body.width + 0.04 * em;
                let mut down = (body.below + 0.12 * em).max(em * 0.33);
                let up = (-body.above + 0.36 * em).min(-em * 0.54);
                line.insert(body, 0., 0.);
                let mut floor = None;
                if let Some(upper) = above {
                    let upper = Self::new(upper, style, em * 0.72, window);
                    let y = up.min(-0.15 * em - upper.below);
                    floor = Some(y + upper.below + em * 0.12);
                    line.insert(upper, x, y);
                }
                if let Some(lower) = below {
                    let lower = Self::new(lower, style, em * 0.72, window);
                    if let Some(floor) = floor {
                        down = down.max(floor + lower.above)
                    }
                    line.insert(lower, x, down);
                }
                line.width += em * 0.06;
            }
        }
        line
    }

    pub fn draw(
        self,
        color: Hsla,
        raw: String,
        display: bool,
        pos: usize,
    ) -> impl IntoElement + use<> {
        let w = px(self.width.ceil());
        let h = px((self.above + self.below).ceil());
        let glyphs = canvas(
            |_, _, _| (),
            move |area, _, window, cx: &mut App| {
                let origin = area.origin + point(px(0.), px(self.above));
                for piece in self.pieces {
                    let at = origin + point(px(piece.x), px(piece.y));
                    match piece.kind {
                        Kind::Text(row) => {
                            let _ = row.paint(
                                at,
                                row.ascent + row.descent,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                        Kind::Rule { width, thickness } => {
                            window.paint_quad(fill(
                                Bounds::new(at, size(px(width), px(thickness))),
                                color,
                            ));
                        }
                        Kind::Radical { height, scale } => {
                            let p = |x: f32, y: f32| at + point(px(x * scale), px(y));
                            let mut path = PathBuilder::stroke(px((scale * 0.065).max(1.)));
                            path.move_to(p(0.03, height * 0.60));
                            path.line_to(p(0.19, height * 0.54));
                            path.line_to(p(0.39, height * 0.91));
                            path.line_to(p(0.72, 0.));
                            path.line_to(p(0.78, 0.));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color)
                            }
                        }
                    }
                }
            },
        );
        div()
            .id(("typeset", pos))
            .debug_selector(|| {
                if display {
                    "display-math".into()
                } else {
                    "inline-math".into()
                }
            })
            .role(Role::Math)
            .aria_label(raw)
            .w(w)
            .h(h)
            .flex_none()
            .child(glyphs.size_full())
    }
}
