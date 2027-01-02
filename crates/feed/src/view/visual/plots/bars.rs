use super::*;

impl Ui<'_> {
    pub(in super::super) fn bars(self, b: &Block, state: &State, cx: &Context<Feed>) -> Div {
        match b.data["type"].as_str() {
            Some("heat") => self.heat(b, state, cx),
            Some("spans") => self.timeline(b),
            _ => self.share(b, state, cx),
        }
    }

    fn share(self, b: &Block, state: &State, cx: &Context<Feed>) -> Div {
        let l = self.look;
        let mut items: Vec<_> = list(&b.data["items"])
            .iter()
            .map(|s| (text(&s["label"]), number(&s["value"]).unwrap_or(0.).max(0.)))
            .collect();
        if items.len() > 8 {
            let rest = items.drain(7..).map(|p| p.1).sum();
            items.push((tr::REST.get().into(), rest))
        }
        let max = items.iter().map(|p| p.1).fold(1., f64::max);
        let sum = items.iter().map(|p| p.1 / max).sum::<f64>();
        let mut bar = row().gap(px(2.));
        let mut names = row().flex_wrap();
        let id = b.id;
        let width = (self.width - 2. * items.len() as f32).max(0.);
        for (i, (label, value)) in items.into_iter().enumerate() {
            let color = hue(l, i);
            let dim = state.part.is_some_and(|(v, _)| v != i);
            let share = if sum > 0. { value / max / sum } else { 0. };
            let hover = |name| {
                let key = self.key.to_owned();
                cx.listener(move |f, on: &bool, _, cx| {
                    let mut visuals = f.visuals.borrow_mut();
                    let Some(entry) = visuals.get_mut(&key) else {
                        return;
                    };
                    let state = entry.states.entry(id).or_default();
                    // A leave can follow the enter of the next part or
                    // its label in the very same pointer event.
                    if *on || state.part == Some((i, name)) {
                        state.part = on.then_some((i, name));
                        f.views.changed(entry.index);
                        cx.notify();
                    }
                })
            };
            if share > 0. {
                bar = bar.child(
                    div()
                        .id(self.id(id, i))
                        .debug_selector(|| format!("part: {i} {dim}"))
                        .h(px(14.))
                        .w(px((width * share as f32).max(2.)))
                        .rounded(px(4.))
                        .bg(color)
                        .when(dim, |d| d.opacity(0.45))
                        .on_hover(hover(false)),
                )
            }
            names = names.child(
                row()
                    .id(self.id(id, format!("part{i}")))
                    .debug_selector(|| format!("share: {label} {dim}"))
                    .on_hover(hover(true))
                    .when(dim, |d| d.opacity(0.45))
                    .child(div().size(px(9.)).rounded(px(2.)).bg(color))
                    .child(small(l).child(label))
                    .child(format_number((share * 1000.).round() / 10., "%", false))
                    .child(small(l).child(format_number(value, &text(&b.data["unit"]), false))),
            )
        }
        col().child(bar).child(names)
    }
    fn heat(self, b: &Block, state: &State, cx: &Context<Feed>) -> Div {
        let d = &b.data;
        let l = self.look;
        let xs = list(&d["x"]);
        let ys = list(&d["y"]);
        let (nx, ny) = (xs.len(), ys.len());
        let left = (self.width * 0.25).min(110.);
        let w = self.width - left;
        let cw = w / nx as f32;
        let ch = cw.clamp(14., 32.);
        let h = ny as f32 * ch;
        let mut ink = Ink::default();
        let at = |i: usize| number(&d["values"][i / nx][i % nx]);
        let (mut lo, mut hi) = (0f64, 0f64);
        for v in (0..nx * ny).filter_map(at) {
            lo = lo.min(v);
            hi = hi.max(v)
        }
        for i in 0..nx * ny {
            let (x, y) = ((i % nx) as f32 * cw, (i / nx) as f32 * ch);
            if state.hover == Some(i) {
                ink.rect((x, y), (cw, ch), 2., l.text)
            }
            if let Some(v) = at(i) {
                let level = (((v - lo) / (hi - lo).max(1e-9) * 7.) as usize).min(6);
                ink.rect(
                    (x + 1., y + 1.),
                    ((cw - 2.).max(0.5), ch - 2.),
                    2.,
                    hue(l, 0).opacity([0.08, 0.19, 0.31, 0.45, 0.61, 0.79, 1.][level]),
                )
            }
        }
        let mut plot = self
            .plot(
                b.id,
                ink,
                move |x, y| {
                    Some(((y / ch) as usize).min(ny - 1) * nx + ((x / cw) as usize).min(nx - 1))
                },
                cx,
            )
            .ml(px(left))
            .w(px(w))
            .h(px(h));
        if let Some(i) = state.hover.filter(|i| *i < nx * ny) {
            let label = format!("{}, {}", text(&ys[i / nx]), text(&xs[i % nx]));
            plot = plot.child(tip(
                l,
                (i % nx) as f32 * cw,
                w,
                label,
                vec![(hue(l, 0), num(&at(i).into(), &text(&d["unit"])))],
            ))
        }
        let foot = xs
            .iter()
            .enumerate()
            .map(|(i, v)| (left + (i as f32 + 0.5) * cw, text(v)))
            .collect();
        div()
            .relative()
            .h(px(h + 22.))
            .child(plot)
            .children(labels(foot, self.width, h + 3., l))
            .children(ys.iter().enumerate().map(|(i, v)| {
                tick(0., (i as f32 + 0.5) * ch - 7., left - 5., l, text(v)).text_right()
            }))
    }
    fn timeline(self, b: &Block) -> Div {
        let l = self.look;
        let unit = text(&b.data["unit"]);
        let spans: Vec<_> = list(&b.data["items"])
            .iter()
            .map(|item| {
                let from = number(&item["from"]).unwrap_or(0.);
                let to = number(&item["to"]).unwrap_or(from);
                (item, from.min(to), from.max(to))
            })
            .collect();
        let axis = Scale::new(spans.iter().flat_map(|(_, a, z)| [*a, *z]), false);
        let left = (self.width * 0.36).min(135.);
        let w = self.width - left - 5.;
        let x = |v| left + w * axis.at(v);
        let mut groups = HashMap::new();
        let mut room = col().relative().gap_0().pb(px(22.));
        for v in &axis.ticks {
            room = room.child(
                div()
                    .absolute()
                    .left(px(x(*v)))
                    .top_0()
                    .bottom(px(22.))
                    .w(px(1.))
                    .bg(l.border),
            )
        }
        let height = spans.len() as f32 * 26.;
        for (i, (item, a, z)) in spans.into_iter().enumerate() {
            let next = groups.len();
            let group = *groups.entry(text(&item["group"])).or_insert(next);
            let color = match item["status"].as_str() {
                Some("done") => l.good,
                Some("bad") => l.bad,
                Some("now") => l.works,
                Some("todo") => l.dim,
                _ => hue(l, group),
            };
            let label = text(&item["label"]);
            let tip = format!(
                "{label}\n{} – {} · {}\n{}",
                format_number(a, "", false),
                format_number(z, &unit, false),
                format_number(z - a, &unit, false),
                text(&item["note"])
            );
            room = room.child(
                row()
                    .relative()
                    .id(self.id(b.id, i))
                    .h(px(26.))
                    .debug_selector(|| format!("span: {label}"))
                    .tooltip(says(tip))
                    .hover(|s| s.bg(l.hover))
                    .child(small(l).w(px(left - 5.)).truncate().child(label))
                    .child(
                        div()
                            .absolute()
                            .left(px(x(a)))
                            .top(px(6.))
                            .h(px(14.))
                            .w(px((x(z) - x(a)).max(3.)))
                            .rounded(px(4.))
                            .bg(color),
                    ),
            )
        }
        let foot = axis
            .ticks
            .iter()
            .map(|&v| (x(v), format_number(v, &unit, true)))
            .collect();
        room.children(labels(foot, self.width, height + 3., l))
    }

    pub(super) fn horizontal(
        self,
        b: &Block,
        d: &Chart,
        visible: &[usize],
        state: &State,
        cx: &Context<Feed>,
    ) -> Div {
        let l = self.look;
        let stack = b.data["stack"] == true;
        let bands = spans(d, visible, stack);
        let axis = Scale::new(bands.iter().flatten().flatten().map(|p| p.1), true);
        let unit = text(&b.data["unit"]);
        let left = self.width * 0.3;
        let w = self.width * 0.5;
        let mut rows = col().gap(px(2.));
        for (i, label) in d
            .labels
            .iter()
            .take(if state.all { d.labels.len() } else { 12 })
            .enumerate()
        {
            let h = if stack || visible.len() == 1 {
                16.
            } else {
                visible.len() as f32 * 10.
            };
            let mut plot = div().relative().w(px(w)).h(px(h));
            let mut lines = vec![label.clone()];
            let mut total = 0.;
            for (j, &n) in visible.iter().enumerate() {
                if let Some((a, z)) = bands[j][i] {
                    let amount = z - a;
                    total += amount;
                    lines.push(format!(
                        "{}  {}",
                        d.series[n].name,
                        format_number(amount, &unit, false)
                    ));
                    plot = plot.child(
                        div()
                            .absolute()
                            .left(px(axis.at(a.min(z)) * w))
                            .top(px(if stack { 0. } else { j as f32 * 10. }))
                            .w(px(((axis.at(z) - axis.at(a)).abs() * w).max(1.)))
                            .h(px(if stack || visible.len() == 1 { 15. } else { 8. }))
                            .rounded(px(3.))
                            .bg(hue(l, n)),
                    )
                }
            }
            if stack {
                lines.push(format!(
                    "{}  {}",
                    tr::TOTAL.get(),
                    format_number(total, &unit, false)
                ))
            }
            rows = rows.child(
                row()
                    .id(self.id(b.id, i))
                    .min_h(px(24.))
                    .debug_selector(|| format!("rank: {label}"))
                    .tooltip(says(lines.join("\n")))
                    .child(small(l).w(px(left)).truncate().child(label.clone()))
                    .child(plot)
                    .when(stack || visible.len() == 1, |r| {
                        r.child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(format_number(total, &unit, false)),
                        )
                    }),
            )
        }
        rows.children(self.more(b.id, d.labels.len(), state, cx))
    }
}
