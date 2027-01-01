//! Open the preview and choose to make one request. A reply stays a
//! suggestion until a second, separate confirmation of the proposed name.
use super::*;
use gpui::{AnyElement, App, Role};
use gpui_base::input::InputAccessibility;
use std::time::Duration;
use talk::naming::{self, Outcome, Proposal, Target};

pub(super) struct Review {
    expected: Target,
    model: String,
    subject: Entity<InputState>,
    style: Entity<InputState>,
    pending: Option<(u64, gpui::Task<()>)>,
    shown: Option<(Proposal, String)>,
    outcome: Option<Outcome>,
}

fn input(
    label: tr::Text,
    text: String,
    window: &mut Window,
    cx: &mut Context<Rename>,
) -> Entity<InputState> {
    let field = cx.new(|cx| {
        let mut input = InputState::new(window, cx);
        input.set_accessibility(
            InputAccessibility::new(Some(Role::TextInput)).with_label(Some(label.get().into())),
        );
        input.set_placeholder(label.get(), window, cx);
        input.set_value(text, window, cx);
        input
    });
    cx.subscribe(&field, |_, _, event, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify()
        }
    })
    .detach();
    field
}

fn target(rename: &Rename, cx: &App) -> Option<Target> {
    if rename.console
        || rename.past.is_some()
        || client::wsl::current().is_some()
        || crate::launch::in_wsl()
    {
        return None;
    }
    let m = rename.model.read(cx);
    if m.remote_machine().is_some() {
        return None;
    }
    Target::new(m.desk.row(&rename.chat)?)
}

fn models(rename: &Rename, cx: &App) -> Vec<String> {
    // The title helper accepts one model id, so an ambiguous catalogue
    // must not let a model meant for another provider reach it.
    let mut providers = rename
        .model
        .read(cx)
        .desk
        .agents
        .iter()
        .filter(|a| a.installed && a.can.titles);
    let (Some(provider), None) = (providers.next(), providers.next()) else {
        return vec![];
    };
    let mut ids = provider
        .models
        .iter()
        .filter(|m| naming::valid_model(&m.id))
        .map(|m| m.id.clone())
        .collect::<Vec<_>>();
    if let Some(i) = ids
        .iter()
        .position(|id| Some(id) == provider.usual.model.as_ref())
    {
        ids.rotate_left(i);
    }
    ids
}

impl Review {
    fn proposal(&self, cx: &App) -> Proposal {
        Proposal {
            target: self.expected.clone(),
            model: self.model.clone(),
            subject: self.subject.read(cx).value().trim().into(),
            style: self.style.read(cx).value().trim().into(),
        }
    }

    fn envelope(&self, rename: &Rename, cx: &App) -> (Proposal, String) {
        (self.proposal(cx), rename.field.read(cx).value().to_string())
    }
}

impl Rename {
    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.is_some() || self.pending.is_some() {
            return;
        }
        let Some(expected) = target(self, cx) else {
            return;
        };
        let Some(model) = models(self, cx).into_iter().next() else {
            return;
        };
        let words = self
            .model
            .read(cx)
            .here()
            .filter(|o| o.chat == self.chat)
            .and_then(|o| o.feed.read(cx).latest().said().next().map(naming::subject))
            .unwrap_or_else(|| naming::subject(&self.field.read(cx).value()));
        let subject = input(tr::TITLE_SUBJECT, words, window, cx);
        let style = input(tr::TITLE_STYLE, String::new(), window, cx);
        subject.focus_handle(cx).focus(window, cx);
        self.review = Some(Review {
            expected,
            model,
            subject,
            style,
            pending: None,
            shown: None,
            outcome: None,
        });
        cx.notify();
    }

    fn cycle(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let models = models(self, cx);
        if let Some(review) = &mut self.review
            && review.pending.is_none()
            && let Some(i) = models.iter().position(|id| *id == review.model)
        {
            review.model = models[(i + 1) % models.len()].clone();
            review.shown = None;
            review.outcome = None;
            cx.notify();
        }
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = &self.review else { return };
        if self.pending.is_some()
            || review.pending.is_some()
            || target(self, cx).as_ref() != Some(&review.expected)
            || !models(self, cx).contains(&review.model)
        {
            return;
        }
        let envelope = review.envelope(self, cx);
        if envelope.0.prompt().is_none() || self.model.update(cx, |m, cx| m.wait_for_engine(cx)) {
            return;
        }
        let ticket = uuid::Uuid::new_v4().as_u64_pair().0;
        let timer = cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(40))
                .await;
            let _ = weak.update(cx, |rename, cx| {
                rename.received(ticket, Outcome::Unavailable, cx)
            });
        });
        let review = self.review.as_mut().expect("preview open");
        // The confirmation button disappears while the request is pending.
        // Keep Escape and Tab within this form.
        review.subject.focus_handle(cx).focus(window, cx);
        review.pending = Some((ticket, timer));
        review.outcome = None;
        review.shown = Some(envelope.clone());
        self.model
            .update(cx, |m, _| m.suggest_title(ticket, envelope.0));
        cx.notify();
    }

    pub(super) fn received(&mut self, ticket: u64, outcome: Outcome, cx: &mut Context<Self>) {
        let Some(review) = &self.review else { return };
        if review.pending.as_ref().map(|(id, _)| *id) != Some(ticket) {
            return;
        }
        let current = target(self, cx).as_ref() == Some(&review.expected)
            && review.shown.as_ref() == Some(&review.envelope(self, cx));
        let review = self.review.as_mut().unwrap();
        review.pending = None;
        review.outcome = Some(if current { outcome } else { Outcome::Changed });
        cx.notify();
    }

    fn accept_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = &self.review else { return };
        let Some(Outcome::Suggested(name)) = &review.outcome else {
            return;
        };
        let envelope = review.envelope(self, cx);
        if self.pending.is_some()
            || review.pending.is_some()
            || target(self, cx).as_ref() != Some(&review.expected)
            || review.shown.as_ref() != Some(&envelope)
            || naming::clean(name).as_ref() != Some(name)
        {
            return;
        }
        self.field.focus_handle(cx).focus(window, cx);
        self.pending = self.model.update(cx, |m, cx| {
            if m.wait_for_engine(cx) {
                return None;
            }
            Some((
                m.rename_if(review.expected.clone(), name.clone()),
                envelope.1.trim().into(),
            ))
        });
        cx.notify();
    }

    fn control(
        &self,
        id: &'static str,
        label: &str,
        click: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        self.controls
            .item(id, look, cx)
            .debug_selector(|| id.into())
            .role(Role::Button)
            .aria_label(label.to_owned())
            .rounded(px(7.))
            .px(px(9.))
            .py(px(6.))
            .min_w_0()
            .cursor_pointer()
            .bg(look.raised)
            .hover(move |s| s.bg(look.hover))
            .on_click(cx.listener(move |v, _, w, cx| click(v, w, cx)))
            .child(div().truncate().child(label.to_owned()))
            .into_any_element()
    }

    pub(super) fn suggestion(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let look = Look::of(cx);
        let models = models(self, cx);
        let target = target(self, cx);
        let Some(review) = &self.review else {
            return (target.is_some() && !models.is_empty()).then(|| {
                self.control("title-preview", tr::TITLE_PREVIEW.get(), Self::preview, cx)
            });
        };
        let row = |text: &str| {
            div()
                .flex_none()
                .text_color(look.muted)
                .whitespace_normal()
                .child(text.to_owned())
                .into_any_element()
        };
        if target.as_ref() != Some(&review.expected) {
            return Some(row(tr::TITLE_CHANGED.get()));
        }
        let label = format!("Codex · {}", review.model);
        let proposal = review.proposal(cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .flex_none()
            .child(self.control("title-model", &label, Self::cycle, cx));
        let field = |id: &'static str, field: &Entity<InputState>| {
            div()
                .debug_selector(|| id.into())
                .flex_none()
                .rounded(px(7.))
                .bg(look.back)
                .border_1()
                .border_color(look.border)
                .px(px(9.))
                .py(px(6.))
                .on_action(|_: &Enter, _, _| {})
                .child(Input::new(field))
        };
        body = body
            .child(row(tr::TITLE_SUBJECT.get()))
            .child(field("title-subject", &review.subject))
            .child(field("title-style", &review.style));
        if !models.contains(&proposal.model) {
            return Some(
                body.child(row(tr::TITLE_UNAVAILABLE.get()))
                    .into_any_element(),
            );
        }
        let Some(prompt) = proposal.prompt() else {
            return Some(body.child(row(tr::TITLE_LENGTH.get())).into_any_element());
        };
        body = body.child(row(tr::TITLE_CHARGE.get())).child(
            div()
                .id("title-prompt")
                .debug_selector(|| "title-prompt".into())
                .max_h(px(100.))
                .overflow_y_scroll()
                .text_size(px(12.))
                .whitespace_normal()
                .child(prompt),
        );
        if review.pending.is_some() || self.pending.is_some() {
            return Some(body.child(row(tr::TITLE_WAIT.get())).into_any_element());
        }
        let same = review.shown.as_ref() == Some(&review.envelope(self, cx));
        if let Some(outcome) = review.outcome.as_ref().filter(|_| same) {
            match outcome {
                Outcome::Changed => body = body.child(row(tr::TITLE_CHANGED.get())),
                Outcome::Unavailable => body = body.child(row(tr::TITLE_UNAVAILABLE.get())),
                Outcome::Busy => body = body.child(row(tr::TITLE_BUSY.get())),
                Outcome::Suggested(name) => {
                    body = body
                        .child(div().text_size(px(TEXT)).child(name.clone()))
                        .child(self.control(
                            "title-accept",
                            tr::TITLE_ACCEPT.get(),
                            Self::accept_title,
                            cx,
                        ));
                }
            }
        }
        Some(
            body.child(self.control(
                "title-generate",
                tr::TITLE_GENERATE.get(),
                Self::generate,
                cx,
            ))
            .into_any_element(),
        )
    }
}
