//! Explicit Codex redemption and the separate Claude account page.
//! The labels and outcomes follow KirillSachkov/herdr-kit limits.js,
//! c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d (MIT, THIRD-PARTY-NOTICES).
use super::*;
use gpui::{ClickEvent, Div, Role, Stateful};
use talk::{ResetState, Resets};

const CLAUDE: &str = "https://claude.ai/settings/usage";

/// Only the engine knows the account and owns the idempotency key. A
/// confirmation belongs to the exact snapshot and balance that was shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Offer {
    resets: Resets,
    left: Option<u8>,
}

impl Offer {
    fn current(model: &Model) -> Option<Self> {
        if model.asks_plans || model.desk.engine != crate::Engine::Here {
            return None;
        }
        let plan = model.plan(&model.desk.reset_agent()?.agent)?;
        let resets = plan.resets.filter(|r| r.can_confirm())?;
        Some(Self {
            resets,
            left: plan.left(),
        })
    }

    fn prompt(&self) -> (tr::Text, String, tr::Text) {
        if self.resets.state == ResetState::Unknown {
            return (
                tr::OWN_LIMIT_RETRY,
                tr::OWN_LIMIT_SAFE.get().into(),
                tr::TRY_AGAIN,
            );
        }
        let mut lines = Vec::new();
        if let Some(left) = self.left.filter(|left| *left > 0) {
            lines.push(tr::OWN_LIMIT_REMAINING.with(&left.to_string()));
        }
        if let Some(until) = self.resets.until.and_then(exact) {
            lines.push(tr::OWN_LIMIT_EXPIRES.with(&until));
        }
        (tr::OWN_LIMIT_ASK, lines.join(" "), tr::OWN_LIMIT_USE)
    }

    fn label(&self, count: String) -> (String, String) {
        if self.resets.state == ResetState::Unknown {
            return (tr::TRY_AGAIN.get().into(), tr::OWN_LIMIT_SAFE.get().into());
        }
        let about = self.resets.until.and_then(exact).map_or_else(
            || tr::OWN_LIMIT_REFILL.get().into(),
            |until| tr::OWN_LIMIT_VALID.with(&until),
        );
        (count, about)
    }
}

#[derive(Default)]
pub(super) enum Confirmation {
    #[default]
    Closed,
    Asking(Offer),
    Changed {
        refocus: bool,
    },
}

impl Confirmation {
    pub(super) fn observe(&mut self, model: &Model) {
        if let Self::Asking(old) = self
            && Offer::current(model) != Some(*old)
        {
            *self = Self::Changed { refocus: true };
        }
    }
}

fn message(state: ResetState) -> Option<tr::Text> {
    Some(match state {
        ResetState::Ready => return None,
        ResetState::Running => tr::OWN_LIMIT_RUNNING,
        ResetState::Unknown => tr::OWN_LIMIT_UNKNOWN,
        ResetState::Unverified => tr::OWN_LIMIT_UNVERIFIED,
        ResetState::Reset => tr::OWN_LIMIT_RESET,
        ResetState::AlreadyRedeemed => tr::OWN_LIMIT_ALREADY,
        ResetState::NothingToReset => tr::OWN_LIMIT_NOTHING,
        ResetState::NoCredit => tr::OWN_LIMIT_NO_CREDIT,
        ResetState::Changed => tr::OWN_LIMIT_CHANGED,
    })
}

pub(super) fn outcome(resets: Resets, look: Look) -> Option<AnyElement> {
    let words = message(resets.state)?.get();
    let done = matches!(
        resets.state,
        ResetState::Reset | ResetState::AlreadyRedeemed
    );
    Some(
        div()
            .id("reset-result")
            .debug_selector(|| "reset-result".into())
            .role(Role::Status)
            .aria_label(words)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .when(resets.state == ResetState::Running, |d| {
                d.child(feed::icons::spinner(13., look.muted))
            })
            .when(done, |d| d.child(icon("check", 13., look.good)))
            .child(div().min_w_0().flex_1().text_color(look.text).child(words))
            .into_any_element(),
    )
}

impl Limits {
    fn action(
        &self,
        id: &'static str,
        label: &str,
        look: Look,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.controls
            .item(id, look, cx)
            .debug_selector(|| id.into())
            .role(Role::Button)
            .aria_label(label.to_owned())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .min_w_0()
            .min_h(px(26.))
            .px(px(8.))
            .rounded(px(7.))
            .bg(look.selected)
            .cursor_pointer()
            .text_color(look.text)
            .hover(|style| style.bg(look.hover))
            .map(|button| outlined(button, look))
    }

    fn usage_page(&self, look: Look, cx: &Context<Self>) -> AnyElement {
        let text = tr::OWN_LIMIT_RESETS.get();
        let about = tr::OWN_LIMIT_CLAUDE.get();
        self.action("claude-resets", text, look, cx)
            .aria_description(about)
            .tooltip(feed::says(about.into()))
            .child(icon("external-link", 11., look.muted))
            .child(text)
            .on_click(cx.listener(|menu, event: &ClickEvent, window, cx| {
                if event.click_count() == 1 {
                    crate::over::close(&menu.model, window, cx);
                    cx.open_url(CLAUDE);
                }
            }))
            .into_any_element()
    }

    pub(super) fn resets(
        &self,
        action: Option<PlanReset>,
        plan: Option<&Plan>,
        look: Look,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let resets = match action? {
            PlanReset::OpenUsage => return Some(self.usage_page(look, cx)),
            PlanReset::Confirm => plan?.resets?,
        };
        let model = self.model.read(cx);
        let count = if resets.count == 0 {
            tr::OWN_LIMIT_NONE.get().to_owned()
        } else {
            tr::OWN_LIMIT_COUNT.show(u64::from(resets.count))
        };
        let Some(offer) = Offer::current(model) else {
            return Some(
                div()
                    .id("reset-count")
                    .debug_selector(|| "reset-count".into())
                    .role(Role::Label)
                    .aria_label(count.clone())
                    .child(count)
                    .into_any_element(),
            );
        };
        let (label, about) = offer.label(count);
        Some(
            self.action("codex-resets", &label, look, cx)
                .aria_description(about.clone())
                .tooltip(feed::says(about))
                .child(icon("undo-2", 11., look.muted))
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |menu, event: &ClickEvent, window, cx| {
                    if event.click_count() != 1
                        || Offer::current(menu.model.read(cx)) != Some(offer)
                    {
                        return;
                    }
                    menu.reset = Confirmation::Asking(offer);
                    menu.controls.focus("reset-cancel", window, cx);
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    pub(super) fn confirmation(
        &mut self,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (question, details, offer) = match self.reset {
            Confirmation::Closed => return None,
            Confirmation::Changed { refocus } => {
                if refocus {
                    // The focused Use button may have just disappeared.
                    self.reset = Confirmation::Changed { refocus: false };
                    self.controls.focus("reset-cancel", window, cx);
                }
                (tr::OWN_LIMIT_CHANGED, String::new(), None)
            }
            Confirmation::Asking(offer) => {
                let (question, details, button) = offer.prompt();
                (question, details, Some((offer, button)))
            }
        };
        let title = format!("Codex · {}", question.get());
        let cancel = self
            .action("reset-cancel", tr::CANCEL.get(), look, cx)
            .child(tr::CANCEL.get())
            .on_click(cx.listener(|menu, _, window, cx| {
                menu.reset = Confirmation::Closed;
                menu.focus_plan(window, cx);
                cx.notify();
            }));
        let spend = offer.map(|(offer, button)| {
            let text = button.get();
            self.action("reset-confirm", text, look, cx)
                .child(text)
                .on_click(cx.listener(move |menu, event: &ClickEvent, window, cx| {
                    if event.click_count() != 1
                        || !matches!(menu.reset, Confirmation::Asking(asked) if asked == offer)
                    {
                        return;
                    }
                    let sent = menu.model.update(cx, |m, cx| {
                        Offer::current(m) == Some(offer)
                            && offer.resets.offer.is_some_and(|id| m.use_reset(id, cx))
                    });
                    menu.reset = if sent {
                        Confirmation::Closed
                    } else {
                        Confirmation::Changed { refocus: false }
                    };
                    menu.focus_plan(window, cx);
                    cx.notify();
                }))
        });
        Some(
            div()
                .id("reset-question")
                .debug_selector(|| "reset-question".into())
                .flex()
                .flex_col()
                .gap(px(6.))
                .min_h_0()
                .child(
                    div()
                        .id("reset-details")
                        .role(Role::Status)
                        .aria_label(title.clone())
                        .aria_description(details.clone())
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(div().text_color(look.text).child(title))
                        .when(!details.is_empty(), |d| d.child(details)),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .gap(px(5.))
                        .justify_end()
                        .child(cancel)
                        .children(spend),
                )
                .into_any_element(),
        )
    }

    fn focus_plan(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.reset, Confirmation::Closed) {
            self.controls.focus("reset-cancel", window, cx);
        } else if Offer::current(self.model.read(cx)).is_some() {
            self.controls.focus("codex-resets", window, cx);
        } else {
            self.footer.focus(window, cx);
        }
    }
}
