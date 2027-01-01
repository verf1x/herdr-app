use super::*;

fn field(item: &Value, name: &str) -> String {
    if item.is_string() {
        text(item)
    } else {
        text(&item[name])
    }
}

impl Ui<'_> {
    pub(super) fn more(
        self,
        id: usize,
        len: usize,
        state: &State,
        cx: &Context<Feed>,
    ) -> Option<Stateful<Div>> {
        (len > 12).then(|| {
            let label = if state.all {
                tr::COLLAPSE.get().into()
            } else {
                tr::SHOW_ALL.with(&len.to_string())
            };
            action(self.id(id, "all"), label, false, self.look).on_click(self.change(
                id,
                |s| s.all = !s.all,
                cx,
            ))
        })
    }

    pub(super) fn table(self, id: usize, d: &Value, state: &State, cx: &Context<Feed>) -> Div {
        let l = self.look;
        let columns = list(&d["columns"]);
        let mut rows: Vec<_> = list(&d["rows"]).iter().collect();
        if let Some((i, down)) = state.sort {
            rows.sort_by(|a, b| {
                let (a, b) = (&a[i], &b[i]);
                if a.is_null() || b.is_null() {
                    return a.is_null().cmp(&b.is_null());
                }
                let order = match (a.as_f64(), b.as_f64()) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    _ => text(a).cmp(&text(b)),
                };
                if down { order.reverse() } else { order }
            });
        }
        let mut header = row().gap_0().bg(l.raised);
        let mut layout = vec![];
        for (i, c) in columns.iter().enumerate() {
            let numeric = rows.iter().any(|r| r[i].is_number())
                && rows.iter().all(|r| r[i].is_number() || r[i].is_null());
            let top = if numeric && c["bar"] == true {
                rows.iter()
                    .filter_map(|r| r[i].as_f64())
                    .map(f64::abs)
                    .fold(0., f64::max)
            } else {
                0.
            };
            layout.push((numeric, top, text(&c["unit"])));
            let active = state.sort.filter(|(n, _)| *n == i);
            let next = match active {
                Some((_, down)) if down != numeric => None,
                Some((_, down)) => Some((i, !down)),
                None => Some((i, numeric)),
            };
            let arrow = active.map_or("", |(_, down)| if down { " ↓" } else { " ↑" });
            let name = field(c, "name");
            header = header.child(
                div()
                    .id(self.id(id, format!("col{i}")))
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .py(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(l.hover))
                    .truncate()
                    .debug_selector(|| format!("sort: {name}"))
                    .when(numeric, |d| d.text_right())
                    .child(name + arrow)
                    .on_click(self.change(id, move |s| s.sort = next, cx)),
            );
        }
        let mut grid = col()
            .gap_0()
            .border_1()
            .border_color(l.border)
            .rounded(px(7.))
            .overflow_hidden()
            .text_size(px(12.))
            .child(header);
        for (n, r) in rows
            .iter()
            .take(if state.all { rows.len() } else { 12 })
            .enumerate()
        {
            let mut line = row()
                .gap_0()
                .border_t_1()
                .border_color(l.border)
                .hover(|s| s.bg(l.hover));
            for (i, (right, top, unit)) in layout.iter().enumerate() {
                let name = num(&r[i], unit);
                let mut cell = div()
                    .id(self.id(id, format!("cell{n}-{i}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .py(px(5.))
                    .truncate()
                    .debug_selector(|| format!("cell: {n} {name}"))
                    .tooltip(says(name.clone()))
                    .when(*right, |d| d.text_right())
                    .child(name);
                if *top > 0.
                    && let Some(v) = r[i].as_f64()
                {
                    cell = cell.child(
                        div()
                            .absolute()
                            .bottom(px(1.))
                            .left_0()
                            .h(px(3.))
                            .rounded(px(2.))
                            .debug_selector(|| format!("table bar: {n} {i}"))
                            .w(relative((v.abs() / top) as f32))
                            .bg(hue(l, 0)),
                    );
                }
                line = line.child(cell)
            }
            grid = grid.child(line)
        }
        col()
            .child(grid)
            .children(self.more(id, rows.len(), state, cx))
    }
    fn stat(self, item: &Value) -> Div {
        let l = self.look;
        let unit = text(&item["unit"]);
        let value = num(&item["value"], &unit);
        let mut figures = row().flex_wrap().child(
            div()
                .text_size(px(23.))
                .line_height(px(30.))
                .font_weight(FontWeight::SEMIBOLD)
                .debug_selector(|| format!("stat: {value}"))
                .child(value),
        );
        let delta = &item["delta"];
        if !delta.is_null() && delta.as_f64() != Some(0.) {
            let up = !text(delta).trim_start().starts_with(['-', '−']);
            let color = match item["good"].as_str() {
                None => l.muted,
                Some(g) if (g == "up") == up => l.good,
                _ => l.bad,
            };
            let unit = item["delta_unit"].as_str().unwrap_or(&unit);
            let amount = delta
                .as_f64()
                .map(|n| format_number(n.abs(), unit, false))
                .unwrap_or_else(|| text(delta).trim_start_matches(['-', '−', '+']).to_owned());
            let label = format!("{} {amount}", if up { "↑" } else { "↓" });
            figures = figures.child(
                div()
                    .text_size(px(12.))
                    .text_color(color)
                    .debug_selector(|| format!("delta: {label}"))
                    .child(label),
            );
        }
        col()
            .gap(px(2.))
            .child(small(l).child(text(&item["label"])))
            .child(figures)
            .child(small(l).child(text(&item["note"])))
    }
    pub(super) fn parts(self, b: &Block, state: &State, cx: &mut Context<Feed>) -> Div {
        let id = b.id;
        let l = self.look;
        let items = list(&b.data["items"]);
        let kind = text(&b.data["type"]);
        let grid = matches!(kind.as_str(), "stats" | "cards" | "columns");
        let min = match kind.as_str() {
            "cards" => 220.,
            "columns" => 210.,
            _ => 150.,
        };
        let gap = if kind == "stats" { 16. } else { 10. };
        let count = if kind == "stats" {
            (self.width / min).floor().max(1.) as usize
        } else {
            ((self.width + gap) / (min + gap)).floor().max(1.) as usize
        };
        let count = if kind == "columns" && count < items.len() {
            1
        } else {
            count.min(items.len()).max(1)
        };
        let width = ((self.width + gap) / count as f32 - gap).floor();
        let mut box_ = if grid {
            div().flex().flex_wrap().gap(px(gap))
        } else if kind == "steps" {
            col()
        } else {
            row().flex_wrap()
        };
        for (i, x) in items.iter().enumerate() {
            let key = self.id(id, i);
            let target = cx.entity().downgrade();
            let say = move |value: String| {
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = target.update(cx, |_, cx| cx.emit(FeedEvent::Draft(value.clone())));
                }
            };
            match kind.as_str() {
                "ask" => {
                    let label = field(x, "label");
                    let value = field(x, "text");
                    let message = if value.is_empty() {
                        label.clone()
                    } else {
                        value
                    };
                    let name = if label.is_empty() {
                        message.clone()
                    } else {
                        label
                    };
                    box_ = box_.child(action(key, name, false, l).on_click(say(message)))
                }
                "stats" => box_ = box_.child(self.stat(x).w(px(width))),
                "cards" => {
                    let mut card = col()
                        .debug_selector(|| format!("card: {i}"))
                        .w(px(width))
                        .p(px(12.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(if x["pick"] == true {
                            hue(l, 0)
                        } else {
                            l.border
                        });
                    card = card.child(
                        row()
                            .justify_between()
                            .child(title(text(&x["title"])))
                            .child(small(l).child(text(&x["badge"]))),
                    );
                    if let Some(body) = x["text"].as_str() {
                        card = card.child(self.prose(key, body.into(), cx))
                    }
                    for (field, sign, color) in [("good", "+", l.good), ("bad", "−", l.bad)] {
                        for detail in list(&x[field]).iter().take(40) {
                            card = card.child(
                                row()
                                    .child(div().text_color(color).child(sign))
                                    .child(div().flex_1().child(text(detail))),
                            )
                        }
                    }
                    if let Some(ask) = x["ask"].as_str() {
                        card = card.child(
                            action(
                                self.id(id, format!("ask{i}")),
                                tr::CHOOSE.get().into(),
                                false,
                                l,
                            )
                            .mt_auto()
                            .on_click(say(ask.into())),
                        )
                    }
                    box_ = box_.child(card)
                }
                "tabs" => {
                    box_ = box_.child(
                        action(
                            key,
                            field(x, "title"),
                            i == state.selected.unwrap_or_default(),
                            l,
                        )
                        .on_click(self.change(
                            id,
                            move |s| s.selected = Some(i),
                            cx,
                        )),
                    )
                }
                "columns" => {
                    box_ = box_.child(
                        Self { width, ..self }
                            .body(&b.nested[i], cx)
                            .debug_selector(|| format!("column: {i}"))
                            .w(px(width)),
                    )
                }
                _ => {
                    let (mark, color) = match x["status"].as_str() {
                        Some("done") => ("✓".into(), l.good),
                        Some("bad") => ("×".into(), l.bad),
                        Some("now") => ((i + 1).to_string(), hue(l, 0)),
                        _ => ((i + 1).to_string(), l.dim),
                    };
                    let marker = col()
                        .items_center()
                        .child(
                            div()
                                .text_color(color)
                                .border_1()
                                .border_color(color)
                                .rounded_full()
                                .size(px(21.))
                                .text_center()
                                .debug_selector(|| format!("step mark: {mark}"))
                                .child(mark),
                        )
                        .when(i + 1 < items.len(), |d| {
                            d.child(div().w(px(1.)).flex_1().min_h(px(6.)).bg(l.border))
                        });
                    let label = field(x, "title");
                    let mut heading = row()
                        .id(key)
                        .debug_selector(|| format!("step: {label}"))
                        .child(div().flex_1().child(label))
                        .child(small(l).child(text(&x["time"])));
                    let mut content = col().flex_1();
                    if let Some(words) = x["text"].as_str() {
                        let open = (x["open"] == true) ^ state.opened.contains(&i);
                        heading = heading
                            .cursor_pointer()
                            .child(if open { "⌃" } else { "⌄" })
                            .on_click(self.change(
                                id,
                                move |s| {
                                    if !s.opened.insert(i) {
                                        s.opened.remove(&i);
                                    }
                                },
                                cx,
                            ));
                        content = content.child(heading);
                        if open {
                            content = content.child(
                                div()
                                    .debug_selector(|| format!("detail: {i}"))
                                    .child(self.prose(
                                        self.id(id, format!("body{i}")),
                                        words.into(),
                                        cx,
                                    )),
                            )
                        }
                    } else {
                        content = content.child(heading)
                    }
                    box_ = box_.child(row().items_stretch().child(marker).child(content))
                }
            }
        }
        if kind == "tabs"
            && let Some(body) = b.nested.get(state.selected.unwrap_or_default())
        {
            return col().child(box_).child(self.body(body, cx));
        }
        box_
    }
}
