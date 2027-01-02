//! Explicit review drafts and user-driven navigation in the current diff.
use super::*;

fn action(id: &'static str, text: &'static str, look: Look) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(text)
        .debug_selector(|| id.into())
        .flex_none()
        .rounded(px(6.))
        .p(px(5.))
        .cursor_pointer()
        .bg(look.back)
        .hover(move |d| d.bg(look.hover))
        .child(text)
}

impl ChangesView {
    pub(super) fn guide_button(
        &self,
        checkout: Option<&Checkout>,
        look: Look,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let model = self.model.read(cx);
        if !model.guide_allowed(checkout?) {
            return None;
        }
        let title = tr::REVIEW_AGENT.get();
        Some(
            button("agent-review".into(), "list-todo", title, look)
                .role(gpui::Role::Button)
                .aria_label(title)
                .debug_selector(|| "agent-review".into())
                .when(model.guide().is_some(), |d| d.bg(look.selected))
                .on_click(cx.listener(|v, _, _, cx| v.model.update(cx, |m, cx| m.toggle_guide(cx))))
                .into_any_element(),
        )
    }

    pub(super) fn guide_bar(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let guide = self.model.read(cx).guide()?;
        let bar = div()
            .flex()
            .flex_none()
            .flex_col()
            .px(px(10.))
            .py(px(6.))
            .gap(px(4.))
            .border_t_1()
            .border_color(look.border)
            .bg(look.raised)
            .text_size(px(12.))
            .line_height(px(17.));
        let close = button("review-close".into(), "x", tr::CLOSE.get(), look)
            .debug_selector(|| "review-close".into())
            .on_click(cx.listener(|v, _, _, cx| v.model.update(cx, |m, cx| m.toggle_guide(cx))));
        let mut row = div().flex().flex_wrap().gap(px(5.)).items_center();
        let follow = |id: &'static str, label: &'static str, step: isize| {
            action(id, label, look).on_click(cx.listener(move |v, _, _, cx| {
                v.at = None;
                v.model.update(cx, |m, cx| m.follow_guide(step, cx));
            }))
        };
        let hint = if let Some((at, total, path, reason)) = guide.selected() {
            let name = format!("{at}/{total}  {path}");
            row = row
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(follow("guide-back", tr::PREVIOUS.get(), -1))
                .child(follow("guide-forward", tr::NEXT.get(), 1));
            reason.to_owned()
        } else if guide.ready() {
            let draft = |id, text, plan| {
                action(id, text, look).on_click(cx.listener(move |v, _, _, cx| {
                    v.model.update(cx, |m, cx| m.ask_for_review(plan, cx))
                }))
            };
            row = row.child(draft("review-draft", tr::REVIEW_INSERT.get(), false));
            if guide.has_list() {
                row = row
                    .child(draft("review-order", tr::REVIEW_PLAN.get(), true))
                    .child(follow("guide-open", tr::REVIEW_FOLLOW.get(), 0));
            }
            if guide.is_saved_turn() {
                tr::REVIEW_TURN_HINT.get()
            } else {
                tr::REVIEW_DRAFT_HINT.get()
            }
            .to_owned()
        } else {
            tr::LOADING.get().to_owned()
        };
        Some(
            bar.child(row.child(close))
                .child(
                    div()
                        .id("guide-hint")
                        .truncate()
                        .text_color(look.dim)
                        .tooltip(feed::says(hint.clone()))
                        .child(hint),
                )
                .into_any_element(),
        )
    }
}
