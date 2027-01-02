//! Plan windows and manual refresh, adapted from KirillSachkov/herdr-kit
//! limits.js and model.js at c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d
//! (MIT, THIRD-PARTY-NOTICES).
use super::*;
use gpui::{ElementId, Role, relative};
use gpui_base::motion::{Transition, transition};
use std::time::Duration;

pub(super) fn warning(left: u8, look: Look, calm: Hsla) -> Hsla {
    if left <= NEARLY_NONE {
        look.bad
    } else if left <= LITTLE {
        look.asks
    } else {
        calm
    }
}

fn timing(at: Option<Time>, now: Time) -> Option<(String, String)> {
    let at = at?;
    let near = till(at, now)?;
    Some((
        format!("{} {near}", tr::RESETS_LOWER.get()),
        format!("{} {}", tr::RESETS.get(), exact(at)?),
    ))
}

pub(super) fn quota(
    agent: &talk::wire::AgentRow,
    index: usize,
    limit: &talk::Limit,
    look: Look,
    window: &mut Window,
    cx: &mut Context<Limits>,
) -> AnyElement {
    let left = limit.left();
    let (near, exact) = timing(limit.resets, now()).unwrap_or_default();
    let accessible = if exact.is_empty() {
        "–"
    } else {
        exact.as_str()
    };
    let id = format!("limit-{}-{index}", agent.agent);
    let fill_id = format!("{id}-fill");
    let track_id = format!("{id}-track");
    let fill = transition(
        fill_id.clone(),
        f32::from(left) / 100.,
        Transition::new(Duration::from_millis(340)),
        window,
        cx,
    );
    let percent = format!("{left}%");
    let title = name(limit);
    let tip = SharedString::from(format!("{title} · {percent} · {accessible}"));
    div()
        .id(ElementId::Name(id.clone().into()))
        .debug_selector(move || id)
        .role(Role::Label)
        .aria_label(format!("{} · {tip}", agent.name))
        .when(!near.is_empty(), |d| d.aria_description(near.clone()))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(look.text)
                        .child(title),
                )
                .child(div().flex_1().min_w_0().truncate().child(near))
                .child(
                    div()
                        .flex_none()
                        .text_color(warning(left, look, look.text))
                        .child(percent),
                ),
        )
        .child(
            div()
                .debug_selector(move || track_id)
                .w_full()
                .h(px(4.))
                .rounded(px(2.))
                .overflow_hidden()
                .bg(look.selected)
                .child(
                    div()
                        .debug_selector(move || fill_id)
                        .w(relative(fill))
                        .h_full()
                        .rounded(px(2.))
                        .bg(warning(left, look, look.good)),
                ),
        )
        .into_any_element()
}

impl Limits {
    pub(super) fn refresh(&self, look: Look, cx: &Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let busy = model.asks_plans;
        let updated = model
            .desk
            .agents
            .iter()
            .filter_map(|a| model.plan(&a.agent))
            .map(|p| p.at)
            .max()
            .unwrap_or_default();
        let label = if busy {
            tr::OWN_LIMIT_REFRESHING.get()
        } else {
            tr::OWN_LIMIT_REFRESH.get()
        };
        let details = SharedString::from(if updated == 0 {
            label.to_owned()
        } else {
            format!(
                "{label} · {} {}",
                tr::UPDATED.get(),
                feed::lang::ago(updated, now())
            )
        });
        let action = if busy {
            div()
                .id("limits-refreshing")
                .debug_selector(|| "limits-refreshing".into())
                .role(Role::Status)
                .aria_label(details)
                .child(feed::icons::spinner(13., look.muted))
        } else {
            self.controls
                .item("limits-refresh", look, cx)
                .debug_selector(|| "limits-refresh".into())
                .role(Role::Button)
                .aria_label(label)
                .aria_description(details.clone())
                .tooltip(move |_, cx| cx.new(|_| Tip(details.clone())).into())
                .cursor_pointer()
                .rounded(px(6.))
                .hover(|s| s.bg(look.hover))
                .map(|button| outlined(button, look))
                .child(icon("reload", 13., look.text))
                .on_click(cx.listener(|menu, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() == 1 {
                        menu.model.update(cx, |m, cx| {
                            m.ask_plans();
                            cx.notify();
                        });
                    }
                }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(div().flex_1().text_color(look.text).child(tr::LEFT.get()))
            .child(action.size(px(26.)).flex().items_center().justify_center())
            .into_any_element()
    }
}
