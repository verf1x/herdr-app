//! Weekly totals and per-model details use one snapshot. Editing a local
//! estimate never starts an agent, asks for another scan or sends a price.
mod cost;

use super::*;
use crate::menu::Press as _;
pub(crate) use cost::Rate;
use gpui::{App, Div, ElementId, Focusable, KeyDownEvent, Role, Stateful};
use gpui_base::input::{Input, InputAccessibility, InputState};
use talk::usage::{Day, Series};

#[derive(Default)]
pub(super) struct Panel {
    agent: String,
    model: Option<String>,
    editor: Option<Editor>,
}

struct Editor {
    fields: [Entity<InputState>; 5],
    error: bool,
}

fn link(
    id: String,
    label: String,
    look: Look,
    cx: &Context<Limits>,
    activate: impl Fn(&mut Limits, &mut Window, &mut Context<Limits>) + Clone + 'static,
) -> Stateful<Div> {
    let weak = cx.weak_entity();
    let press = move |w: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |menu, cx| {
            activate(menu, w, cx);
            cx.notify();
        });
    };
    div()
        .id(ElementId::Name(id.clone().into()))
        .debug_selector(|| id)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .min_w_0()
        .flex_none()
        .items_center()
        .min_h(px(26.))
        .px(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_color(look.text)
        .hover(|s| s.bg(look.hover))
        .map(|button| outlined(button, look))
        .child(div().truncate().child(label))
        .on_press(press.clone())
        .on_key_down(move |e: &KeyDownEvent, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.is_held {
                w.prevent_default();
                cx.stop_propagation();
                press(w, cx);
            }
        })
}

fn fields() -> [(&'static str, tr::Text); 5] {
    [
        ("price-currency", tr::COST_CURRENCY),
        ("price-input", tr::COST_INPUT),
        ("price-output", tr::COST_OUTPUT),
        ("price-read", tr::COST_READ),
        ("price-write", tr::COST_WRITE),
    ]
}

fn editor(rate: Option<Rate>, w: &mut Window, cx: &mut Context<Limits>) -> Editor {
    let values = rate.map(|r| r.values()).unwrap_or_default();
    let fields = std::array::from_fn(|i| {
        let value = values[i].clone();
        let label = fields()[i].1.get();
        cx.new(|cx| {
            let mut input = InputState::new(w, cx);
            input.set_accessibility(
                InputAccessibility::new(Some(Role::TextInput)).with_label(Some(label.into())),
            );
            input.set_placeholder(if i == 0 { "USD" } else { "–" }, w, cx);
            let end = value.len();
            input.set_value(value, w, cx);
            input.set_selected_range(0..end, cx);
            input
        })
    });
    fields[0].focus_handle(cx).focus(w, cx);
    Editor {
        fields,
        error: false,
    }
}

fn display(series: &Series) -> &str {
    if series.model.is_empty() {
        tr::COST_OTHER.get()
    } else {
        &series.model
    }
}

fn sum(series: &Series) -> Day {
    let mut week = Day::default();
    for day in &series.days {
        week.add(*day);
    }
    week
}

fn numbers(id: String, name: &str, day: Day, rate: Option<&Rate>, look: Look) -> AnyElement {
    let text = format!("{} · {} {}", name, digits(day.tokens), tr::TOKENS.get());
    let costs = cost::details(day, rate);
    let label = format!("{text} · {}", costs.join(" · "));
    div()
        .id(ElementId::Name(id.clone().into()))
        .debug_selector(|| id)
        .role(Role::Label)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(2.))
        .child(div().truncate().text_color(look.text).child(text))
        .children(costs.into_iter().map(|s| div().truncate().child(s)))
        .tooltip(move |_, cx| cx.new(|_| Tip(label.clone().into())).into())
        .into_any_element()
}

impl Limits {
    pub(super) fn model_link(
        &self,
        agent: &str,
        look: Look,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let models = self.model.read(cx).model_tokens();
        if !models.iter().any(|m| m.agent == agent) {
            return None;
        }
        let key = agent.to_owned();
        Some(
            link(
                format!("usage-{agent}"),
                tr::COST_MODELS.get().into(),
                look,
                cx,
                move |menu, _, _| {
                    menu.usage = Panel {
                        agent: key.clone(),
                        ..Panel::default()
                    };
                },
            )
            .into_any_element(),
        )
    }

    fn set_rate(&mut self, remove: bool, cx: &mut Context<Self>) {
        let Some(key) = self.usage.model.as_deref().filter(|key| !key.is_empty()) else {
            return;
        };
        let agent = &self.usage.agent;
        let rate = if remove {
            None
        } else {
            let Some(editor) = self.usage.editor.as_mut() else {
                return;
            };
            let values = std::array::from_fn(|i| editor.fields[i].read(cx).value().to_string());
            let Some(new) = Rate::parse(agent, key, values) else {
                editor.error = true;
                return;
            };
            Some(new)
        };
        self.model.update(cx, |m, cx| {
            let list = &mut m.desk.kept.model_prices;
            list.retain(|p| !p.matches(agent, key));
            if let Some(rate) = rate {
                list.push(rate);
            }
            m.save(cx);
            cx.notify();
        });
        self.usage.editor = None;
    }

    fn rates(
        &self,
        editor: &Editor,
        exists: bool,
        look: Look,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut lines = vec![div().child(tr::COST_PER_MILLION.get()).into_any_element()];
        for ((id, label), field) in fields().into_iter().zip(&editor.fields) {
            lines.push(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().truncate().child(label.get()))
                    .child(
                        div()
                            .debug_selector(|| id.into())
                            .flex_1()
                            .min_w_0()
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(look.hover)
                            .child(Input::new(field)),
                    )
                    .into_any_element(),
            );
        }
        if editor.error {
            lines.push(
                div()
                    .debug_selector(|| "price-error".into())
                    .text_color(look.bad)
                    .child(tr::COST_ERROR.get())
                    .into_any_element(),
            );
        }
        let save = link(
            "price-save".into(),
            tr::SAVE.get().into(),
            look,
            cx,
            |menu, _, cx| menu.set_rate(false, cx),
        );
        let cancel = link(
            "price-cancel".into(),
            tr::CANCEL.get().into(),
            look,
            cx,
            |menu, _, _| menu.usage.editor = None,
        );
        lines.push(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap(px(4.))
                .child(save.bg(look.selected))
                .child(cancel)
                .when(exists, |d| {
                    d.child(link(
                        "price-clear".into(),
                        tr::COST_REMOVE.get().into(),
                        look,
                        cx,
                        |menu, _, cx| menu.set_rate(true, cx),
                    ))
                })
                .into_any_element(),
        );
        lines
    }

    pub(super) fn model_panel(&self, look: Look, cx: &Context<Self>) -> Option<Vec<AnyElement>> {
        let agent = &self.usage.agent;
        if agent.is_empty() {
            return None;
        }
        let model = self.model.read(cx);
        let rows = model.model_tokens().iter().filter(|s| s.agent == *agent);
        let selected = self
            .usage
            .model
            .as_ref()
            .and_then(|id| rows.clone().find(|r| r.model == *id));
        let name = model
            .desk
            .agent(agent)
            .map_or(agent.as_str(), |a| a.name.as_str());
        let title = selected.map_or_else(
            || format!("{name} · {}", tr::COST_MODELS.get()),
            |row| format!("{name} · {}", display(row)),
        );
        let back = link(
            "usage-back".into(),
            tr::BACK.get().into(),
            look,
            cx,
            |menu, _, _| {
                if menu.usage.editor.take().is_none() && menu.usage.model.take().is_none() {
                    menu.usage = Panel::default();
                }
            },
        );
        let mut body = vec![
            div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .items_center()
                .child(back)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(look.text)
                        .child(title.clone())
                        .id("usage-title")
                        .role(Role::Label)
                        .aria_label(title.clone())
                        .tooltip(move |_, cx| cx.new(|_| Tip(title.clone().into())).into()),
                )
                .into_any_element(),
        ];
        let rate = |row: &Series| {
            model
                .desk
                .kept
                .model_prices
                .iter()
                .find(|r| r.matches(&row.agent, &row.model))
        };
        if let Some(row) = selected {
            let prices = rate(row);
            if let Some(editor) = &self.usage.editor {
                body.extend(self.rates(editor, prices.is_some(), look, cx));
                return Some(body);
            }
            body.push(numbers(
                "usage-week".into(),
                tr::COST_WEEK.get(),
                sum(row),
                prices,
                look,
            ));
            if !row.model.is_empty() {
                let old = prices.cloned();
                body.push(
                    link(
                        "usage-rates".into(),
                        tr::COST_RATES.get().into(),
                        look,
                        cx,
                        move |menu, w, cx| {
                            menu.usage.editor = Some(editor(old.clone(), w, cx));
                        },
                    )
                    .bg(look.hover)
                    .into_any_element(),
                );
            }
            for (index, (usage, at)) in row.days.iter().zip(model.week()).enumerate().rev() {
                let date = jiff::Timestamp::from_millisecond(*at as i64)
                    .unwrap_or_default()
                    .to_zoned_datetime(jiff::tz::TimeZone::system())
                    .date();
                body.push(numbers(
                    format!("usage-day-{index}"),
                    &day(date),
                    *usage,
                    prices,
                    look,
                ));
            }
        } else {
            for (index, row) in rows.enumerate() {
                let key = row.model.clone();
                let week = sum(row);
                let label = format!(
                    "{} · {} {}",
                    display(row),
                    digits(week.tokens),
                    tr::TOKENS.get()
                );
                let choose = link(
                    format!("usage-model-{index}"),
                    label,
                    look,
                    cx,
                    move |menu, _, _| {
                        menu.usage.model = Some(key.clone());
                        menu.usage.editor = None;
                    },
                )
                .bg(look.hover);
                body.push(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(3.))
                        .child(choose)
                        .children(
                            cost::details(week, rate(row))
                                .into_iter()
                                .map(|s| div().truncate().child(s)),
                        )
                        .into_any_element(),
                );
            }
            if body.len() == 1 {
                body.push(div().child(tr::UNAVAILABLE.get()).into_any_element());
            }
        }
        Some(body)
    }
}
