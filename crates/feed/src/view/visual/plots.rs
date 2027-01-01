//! Plot marks go to one canvas. Only labels, buttons and the active tooltip
//! participate in text layout, regardless of the number of samples.
mod bars;
use super::*;
use gpui::{Bounds, MouseMoveEvent, PathBuilder, fill, point};
use spec::chart::{self, Chart, Scale};
use std::cell::Cell;
use std::rc::Rc;

type Point = (f32, f32);
mod ink;
use ink::Ink;
pub(super) use ink::Shapes;

fn spans(d: &Chart, visible: &[usize], stack: bool) -> Vec<Vec<Option<(f64, f64)>>> {
    let mut positive = vec![0.; d.labels.len()];
    let mut negative = positive.clone();
    visible
        .iter()
        .map(|&n| {
            d.series[n]
                .values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let v = (*v)?;
                    let base = if v < 0. {
                        &mut negative[i]
                    } else {
                        &mut positive[i]
                    };
                    let from = *base;
                    if stack {
                        *base += v
                    }
                    Some((from, from + v))
                })
                .collect()
        })
        .collect()
}
/// The full samples remain available to hit testing and table export.
/// Reduce each continuous run separately, keeping both ends even if flat.
fn envelope(
    series: &[Option<(f64, f64)>],
    run: std::ops::Range<usize>,
    lines: usize,
) -> Vec<usize> {
    let budget = (640 / lines.max(1)).max(80);
    if series.len() <= budget || run.len() <= 2 {
        return run.collect();
    }
    let stride = series.len().div_ceil((budget - 2) / 2);
    let mut keep = Vec::with_capacity(budget.min(run.len()));
    keep.push(run.start);
    for a in (run.start + 1..run.end - 1).step_by(stride) {
        let (mut lo, mut hi) = (a, a);
        for i in a + 1..(a + stride).min(run.end - 1) {
            let v = series[i].unwrap().1;
            if v < series[lo].unwrap().1 {
                lo = i
            }
            if v > series[hi].unwrap().1 {
                hi = i
            }
        }
        keep.push(lo.min(hi));
        if hi != lo {
            keep.push(lo.max(hi))
        }
    }
    keep.push(run.end - 1);
    keep
}

fn nearest(points: &[Point], x: f32, y: f32, scatter: bool) -> Option<usize> {
    let mut best = if scatter { 26. * 26. } else { f32::INFINITY };
    let mut at = None;
    for (i, &(px, py)) in points.iter().enumerate() {
        let d = (px - x).powi(2) + if scatter { (py - y).powi(2) } else { 0. };
        if d <= best {
            best = d;
            at = Some(i)
        }
    }
    at
}
fn tick(x: f32, y: f32, w: f32, l: Look, label: String) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .text_color(l.dim)
        .text_size(px(11.))
        .line_height(px(15.))
        .truncate()
        .debug_selector(|| format!("tick: {label}"))
        .child(label)
}
fn labels(foot: Vec<(f32, String)>, w: f32, y: f32, l: Look) -> Vec<Div> {
    let widest = foot
        .iter()
        .map(|(_, s)| s.chars().count())
        .max()
        .unwrap_or(0) as f32;
    let width = (widest * 7. + 14.).min(w);
    let fit = (w / width).floor().max(1.) as usize;
    let step = foot.len().div_ceil(fit).max(1);
    let mut end = 0.;
    foot.into_iter()
        .step_by(step)
        .filter_map(|(x, label)| {
            let left = (x - width / 2.).clamp(0., w - width);
            if left < end {
                return None;
            }
            end = left + width;
            Some(tick(left, y, width, l, label).text_center())
        })
        .collect()
}
fn tip(l: Look, x: f32, w: f32, title: String, rows: Vec<(Hsla, String)>) -> Div {
    let width = (w * 0.52).min(235.);
    col()
        .absolute()
        .left(px(if x < w / 2. {
            (x + 10.).min(w - width)
        } else {
            (x - width - 10.).max(0.)
        }))
        .top(px(3.))
        .w(px(width))
        .bg(l.over)
        .border_1()
        .border_color(l.border)
        .rounded(px(8.))
        .shadow_md()
        .p(px(8.))
        .gap(px(2.))
        .text_size(px(12.))
        .debug_selector(|| format!("tip: {title}"))
        .child(div().truncate().text_color(l.dim).child(title))
        .children(rows.into_iter().map(|(color, value)| {
            row()
                .child(div().size(px(7.)).rounded_full().bg(color))
                .child(
                    div()
                        .truncate()
                        .debug_selector(|| format!("tip row: {value}"))
                        .child(value),
                )
        }))
}

impl Ui<'_> {
    fn plot(
        self,
        id: usize,
        ink: Ink,
        hit: impl Fn(f32, f32) -> Option<usize> + 'static,
        cx: &Context<Feed>,
    ) -> Stateful<Div> {
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let painted = bounds.clone();
        let shapes = self.entry.shapes.clone();
        let k = self.key.to_owned();
        let leave = k.clone();
        div()
            .id(self.id(id, "plot"))
            .debug_selector(|| format!("plot: {id}"))
            .relative()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        painted.set(b);
                        ink.paint(id, &mut shapes.borrow_mut(), b, window)
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_move(cx.listener(move |feed, e: &MouseMoveEvent, _, cx| {
                let p = e.position - bounds.get().origin;
                let hovered = hit(f32::from(p.x), f32::from(p.y));
                feed.hover_plot(&k, id, hovered, cx)
            }))
            .on_hover(cx.listener(move |feed, inside: &bool, _, cx| {
                if !inside {
                    feed.hover_plot(&leave, id, None, cx)
                }
            }))
    }

    pub(super) fn chart(self, b: &Block, state: &State, cx: &mut Context<Feed>) -> Div {
        let Some(d) = &b.chart else { return div() };
        let l = self.look;
        let id = b.id;
        let mut legend = row().flex_wrap();
        let mut visible = vec![];
        for (n, s) in d.series.iter().enumerate() {
            let on = !state.hidden.contains(&n);
            if on {
                visible.push(n)
            }
            if d.series.len() == 1 || state.table {
                continue;
            }
            let name = if s.name.is_empty() {
                format!("{} {}", tr::SERIES.get(), n + 1)
            } else {
                s.name.clone()
            };
            let total = d.series.len();
            legend = legend.child(
                row()
                    .id(self.id(id, format!("legend{n}")))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(name.clone())
                    .aria_selected(on)
                    .rounded(px(6.))
                    .hover(|style| style.bg(l.hover))
                    .px(px(6.))
                    .py(px(3.))
                    .debug_selector(|| format!("series: {name} {on}"))
                    .child(
                        div()
                            .size(px(9.))
                            .rounded(px(2.5))
                            .bg(hue(l, n))
                            .when(b.data["kind"] == "line", |d| {
                                d.w(px(12.)).h(px(3.)).rounded(px(2.))
                            })
                            .when(b.data["kind"] == "scatter", |d| d.rounded_full()),
                    )
                    .child(small(l).child(name))
                    .when(!on, |d| d.opacity(0.45))
                    .on_click(self.change(
                        id,
                        move |s| {
                            s.hover = None;
                            if !s.hidden.remove(&n) && s.hidden.len() + 1 < total {
                                s.hidden.insert(n);
                            }
                        },
                        cx,
                    )),
            );
        }
        let label = if state.table {
            tr::CHART.get()
        } else {
            tr::TABLE.get()
        };
        let (glyph, tip) = if state.table {
            ("undo-2", tr::SHOW_THE_CHART.get())
        } else {
            ("list", tr::SHOW_AS_A_TABLE.get())
        };
        let switch = button(self.id(id, "view"), glyph, tip, l)
            .debug_selector(|| format!("visual: {label}"))
            .on_click(self.change(
                id,
                |s| {
                    s.hover = None;
                    s.table = !s.table
                },
                cx,
            ));
        let key = self.key.to_owned();
        let copy = self.feed.copy_button(
            format!("{key}-{id}-table").into(),
            tr::COPY_AS_TABLE.get(),
            l,
            cx,
            move |f| {
                let cache = f.visuals.borrow();
                fn find(blocks: &[Rc<Block>], id: usize) -> Option<&Block> {
                    blocks.iter().find_map(|b| {
                        if b.id == id {
                            Some(b.as_ref())
                        } else {
                            b.nested.iter().find_map(|group| find(group, id))
                        }
                    })
                }
                cache
                    .get(&key)
                    .and_then(|e| e.scene.as_ref().ok())
                    .and_then(|s| find(&s.body, id))
                    .and_then(|b| b.chart.as_ref().map(|d| chart::markdown(&d.table(&b.data))))
                    .unwrap_or_default()
            },
        );
        let unit = text(&b.data["unit"]);
        let mut caption = text(&b.data["title"]);
        if caption.is_empty()
            && let [only] = d.series.as_slice()
        {
            caption = only.name.clone();
        }
        if unit.chars().count() > 1 {
            if !caption.is_empty() {
                caption.push_str(", ");
            }
            caption.push_str(&unit);
        }
        let tools = row()
            .gap(px(1.))
            .flex_none()
            .opacity(0.)
            .group_hover("visual-plot", |s| s.opacity(1.))
            .child(switch)
            .child(copy);
        let head = row()
            .min_h(px(24.))
            .gap(px(12.))
            .when(!caption.is_empty(), |r| {
                r.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(l.muted)
                        .debug_selector(|| format!("caption: {caption}"))
                        .child(caption),
                )
            })
            .child(legend.flex_1())
            .child(tools);
        let plot = if state.table {
            self.table(id, &d.table(&b.data), state, cx)
        } else if b.data["kind"] == "rows" {
            self.horizontal(b, d, &visible, state, cx)
        } else {
            self.curves(b, d, &visible, state, cx)
        };
        col()
            .group("visual-plot")
            .gap(px(6.))
            .child(head)
            .child(plot)
    }
    fn curves(
        self,
        b: &Block,
        d: &Chart,
        visible: &[usize],
        state: &State,
        cx: &Context<Feed>,
    ) -> Div {
        let data = &b.data;
        let l = self.look;
        let unit = text(&data["unit"]);
        let kind = text(&data["kind"]);
        let (bar, area, scatter) = (kind == "bar", kind == "area", kind == "scatter");
        let stack = (bar || area) && data["stack"] == true;
        let h = number(&data["height"]).unwrap_or(200.).clamp(120., 360.) as f32;
        let left = (self.width * 0.26).min(66.);
        let w = (self.width - left - 6.).max(1.);
        let marks: Vec<_> = list(&data["lines"])
            .iter()
            .filter_map(|m| Some((number(&m["at"])?, text(&m["label"]))))
            .collect();
        let bands = spans(d, visible, stack);
        let dots: Vec<_> = d
            .dots
            .iter()
            .filter(|p| visible.contains(&p.series))
            .collect();
        let values = bands
            .iter()
            .flatten()
            .flatten()
            .map(|v| v.1)
            .chain(dots.iter().map(|p| p.y))
            .chain(marks.iter().map(|m| m.0));
        let sy = Scale::new(values, area || bar);
        let sx = Scale::new(dots.iter().map(|p| p.x), false);
        let y = |v| h * (1. - sy.at(v));
        let band = w / d.labels.len().max(1) as f32;
        let x = |i: usize| {
            if bar {
                (i as f32 + 0.5) * band
            } else {
                d.positions[i] as f32 * w
            }
        };
        let mut ink = Ink::default();
        let mut chart = div().relative().w_full().h(px(h + 34.)).pt(px(8.));
        for &v in &sy.ticks {
            ink.path(
                vec![(0., y(v)), (w, y(v))],
                1.,
                if v == 0. { l.dim } else { l.border },
            );
            chart = chart
                .child(tick(0., y(v), left - 6., l, format_number(v, &unit, true)).text_right());
        }
        let points: Vec<Point> = if scatter {
            dots.iter().map(|p| (sx.at(p.x) * w, y(p.y))).collect()
        } else {
            (0..d.labels.len()).map(|i| (x(i), 0.)).collect()
        };
        let hovered = state.hover.filter(|i| *i < points.len());
        if let Some(i) = hovered
            && !scatter
        {
            if bar {
                ink.rect((x(i) - band / 2., 0.), (band, h), 3., l.hover)
            } else {
                // The crosshair moves independently of every series.
                ink.rect((x(i) - 0.5, 0.), (1., h), 0., l.dim)
            }
        }
        let mut foot = if scatter {
            sx.ticks
                .iter()
                .map(|&v| (sx.at(v) * w, format_number(v, "", true)))
                .collect()
        } else {
            d.labels
                .iter()
                .enumerate()
                .map(|(i, s)| (x(i), s.clone()))
                .collect::<Vec<_>>()
        };
        if scatter {
            for &series in visible {
                let cloud = points
                    .iter()
                    .zip(&dots)
                    .filter_map(|(pt, p)| (p.series == series).then_some(*pt))
                    .collect();
                ink.series(cloud, hue(l, series));
            }
            if let Some(i) = hovered {
                let (x, y) = points[i];
                ink.dot(x, y, 5.5, hue(l, dots[i].series));
            }
        }
        for (j, series) in bands.iter().enumerate() {
            let color = hue(l, visible[j]);
            if bar {
                let slots = if stack { 1 } else { visible.len() };
                let width = band * 0.78 / slots as f32;
                for (i, s) in series.iter().enumerate() {
                    if let Some((a, z)) = *s {
                        let at = x(i) - band * 0.39 + if stack { 0. } else { j as f32 * width };
                        // Inner ends of a stacked column meet without a
                        // gap, including when both signs share one label.
                        let outer = !stack
                            || !bands[j + 1..].iter().any(|tail| {
                                tail[i].is_some_and(|(lo, hi)| hi != lo && (hi > lo) == (z > a))
                            });
                        ink.bar(at, width * 0.96, y(a), y(z), outer, color);
                    }
                }
            } else {
                let mut start = 0;
                while start < series.len() {
                    if series[start].is_none() {
                        start += 1;
                        continue;
                    }
                    let end = start + series[start..].iter().take_while(|v| v.is_some()).count();
                    let kept = envelope(series, start..end, bands.len());
                    let line: Vec<_> = kept
                        .iter()
                        .map(|&i| (x(i), y(series[i].unwrap().1)))
                        .collect();
                    if line.len() == 1 {
                        ink.dot(line[0].0, line[0].1, 3., color)
                    }
                    if area {
                        let mut fill = line.clone();
                        fill.extend(kept.iter().rev().map(|&i| (x(i), y(series[i].unwrap().0))));
                        ink.path(fill, 0., color.opacity(0.22))
                    }
                    ink.path(line, 2., color);
                    start = end;
                }
                if let Some(i) = hovered
                    && let Some(Some((_, v))) = series.get(i)
                {
                    ink.dot(x(i), y(*v), 4., color)
                }
            }
        }
        for (v, _) in &marks {
            for x in (0..w as usize).step_by(10) {
                ink.path(
                    vec![(x as f32, y(*v)), ((x as f32 + 6.).min(w), y(*v))],
                    1.,
                    l.muted,
                )
            }
        }
        let hit = points.clone();
        let mut room = self
            .plot(b.id, ink, move |x, y| nearest(&hit, x, y, scatter), cx)
            .ml(px(left))
            .w(px(w))
            .h(px(h));
        for (v, name) in marks {
            room = room.child(
                tick(
                    0.,
                    y(v) + if y(v) < 20. { 3. } else { -18. },
                    w,
                    l,
                    format!("{name} {}", format_number(v, &unit, false)),
                )
                .text_right(),
            )
        }
        for (offset, _) in &mut foot {
            *offset += left
        }
        chart = chart.children(labels(foot, self.width, h + 13., l));
        if let Some(i) = hovered {
            let xname = text(&data["xname"]);
            let yname = text(&data["yname"]);
            let mut rows = vec![];
            let mut title = if scatter {
                let p = dots[i];
                rows.push((
                    hue(l, p.series),
                    format!(
                        "{xname} {} · {yname} {}",
                        format_number(p.x, "", false),
                        format_number(p.y, &unit, false)
                    ),
                ));
                if p.label.is_empty() {
                    d.series[p.series].name.clone()
                } else {
                    p.label.clone()
                }
            } else {
                let mut total = 0.;
                for &j in visible {
                    let s = &d.series[j];
                    let v = s.values[i];
                    total += v.unwrap_or_default();
                    let name = if s.name.is_empty() { &yname } else { &s.name };
                    rows.push((hue(l, j), format!("{}  {name}", num(&v.into(), &unit))));
                }
                if stack {
                    rows.push((
                        l.text,
                        format!(
                            "{}  {}",
                            format_number(total, &unit, false),
                            tr::TOTAL.get()
                        ),
                    ))
                }
                format!("{xname} {}", d.labels[i])
            };
            title = title.trim().to_owned();
            room = room.child(tip(l, points[i].0, w, title, rows));
        }
        chart.child(room)
    }
}

impl Feed {
    fn hover_plot(&self, key: &str, id: usize, value: Option<usize>, cx: &mut Context<Self>) {
        if let Some(entry) = self.visuals.borrow_mut().get_mut(key) {
            let state = entry.states.entry(id).or_default();
            if state.hover != value {
                state.hover = value;
                self.views.changed(entry.index);
                cx.notify()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visual_envelope_keeps_gaps_order_extremes_and_ends() {
        let mut line = vec![Some((0., 2.)); 400];
        for (i, v) in [(7, 100.), (8, -100.), (168, -66.), (169, 33.)] {
            line[i] = Some((0., v));
        }
        let kept = envelope(&line, 0..400, 8);
        assert!(kept.len() * 8 <= 640);
        assert!(kept.windows(2).all(|pair| pair[0] < pair[1]));
        for i in [0, 7, 8, 168, 169, 399] {
            assert!(kept.contains(&i))
        }
        assert_eq!(envelope(&line, 0..400, 1).len(), 400);
        line[141] = None;
        assert_eq!(envelope(&line, 0..141, 8).last(), Some(&140));
        assert_eq!(envelope(&line, 142..400, 8).first(), Some(&142));
        assert_eq!(envelope(&line, 200..201, 8), [200]);
    }
    #[test]
    fn visual_stacks_keep_both_signs_and_pointer_distance() {
        let src = r#"{"type":"chart","kind":"area","stack":true,"x":[0,1,4],"series":[{"values":[-1,2,null]},{"values":[-3,4,2]},{"values":[3,-2,4]}]}"#;
        let s = Spec::read(src).unwrap().scene(&Scope::new()).unwrap();
        let data = s.body[0].chart.as_ref().unwrap();
        assert_eq!(data.positions, [0., 0.25, 1.]);
        let bands = spans(data, &[0, 1, 2], true);
        assert_eq!(bands[1], [Some((-1., -4.)), Some((2., 6.)), Some((0., 2.))]);
        assert_eq!(bands[2], [Some((0., 3.)), Some((0., -2.)), Some((2., 6.))]);
        assert_eq!(spans(data, &[1, 2], true)[0][0], Some((0., -3.)));
        let points = [(10., 10.), (26., 20.)];
        assert_eq!(nearest(&points, 12., 100., true), None);
        assert_eq!(nearest(&points, 12., 100., false), Some(0));
        assert_eq!(nearest(&points, 26., 46., true), Some(1));
        assert_eq!(nearest(&points, 26., 46.1, true), None);
    }
}
