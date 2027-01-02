//! One row per agent, as in KirillSachkov/herdr-kit limits.js and spec.js,
//! c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d (MIT, THIRD-PARTY-NOTICES).
use super::*;
use gpui::{ElementId, Role};

/// Round the displayed figure to tenths without rounding the underlying
/// integer or passing large totals through a floating-point mantissa.
fn short(total: u64) -> String {
    let (step, suffix) = match total {
        ..10_000 => return digits(total),
        10_000..1_000_000 => (100, tr::THOUSAND_ABBR),
        1_000_000..1_000_000_000 => (100_000, tr::MILLION_ABBR),
        _ => (100_000_000, tr::BILLION_ABBR),
    };
    let tenths = total / step + u64::from(total % step >= step / 2);
    let mut text = digits(tenths / 10);
    if !tenths.is_multiple_of(10) {
        text.push_str(tr::DECIMAL_SEPARATOR.get());
        text.push_str(&(tenths % 10).to_string());
    }
    text.push_str(suffix.get());
    text
}

pub(super) fn line(model: &Model, agent: &talk::wire::AgentRow, look: Look) -> AnyElement {
    let used = model.tokens(&agent.agent);
    let (sum, exact) = match used {
        None => ("…".to_owned(), "…".to_owned()),
        Some([]) => (tr::UNAVAILABLE.get().into(), tr::UNAVAILABLE.get().into()),
        Some(used) => {
            let total = used.iter().copied().fold(0, u64::saturating_add);
            (short(total), digits(total))
        }
    };
    let days = used.filter(|u| !u.is_empty()).map(|used| {
        let peak = used.iter().copied().max().unwrap_or_default().max(1);
        let days = used.iter().zip(model.week()).enumerate();
        let bar = |(n, (tokens, at)): (usize, (&u64, &Time))| {
            let date = jiff::Timestamp::from_millisecond(*at as i64).unwrap_or_default();
            let date = date.to_zoned_datetime(jiff::tz::TimeZone::system()).date();
            let words = format!(
                "{} · {} · {}: {}",
                agent.name,
                day(date),
                tr::TOKENS.get(),
                digits(*tokens)
            );
            let mark = format!("day-{}-{n}-bar", agent.agent);
            let (height, fill) = if *tokens == 0 {
                (2., look.selected)
            } else {
                (
                    (16. * *tokens as f32 / peak as f32).round().max(3.),
                    look.muted,
                )
            };
            div()
                .id(ElementId::Name(format!("day-{}-{n}", agent.agent).into()))
                .role(Role::Image)
                .aria_label(words.clone())
                .tooltip(feed::says(words))
                .flex()
                .w(px(8.))
                .h(px(18.))
                .justify_center()
                .items_end()
                .child(
                    div()
                        .debug_selector(move || mark)
                        .w(px(5.))
                        .h(px(height))
                        .rounded(px(1.5))
                        .bg(fill),
                )
        };
        div().flex().flex_none().children(days.map(bar))
    });
    let row = format!("tokens-{}", agent.agent);
    let label = format!("{row}-{sum}");
    div()
        .debug_selector(move || row)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .min_h(px(20.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(tr::TOKENS_7_DAYS.get()),
        )
        .children(days)
        .child(
            div()
                .id(ElementId::Name(format!("tokens-{}", agent.agent).into()))
                .debug_selector(move || label)
                .role(Role::Label)
                .aria_label(format!(
                    "{} · {} · {}",
                    agent.name,
                    tr::TOKENS_7_DAYS.get(),
                    exact
                ))
                .tooltip(feed::says(exact))
                .text_color(look.text)
                .min_w_0()
                .truncate()
                .child(sum),
        )
        .into_any_element()
}
