//! Independent, selectable command and output panes. A long result starts
//! at both ends; only opening the full text creates its inner list.
use super::*;
use gpui_base::text::TextView;

mod blocks;
mod pane;
use pane::Pane;

pub(super) fn command(step: &Step) -> Option<&str> {
    let Act::Run { command, about } = &step.act else {
        return None;
    };
    let text = if command.is_empty() { about } else { command };
    (!text.is_empty()).then_some(text)
}

pub(super) fn news(text: &str) -> Option<String> {
    let start = text.ceil_char_boundary(text.len().saturating_sub(1024));
    let tail = text[start..].trim_end();
    let line = tail.lines().next_back()?;
    if start != 0 && tail.len() == line.len() && !text[..start].ends_with('\n') {
        let from = line.char_indices().rev().nth(119).map_or(0, |(at, _)| at);
        return Some(format!("…{}", &line[from..]));
    }
    Some(acts::line(line, 120))
}

#[derive(Clone)]
struct Source {
    place: usize,
    id: SharedString,
    at: Time,
    command: bool,
}

impl Source {
    fn text<'a>(&self, feed: &'a Feed) -> &'a str {
        let Some(item) = feed.rows.item(self.place) else {
            return "";
        };
        if item.id != self.id.as_ref() || item.at != self.at {
            return "";
        }
        let Body::Step(step) = &item.body else {
            return "";
        };
        if self.command {
            command(step).unwrap_or("")
        } else {
            &step.out
        }
    }
}

fn highlighted(id: ElementId, text: &str, feed: &Feed, cx: &App) -> TextView {
    let view = TextView::markdown(id, text.to_owned()).selectable(true);
    feed.lit(text, cx)
        .into_iter()
        .fold(view, |view, (range, color)| {
            view.highlight_source_range(range, color)
        })
}

impl Feed {
    pub(super) fn log_pane(
        &self,
        index: usize,
        item: &Item,
        command: bool,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (key, heading, tip, color) = if command {
            ("command", tr::COMMAND, tr::COPY_COMMAND, look.text)
        } else {
            ("output", tr::OUTPUT, tr::COPY_OUTPUT, look.muted)
        };
        let row = self.rows.get(index);
        let source = Source {
            place: row.place,
            id: item.id.clone().into(),
            at: item.at,
            command,
        };
        let value = source.text(self);
        let large = value.len() > 4096 || value.lines().nth(160).is_some();
        let state = window.use_keyed_state(
            named(&item.id, &format!("{key}-{}", item.at)),
            cx,
            |_, _| Pane::default(),
        );
        let sought = self
            .sought
            .as_ref()
            .filter(|_| self.log_focus.0 == Some(row.place))
            .map(|phrase| (self.log_focus.1, phrase));
        let shown = large
            .then(|| state.update(cx, |pane, _| pane.show(value, row.version, sought)))
            .flatten();
        let expanded = shown.is_some();
        let max = (self.size.height / 3.).clamp(px(100.), px(240.));
        let body = if let Some(list_state) = shown {
            let from = source.clone();
            let owner = cx.weak_entity();
            let pane = state.entity_id();
            let found = state.read(cx).found.clone();
            let rows = list(list_state.clone(), move |n, _, cx| {
                let Some(feed) = owner.upgrade() else {
                    return div().into_any_element();
                };
                let feed = feed.read(cx);
                let text = from.text(feed);
                let span = blocks::range(text, n);
                let raw = &text[span.clone()];
                // The next block already begins a new line. Represent any
                // additional trailing blank lines as space, leaving the
                // literal source gap responsible for every original byte.
                let part = raw.trim_end_matches(['\r', '\n']);
                let breaks = raw[part.len()..].bytes().filter(|c| *c == b'\n').count();
                let line = px(crate::look::code_size() + 6.);
                let key_id = named(&from.id, &format!("{key}-{n}"));
                let reader = owner.clone();
                let source = from.clone();
                let mut view = highlighted(key_id, part, feed, cx).literal_part(
                    pane,
                    row.version.into(),
                    span.start..span.start + part.len(),
                    move |gap, cx| {
                        let feed = reader.upgrade()?;
                        let feed = feed.read(cx);
                        if index >= feed.rows.len() || feed.rows.get(index) != row {
                            return None;
                        }
                        source.text(feed).get(gap).map(str::to_owned)
                    },
                );
                if let Some(hit) = found
                    .as_ref()
                    .filter(|hit| hit.start < span.start || hit.end > span.end)
                {
                    let start = hit.start.saturating_sub(span.start);
                    let end = hit.end.saturating_sub(span.start).min(part.len());
                    if start < end && part.get(start..end).is_some() {
                        view = view.highlight_source_range(start..end, look.asks.opacity(0.35));
                    }
                }
                code(color)
                    .pr(px(10.))
                    .min_h(line * breaks.max(1) as f32)
                    .pb(line * breaks.saturating_sub(1) as f32)
                    .debug_selector(|| format!("block-{key}-{n}"))
                    .child(view)
                    .into_any_element()
            })
            .size_full();
            let bar = gpui_base::Scrollbar::vertical(&list_state);
            div()
                .relative()
                .h(max)
                .w_full()
                .overflow_hidden()
                .debug_selector(|| format!("log-{key}"))
                .on_scroll(move |_, _, cx| {
                    if list_state.max_offset_for_scrollbar().y > px(0.) {
                        cx.stop_propagation();
                    }
                })
                .child(rows)
                .child(div().absolute().inset_0().child(bar))
        } else {
            let scroll = state.read(cx).scroll.clone();
            let brief = large.then(|| {
                let width = f32::from(self.size.width).min(WIDTH) - 96.;
                let cols = (width / crate::look::code_size()).clamp(10., 90.) as usize;
                let lines = (f32::from(max) / (crate::look::code_size() + 6.) / 2. - 1.)
                    .clamp(1., 3.) as usize;
                blocks::ends(value, cols, lines)
            });
            let text = brief.as_deref().unwrap_or(value);
            let block = code(color)
                .flex_none()
                .pr(px(10.))
                .debug_selector(|| format!("step-{key}"))
                .child(
                    highlighted(named(&item.id, &format!("plain-{key}")), text, self, cx)
                        .literal_text()
                        .selection_format(gpui_base::text::SelectionFormat::Source),
                );
            let pane = div()
                .id(named(&item.id, &format!("log-{key}")))
                .debug_selector(|| format!("log-{key}"))
                .w_full()
                .max_h(max)
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .child(block);
            let bar = gpui_base::Scrollbar::vertical(&scroll);
            div()
                .relative()
                .w_full()
                .on_scroll(move |_, _, cx| {
                    if scroll.max_offset().y > px(0.) {
                        cx.stop_propagation();
                    }
                })
                .child(pane)
                .child(div().absolute().inset_0().child(bar))
        };
        let copy = self.copy_button(
            format!("{key}-{}", item.id).into(),
            tip.get(),
            look,
            cx,
            move |feed| source.text(feed).to_owned(),
        );
        let controls = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .when(large, |d| {
                let title = if expanded {
                    tr::SHOW_LOG_ENDS
                } else {
                    tr::SHOW_FULL_LOG
                }
                .get();
                let action = if expanded { "collapse" } else { "expand" };
                d.child(
                    quiet(named(&item.id, &format!("more-{key}")), look)
                        .aria_label(title)
                        .aria_expanded(expanded)
                        .debug_selector(|| format!("{action}-{key}"))
                        .child(title)
                        .on_click(move |_, _, cx| {
                            state.update(cx, |pane, cx| {
                                pane.expanded = !expanded;
                                cx.notify();
                            })
                        }),
                )
            })
            .child(copy);
        let heading = small(look)
            .flex()
            .items_center()
            .justify_between()
            .child(heading.get())
            .child(controls);
        div().w_full().min_w_0().child(heading).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_summary_uses_the_end_of_a_giant_line_and_the_last_nonblank_line() {
        let line = format!("{}pass  \n", "☀雪🛒".repeat(12_000));
        let last = news(&line).unwrap();
        assert!(last.starts_with('…') && last.ends_with("pass"));
        assert!(last.chars().count() <= 121);
        assert_eq!(news("start\nanother\n  \n").as_deref(), Some("another"));
        assert!(news(" \n\n").is_none());
    }
}
