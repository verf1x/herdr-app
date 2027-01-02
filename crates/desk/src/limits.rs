//! What is left of the plans: the line under the list, and its menu with the
//! tokens of the week.

mod quota;
mod reset;
mod tokens;
mod usage;
pub(crate) use usage::Rate;
mod work;

use crate::model::Model;
use crate::words::{digits, till};
use feed::acts::limit_name as name;
use feed::icons::icon;
use feed::lang::{book as tr, day};
use feed::look::{Look, SMALL};
use feed::{Tip, now};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Hsla, SharedString, Window, div, px};
use jiff::{ToSpan, ZonedDateTime};
use talk::{Plan, PlanReset, Time, returns};

/// While the person has the window before their eyes.
const EVERY: Time = 4 * 60_000;
/// The engine asks no sooner after the last time.
const REST: Time = 15_000;
/// Where a number turns yellow, and where red.
const LITTLE: u8 = 25;
const NEARLY_NONE: u8 = 10;

// The focus tint is translucent. Keep the text on its usual background
// and draw a high-contrast outline without changing the button's size.
fn outlined(button: gpui::Stateful<gpui::Div>, look: Look) -> gpui::Stateful<gpui::Div> {
    button
        .border_1()
        .border_color(look.text.opacity(0.))
        .focus_visible(|s| s.border_color(look.text).text_color(look.text))
}

/// When to ask by itself. `asked`: the last time; `again`: once a limit that
/// is used up has come back, also when nobody looks.
pub fn due(plans: &[Plan], asked: Time, front: bool, again: bool) -> Option<Time> {
    let last = plans.iter().map(|p| p.at).max().unwrap_or(0).max(asked);
    let looks = front.then_some(last + EVERY);
    // Those asked about since they came back are not asked about once more.
    let known = plans.iter().map(|p| Plan {
        at: p.at.max(asked),
        ..p.clone()
    });
    let known: Vec<Plan> = known.collect();
    let back = returns(&known).filter(|_| again);
    looks
        .into_iter()
        .chain(back.map(|t| t.max(last + REST)))
        .min()
}

/// Seven days with today at the end, by their midnights here, and tomorrow's.
pub fn week(today: &ZonedDateTime) -> Vec<Time> {
    let midnight = |n: i64| {
        let day = today.date().checked_add((n - 6).days()).ok()?;
        let at = day.to_zoned_datetime(today.time_zone().clone()).ok()?;
        Some(at.timestamp().as_millisecond() as Time)
    };
    (0..8).filter_map(midnight).collect()
}

fn color(plan: &Plan, look: Look) -> Hsla {
    match plan.left() {
        _ if plan.error.is_some() => look.dim,
        Some(left) => quota::warning(left, look, look.muted),
        None => look.muted,
    }
}

fn percent(plan: Option<&Plan>) -> String {
    let left = plan.and_then(Plan::left);
    left.map_or("–".into(), |n| format!("{n}%"))
}

/// The day and the time of the clock on the wall.
fn moment(at: Time) -> String {
    exact(at).unwrap_or_else(|| "–".to_owned())
}

fn exact(at: Time) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(at.try_into().ok()?).ok()?;
    let at = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    Some(format!(
        "{}, {:02}:{:02}",
        day(at.date()),
        at.hour(),
        at.minute()
    ))
}

fn about(called: &str, plan: Option<&Plan>, now: Time) -> String {
    let mut lines = vec![called.to_owned()];
    let Some(plan) = plan else {
        lines.push(tr::NOT_KNOWN_YET.get().into());
        return lines.join("\n");
    };
    lines.extend(plan.limits.iter().map(|l| {
        let left = format!("{}: {}% {}", name(l), l.left(), tr::LEFT_LOWER.get());
        match l.resets.and_then(|at| till(at, now)) {
            Some(when) => format!("{left}, {} {when}", tr::RESETS_LOWER.get()),
            None => left,
        }
    }));
    if plan.at > 0 {
        lines.push(format!("{}: {}", tr::UPDATED.get(), moment(plan.at)));
    }
    if let Some(error) = &plan.error {
        lines.push(format!("{}: {error}", tr::NOT_UPDATED.get()));
    }
    lines.join("\n")
}

/// The line under the list, without its button.
pub fn line(model: &Model, look: Look, compact: bool) -> Vec<AnyElement> {
    let item = |id: &str, name: &str, plan: Option<&Plan>, placeholder: bool| {
        let tip: SharedString = about(name, plan, now()).into();
        let value = percent(plan);
        div()
            .id(gpui::ElementId::Name(format!("plan-{id}").into()))
            .flex()
            .items_center()
            .gap(px(5.))
            .role(gpui::Role::Image)
            .aria_label(tip.clone())
            .child(feed::icons::glyph(
                id,
                if compact { 13. } else { 12. },
                look.dim,
                look,
            ))
            .child(
                div()
                    .when(placeholder, |d| {
                        let label = format!("placeholder-{id}: {value}");
                        d.debug_selector(move || label.clone())
                    })
                    .text_color(plan.map_or(look.dim, |p| color(p, look)))
                    .child(value),
            )
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            .into_any_element()
    };
    let mut line: Vec<_> = work::badge(model, look).into_iter().collect();
    if compact && !model.desk.agents.iter().any(|a| a.installed) {
        // Presentation only. Never register agents or consult a stale plan.
        line.push(item("claude", "Claude", None, true));
        line.push(item("codex", "Codex", None, true));
    } else {
        for agent in model
            .desk
            .agents
            .iter()
            .filter(|a| a.installed && a.acp.is_none())
        {
            line.push(item(
                &agent.agent,
                &agent.name,
                model.plan(&agent.agent),
                false,
            ));
        }
    }
    line
}

/// The menu.
pub struct Limits {
    model: Entity<Model>,
    confirming: Option<String>,
    usage: usage::Panel,
    controls: crate::over::Controls,
    footer: gpui::FocusHandle,
    reset: reset::Confirmation,
}

impl Limits {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        cx.observe(&model, |menu, model, cx| {
            menu.reset.observe(model.read(cx));
            cx.notify();
        })
        .detach();
        model.update(cx, |model, _| {
            model.ask_plans();
            model.ask_tokens();
        });
        Self {
            model,
            confirming: None,
            usage: usage::Panel::default(),
            controls: Default::default(),
            footer: cx.focus_handle().tab_stop(true),
            reset: Default::default(),
        }
    }

    fn plan(
        &self,
        agent: &talk::wire::AgentRow,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let limits = self
            .model
            .read(cx)
            .plan(&agent.agent)
            .map(|p| p.limits.clone())
            .unwrap_or_default();
        let windows: Vec<_> = limits
            .iter()
            .enumerate()
            .map(|(index, limit)| quota::quota(agent, index, limit, look, window, cx))
            .collect();
        let model = self.model.read(cx);
        let plan = model.plan(&agent.agent);
        let row = || div().flex().items_center().gap(px(7.)).min_h(px(24.));
        let wide = || div().flex_1().min_w_0().truncate();
        let action = agent.plan_reset();
        let result = plan
            .filter(|_| action == Some(PlanReset::Confirm))
            .and_then(|p| p.resets)
            .and_then(|r| reset::outcome(r, look));
        let trouble = plan.and_then(|p| p.error.clone()).map(|why| {
            let why: SharedString = why.into();
            row()
                .id(gpui::ElementId::Name(
                    format!("trouble-{}", agent.agent).into(),
                ))
                .role(gpui::Role::Label)
                .aria_label(format!("{} · {}", agent.name, tr::LIMITS_UNAVAILABLE.get()))
                .aria_description(why.clone())
                .text_color(look.asks)
                .child(tr::LIMITS_UNAVAILABLE.get())
                .tooltip(move |_, cx| cx.new(|_| Tip(why.clone())).into())
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(5.))
            .child(
                row()
                    .child(feed::icons::glyph(&agent.agent, 14., look.muted, look))
                    .child(wide().text_color(look.text).child(agent.name.clone()))
                    .children(self.resets(action, plan, look, cx)),
            )
            .children(result)
            .children(windows)
            .children(trouble)
            .child(tokens::line(model, agent, look))
            .into_any_element()
    }
}

impl Render for Limits {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let compact = room.height < px(260.) || room.width < px(320.);
        let panel = div()
            .debug_selector(|| "limits-popup".into())
            .w(px((f32::from(room.width) - 18.).clamp(1., 300.)))
            .max_h(px(
                (f32::from(room.height) - crate::side::FOOT - 16.).max(1.)
            ))
            .p(px(if compact { 6. } else { 13. }))
            .flex()
            .flex_col()
            .gap(px(if compact { 4. } else { 10. }))
            .text_size(px(SMALL))
            .text_color(look.muted);
        if let Some(question) = self.confirmation(look, window, cx) {
            return panel.child(question);
        }
        let model = self.model.read(cx);
        let again = model.desk.kept.limits_again;
        let agents: Vec<_> = model
            .desk
            .agents
            .iter()
            .filter(|a| a.installed && a.acp.is_none())
            .cloned()
            .collect();
        let detail = self.model_panel(look, cx);
        let showing = detail.is_some();
        let mut parts = detail.unwrap_or_else(|| {
            let mut work = self.work(look, cx);
            work.push(self.refresh(look, cx));
            work
        });
        for agent in agents.iter().filter(|_| !showing) {
            if !parts.is_empty() {
                parts.push(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .bg(look.border)
                        .into_any_element(),
                );
            }
            parts.push(self.plan(agent, look, window, cx));
            parts.extend(self.model_link(&agent.agent, look, cx));
        }
        let toggle = div()
            .id("limits-again")
            .debug_selector(|| "limits-again".into())
            .track_focus(&self.footer)
            .map(|button| outlined(button, look))
            .role(gpui::Role::Switch)
            .aria_label(tr::AT_0_REFRESH_WHEN_LIMIT_RESETS.get())
            .when(compact, |d| {
                d.tooltip(feed::says(tr::AT_0_REFRESH_WHEN_LIMIT_RESETS.get().into()))
            })
            .aria_toggled(if again {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .min_h(px(if compact { 34. } else { 28. }))
            .px(px(5.))
            .mx(px(-5.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|s| s.bg(look.hover))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .line_height(px(15.))
                    .child(if compact {
                        tr::OWN_LIMIT_AT_RESET.get()
                    } else {
                        tr::AT_0_REFRESH_WHEN_LIMIT_RESETS.get()
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "limits-toggle".into())
                    .flex()
                    .items_center()
                    .flex_none()
                    .w(px(36.))
                    .h(px(21.))
                    .p(px(3.))
                    .rounded(px(11.))
                    .bg(if again { look.text } else { look.selected })
                    .when(again, |d| d.justify_end())
                    .child(
                        div()
                            .debug_selector(|| "limits-thumb".into())
                            .size(px(15.))
                            .rounded(px(8.))
                            .bg(if again { look.over } else { look.muted }),
                    ),
            )
            .on_click(cx.listener(|limits, _, _, cx| {
                limits.model.update(cx, |model, cx| {
                    model.desk.kept.limits_again ^= true;
                    model.set_alarm(cx);
                    model.save(cx);
                    cx.notify();
                })
            }));
        panel
            .child(
                div()
                    .id(if showing {
                        "limits-usage"
                    } else {
                        "limits-plans"
                    })
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .overflow_y_scroll()
                    .when(!showing, |d| d.track_scroll(&self.controls.scroll))
                    .children(parts),
            )
            .when(!showing, |d| d.child(toggle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::{Limit, Stretch};

    fn plan(at: Time, used: f64, resets: Option<Time>) -> Plan {
        Plan {
            limits: vec![Limit {
                span: Stretch::Hours(5),
                used,
                resets,
                ..Limit::default()
            }],
            at,
            error: None,
            resets: None,
        }
    }

    #[test]
    fn the_remaining_quota_changes_color_at_both_inclusive_edges() {
        for look in [Look::light(), Look::dark()] {
            for (left, ink) in [
                (26, look.muted),
                (25, look.asks),
                (11, look.asks),
                (10, look.bad),
                (0, look.bad),
            ] {
                let mut p = plan(1, 100. - f64::from(left), None);
                assert_eq!(percent(Some(&p)), format!("{left}%"));
                assert_eq!(color(&p, look), ink);
                p.error = Some("offline".into());
                assert_eq!(color(&p, look), look.dim);
            }
        }
    }

    #[test]
    fn the_plans_are_asked_while_someone_looks_and_when_a_limit_is_back() {
        let plans = [plan(1_000_000, 100., Some(1_050_000))];
        let of = |asked, front, again| due(&plans, asked, front, again);
        assert_eq!(of(0, false, false), None);
        assert_eq!(of(0, true, false), Some(1_000_000 + EVERY));
        assert_eq!(of(0, true, true), Some(1_051_000));
        // The engine would not ask so soon after the last time.
        assert_eq!(of(1_049_000, false, true), Some(1_049_000 + REST));
        // It was asked for since, and the agent could not tell.
        assert_eq!(of(1_051_000, false, true), None);
        assert_eq!(due(&[], 0, true, true), Some(EVERY));
    }

    #[test]
    fn a_week_is_made_of_midnights_here() {
        let days = |time: &str| {
            let now: ZonedDateTime = time.parse().unwrap();
            let all = week(&now);
            let hours = all.windows(2).map(|w| (w[1] - w[0]) / 3_600_000);
            let first = jiff::Timestamp::from_millisecond(all[0] as i64).unwrap();
            let first = first.to_zoned_datetime(now.time_zone().clone()).to_string();
            (first, hours.collect::<Vec<_>>())
        };
        let (first, hours) = days("2026-01-03T10:00[Europe/Berlin]");
        assert!(first.starts_with("2025-12-28T00:00:00"), "{first}");
        assert_eq!(hours, [24; 7]);
        // The night when the clock is moved.
        let (_, hours) = days("2026-03-30T10:00[Europe/Berlin]");
        assert_eq!(hours, [24, 24, 24, 24, 24, 23, 24]);
        let (_, hours) = days("2026-10-26T10:00[Europe/Berlin]");
        assert_eq!(hours, [24, 24, 24, 24, 24, 25, 24]);
    }

    #[test]
    fn the_tooltip_says_all_that_is_known() {
        let mut one = plan(1_000, 42., Some(7_500_000));
        let words = about("Codex", Some(&one), 0);
        assert!(
            words.starts_with("Codex\n5h: 58% left, resets in 2h 5m\nUpdated: "),
            "{words}"
        );
        assert_eq!(till(3 * 86_400_000, 0).as_deref(), Some("in 3 days"));
        assert_eq!(till(5 * 60_000, 0).as_deref(), Some("in 5m"));
        one.error = Some("not logged in".into());
        assert!(about("Codex", Some(&one), 0).ends_with("Not updated: not logged in"));
        assert_eq!(about("Codex", None, 0), "Codex\nNot known yet");
        assert_eq!(
            (percent(None), percent(Some(&one))),
            ("–".into(), "58%".to_owned())
        );
        one.limits[0].model = Some("Big".into());
        assert_eq!(
            (name(&one.limits[0]), percent(Some(&one))),
            ("Big · 5h".into(), "–".into())
        );
    }
}
