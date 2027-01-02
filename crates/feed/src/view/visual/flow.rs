//! Node sizing, neighbour order and styling follow spec.js and visual.js,
//! KirillSachkov/herdr-kit@2566b4ce7b71f0618f932f6798fbb02423a8b470
//! (MIT, licenses/herdr-kit-MIT.txt). Lines use orthogonal paths here.
use super::*;
use gpui::{PathBuilder, point};

struct Link {
    from: usize,
    to: usize,
    label: String,
}
#[derive(Clone, Copy, Debug)]
struct BoxAt {
    x: f32,
    y: f32,
    w: f32,
}
struct Map {
    links: Vec<Link>,
    boxes: Vec<BoxAt>,
    height: f32,
    across: bool,
    gap: f32,
}
fn name(v: &Value, key: &str, other: &str) -> String {
    text(v.get(key).or_else(|| v.get(other)).unwrap_or(v))
}
fn visit(i: usize, links: &[Link], marks: &mut [u8], order: &mut Vec<usize>) {
    if marks[i] != 0 {
        return;
    }
    marks[i] = 1;
    for link in links.iter().filter(|e| e.from == i) {
        visit(link.to, links, marks, order)
    }
    marks[i] = 2;
    order.push(i);
}
fn layout(d: &Value, width: f32) -> Result<Map, String> {
    let nodes = list(&d["nodes"]);
    let mut ids = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let id = name(node, "id", "title");
        if ids.insert(id.clone(), i).is_some() {
            return Err(format!("{} {id}", tr::REPEATED_NODE.get()));
        }
    }
    let mut links = vec![];
    let find = |key: String| {
        ids.get(&key)
            .copied()
            .ok_or_else(|| format!("{} {key}", tr::UNKNOWN_NODE.get()))
    };
    for edge in list(&d["edges"]) {
        let get = |i: usize, k: &str| text(if edge.is_array() { &edge[i] } else { &edge[k] });
        let from = find(get(0, "from"))?;
        let to = find(get(1, "to"))?;
        if from != to {
            links.push(Link {
                from,
                to,
                label: get(2, "label"),
            })
        }
    }
    let n = nodes.len();
    let mut marks = vec![0; n];
    let mut order = vec![];
    for i in 0..n {
        visit(i, &links, &mut marks, &mut order)
    }
    let mut levels = vec![0; n];
    for &i in order.iter().rev() {
        marks[i] = 3;
        for e in links.iter().filter(|e| e.from == i && marks[e.to] != 3) {
            levels[e.to] = levels[e.to].max(levels[i] + 1)
        }
    }
    let count = levels.iter().copied().max().unwrap_or(0) + 1;
    let mut groups = vec![vec![]; count];
    let mut near = vec![vec![]; n];
    let mut position = vec![0.; n];
    for (i, &level) in levels.iter().enumerate() {
        position[i] = groups[level].len() as f32;
        groups[level].push(i);
    }
    for e in &links {
        near[e.from].push(e.to);
        near[e.to].push(e.from);
    }
    // Move neighbours into line, preserving input order for ties.
    for pass in 0..4 {
        if pass % 2 == 1 {
            groups.reverse()
        }
        for g in &mut groups {
            let at = |i: usize| {
                let other = &near[i];
                if other.is_empty() {
                    position[i]
                } else {
                    other.iter().map(|&j| position[j]).sum::<f32>() / other.len() as f32
                }
            };
            g.sort_by(|&a, &b| at(a).total_cmp(&at(b)));
            for (p, &i) in g.iter().enumerate() {
                position[i] = p as f32
            }
        }
        if pass % 2 == 1 {
            groups.reverse()
        }
    }
    let room = links
        .iter()
        .map(|e| e.label.chars().count() as f32 * 6.6 + 20.)
        .fold(44., f32::max)
        .min(110.);
    let per = (width - (count - 1) as f32 * room) / count as f32;
    let across = count > 1 && per >= 118.;
    let mut boxes = vec![
        BoxAt {
            x: 0.,
            y: 0.,
            w: 0.
        };
        n
    ];
    let mut height = 0f32;
    let gap;
    if across {
        let w = per.min(190.);
        gap = room
            .max(90.)
            .min((width - w * count as f32) / (count - 1) as f32);
        let x = (width - w * count as f32 - gap * (count - 1) as f32).max(0.) / 2.;
        height = groups.iter().map(|g| g.len()).max().unwrap_or(1) as f32 * 60. - 14.;
        for (i, group) in groups.iter().enumerate() {
            let y = (height + 14. - group.len() as f32 * 60.) / 2.;
            for (j, &node) in group.iter().enumerate() {
                boxes[node] = BoxAt {
                    x: x + i as f32 * (w + gap),
                    y: y + j as f32 * 60.,
                    w,
                };
            }
        }
        if links
            .iter()
            .any(|e| levels[e.from].abs_diff(levels[e.to]) > 1)
        {
            height += 26.;
        }
    } else {
        gap = 36.;
        let cols = ((width / 132.).floor() as usize).max(1);
        for group in &groups {
            for row in group.chunks(cols) {
                let w = (width / row.len() as f32 - 14.).clamp(1., 190.);
                let x = (width - (w + 14.) * row.len() as f32) / 2. + 7.;
                for (j, &node) in row.iter().enumerate() {
                    boxes[node] = BoxAt {
                        x: x + j as f32 * (w + 14.),
                        y: height,
                        w,
                    };
                }
                height += 46. + gap;
            }
        }
        height = (height - gap).max(0.);
    }
    Ok(Map {
        boxes,
        links,
        height,
        across,
        gap,
    })
}

type Point = (f32, f32);

struct Route {
    points: Vec<Point>,
    label: Point,
}

impl Map {
    // Use the same coordinates along a row and down a column. A long
    // edge goes round the intermediate boxes in the reserved margin.
    fn route(&self, e: &Link) -> Route {
        let axes = |b: &BoxAt| {
            if self.across {
                (b.x, b.y + 23., b.w)
            } else {
                (b.y, b.x + b.w / 2., 46.)
            }
        };
        let (a, y, w) = axes(&self.boxes[e.from]);
        let (z, v, h) = axes(&self.boxes[e.to]);
        let turn = |x, y| if self.across { (x, y) } else { (y, x) };
        let (start, end, sign) = if z > a {
            (a + w, z, 1.)
        } else {
            (a, z + h, -1.)
        };
        let x = turn(start, y);
        let t = turn(end, v);
        let mut points = vec![x];
        let label = if (end - start).abs() <= self.gap + 0.1 {
            let mid = (start + end) * 0.5;
            points.extend([turn(mid, y), turn(mid, v)]);
            turn(mid, (y + v) * 0.5)
        } else {
            let first = start + sign * self.gap * 0.32;
            let last = end - sign * self.gap * 0.32;
            let side = if self.across { self.height - 11. } else { 2. };
            points.extend([
                turn(first, y),
                turn(first, side),
                turn(last, side),
                turn(last, v),
            ]);
            if self.across {
                turn((first + last) / 2., side)
            } else {
                // Keep the label on the branch that skips rows,
                // away from a direct arrow to the following box.
                turn(first, (side + y) * 0.5)
            }
        };
        points.extend([
            t,
            turn(end - 5. * sign, v - 4.),
            t,
            turn(end - 5. * sign, v + 4.),
        ]);
        Route { points, label }
    }
}
impl Ui<'_> {
    pub(super) fn flow(self, b: &Block, state: &State, cx: &mut Context<Feed>) -> Div {
        let g = match layout(&b.data, self.width) {
            Ok(g) => g,
            Err(why) => return self.error(b.id, &why, cx),
        };
        let nodes = list(&b.data["nodes"]);
        let l = self.look;
        let mut close = HashSet::new();
        let mut paths = Vec::new();
        let mut labels = Vec::new();
        let mut room = div().relative().w_full().h(px(g.height));
        for e in &g.links {
            let lit = state.selected == Some(e.from) || state.selected == Some(e.to);
            if lit {
                close.extend([e.from, e.to]);
            }
            let Route {
                points,
                label: (x, y),
            } = g.route(e);
            if !e.label.is_empty() && (state.selected.is_none() || lit) {
                let w = if g.across {
                    g.gap - 4.
                } else {
                    120f32.min(self.width)
                };
                labels.push(
                    div()
                        .absolute()
                        .left(px((x - w / 2.).clamp(0., (self.width - w).max(0.))))
                        .top(px(y - 8.))
                        .w(px(w))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .max_w_full()
                                .px(px(4.))
                                .rounded(px(4.))
                                .bg(l.back)
                                .text_size(px(11.))
                                .line_height(px(15.))
                                .text_color(if lit { l.text } else { l.dim })
                                .truncate()
                                .debug_selector(|| format!("edge: {}", e.label))
                                .child(e.label.clone()),
                        ),
                );
            }
            let color = if lit {
                hue(l, 0)
            } else if state.selected.is_none() {
                l.dim
            } else {
                l.border
            };
            paths.push((points, color, lit));
        }
        paths.sort_by_key(|&(_, _, lit)| lit);
        room = room.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (points, color, lit) in paths {
                        let mut path = PathBuilder::stroke(px(if lit { 2. } else { 1.5 }));
                        for (i, (x, y)) in points.into_iter().enumerate() {
                            let at = bounds.origin + point(px(x), px(y));
                            if i == 0 {
                                path.move_to(at)
                            } else {
                                path.line_to(at)
                            }
                        }
                        if let Ok(p) = path.build() {
                            window.paint_path(p, color)
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        for (i, node) in nodes.iter().enumerate() {
            let p = &g.boxes[i];
            let active = state.selected == Some(i);
            let label = name(node, "title", "id");
            let dim = state.selected.is_some() && !active && !close.contains(&i);
            let dot = match node["status"].as_str() {
                Some("done") => Some(l.good),
                Some("bad") => Some(l.bad),
                Some("now") => Some(l.works),
                Some("todo") => Some(l.dim),
                _ => None,
            };
            let note = text(&node["note"]);
            let words = col()
                .gap_0()
                .debug_selector(|| format!("flow: {label} {dim}"))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label.clone()),
                )
                .when(!note.is_empty(), |d| {
                    d.child(
                        small(l)
                            .truncate()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .child(note),
                    )
                });
            room = room.child(
                row()
                    .id(self.id(b.id, i))
                    .debug_selector(|| format!("visual: {label}"))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .absolute()
                    .left(px(p.x))
                    .top(px(p.y))
                    .w(px(p.w))
                    .h(px(46.))
                    .px(px(9.))
                    .justify_center()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if active { hue(l, 0) } else { l.focus })
                    .bg(l.raised)
                    .hover(|s| s.border_color(if active { hue(l, 0) } else { l.dim }))
                    .tooltip(says(label))
                    .when(dim, |d| d.opacity(0.45))
                    .on_click(self.change(b.id, move |s| s.selected = (!active).then_some(i), cx))
                    .children(dot.map(|c| div().flex_none().size(px(7.)).rounded_full().bg(c)))
                    .child(words),
            );
        }
        let mut out = col().gap(px(10.)).child(room.children(labels));
        if let Some(i) = state.selected
            && let Some(s) = nodes.get(i).and_then(|n| n["text"].as_str())
        {
            out = out.child(
                col()
                    .pl(px(11.))
                    .border_l_2()
                    .border_color(hue(l, 0))
                    .gap(px(3.))
                    .debug_selector(|| format!("node: {i}"))
                    .child(title(name(&nodes[i], "title", "id")))
                    .child(self.prose(self.id(b.id, "description"), s.into(), cx)),
            );
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn long_arrows_and_back_links_stay_outside_every_box() {
        let cases = [
            json!({"nodes":["a","b","c","d","e"],
                "edges":[["a","b"],["b","c"],["c","a"],["a","d"],["d","e"],["a","e","skip"]]}),
            json!({"nodes":["a","b","c","d","e","f","g"],
                "edges":[["a","b"],["a","c"],["a","d"],["a","e"],["a","f"],["a","g"],["b","g"],["c","g"],["d","g"],["e","g"],["f","g"],["g","a"]]}),
        ];
        for d in &cases {
            for w in [140., 210., 320., 420., 500., 630., 880.] {
                let g = layout(d, w).unwrap();
                for e in &g.links {
                    let path = g.route(e);
                    if !g.across && e.label == "skip" && g.boxes[e.to].y - g.boxes[e.from].y > 82. {
                        let p = &g.boxes[e.from];
                        assert!(path.label.0 < p.x + p.w / 2. - 20.);
                    }
                    for pair in path.points.windows(2).take(path.points.len() - 4) {
                        let [(x, y), (u, v)] = [pair[0], pair[1]];
                        assert!((0.0..=w).contains(&x) && (0.0..=g.height).contains(&y));
                        for p in &g.boxes {
                            let away = x.max(u) <= p.x + 0.01
                                || x.min(u) >= p.x + p.w - 0.01
                                || y.max(v) <= p.y + 0.01
                                || y.min(v) >= p.y + 46. - 0.01;
                            assert!(away, "{w} {pair:?} crossed {p:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn directed_cycles_keep_a_back_link_and_fit_the_column() {
        let d = json!({"nodes":["a","b","c","d","e"],"edges":[["a","b"],["b","c"],["c","a"],["a","d"],["d","e"],["a","e"],["a","a"]]});
        for w in [190., 320., 700.] {
            let g = layout(&d, w).unwrap();
            assert_eq!(g.links.len(), 6);
            if w == 700. {
                assert!(g.across && g.boxes[2].x > g.boxes[1].x && g.boxes[1].x > g.boxes[0].x)
            }
            for (i, p) in g.boxes.iter().enumerate() {
                assert!(p.x >= 0. && p.x + p.w <= w && p.y + 46. <= g.height);
                for q in &g.boxes[i + 1..] {
                    assert!(p.x + p.w <= q.x || q.x + q.w <= p.x || (p.y - q.y).abs() >= 46.)
                }
            }
        }
        for d in [
            json!({"nodes":["bad","bad"]}),
            json!({"nodes":["a"],"edges":[["a","bad"]]}),
        ] {
            assert!(layout(&d, 500.).err().unwrap().contains("bad"))
        }
    }
}
