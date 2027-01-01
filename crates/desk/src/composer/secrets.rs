//! Only the visible private form owns its fields. A request never opens
//! a dialog, takes focus, or decides a destination by itself.
mod target;
use super::*;
use crate::{Engine, over};
use gpui_base::input::{Input, InputAccessibility, InputState};
use talk::secrets::{Card, Form};
use target::Target;
use zeroize::Zeroizing;

const VALUE: usize = 16 * 1024;

impl Composer {
    pub(super) fn secret_banner(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let card = model.secret_card()?;
        if model.secret_busy() {
            return None;
        }
        let ticket = card.ticket.clone();
        let other = ticket.clone();
        let title = format!("{} · {}", tr::PRIVATE_REQUEST.get(), card.agent);
        Some(
            div()
                .flex()
                .gap(px(4.))
                .items_center()
                .mx(px(6.))
                .child(
                    pill("private-request", &title, look)
                        .flex_1()
                        .min_w_0()
                        .child(icon("shield", 14., look.dim))
                        .child(div().truncate().child(title))
                        .on_click(cx.listener(move |me, _, window, cx| {
                            let model = me.model.read(cx);
                            let Some(card) = model
                                .secret_card()
                                .filter(|c| c.ticket == ticket && !model.secret_busy())
                                .cloned()
                            else {
                                return;
                            };
                            let state = me.model.clone();
                            over::open(
                                &me.model,
                                "private-form",
                                over::Place::Center,
                                window,
                                cx,
                                move |window, cx| Private::new(state, card, window, cx),
                            );
                        })),
                )
                .child(
                    pill("private-decline", tr::DECLINE.get(), look)
                        .child(tr::DECLINE.get())
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.model.update(cx, |m, cx| {
                                m.finish_secret(&other, false);
                                cx.notify()
                            });
                        })),
                )
                .into_any_element(),
        )
    }
}

struct Private {
    model: Entity<Model>,
    card: Card,
    controls: over::Controls,
    fields: Vec<Entity<InputState>>,
    target: Option<Target>,
    choosing: bool,
    problem: Option<&'static str>,
    ready: Option<Zeroizing<Vec<u8>>>,
    committed: bool,
}

fn acceptable(s: &str) -> bool {
    s.len() <= VALUE
        && !s.ends_with('\\')
        && !s.contains('\'')
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// No expansion or escaping. Shell metacharacters stay inside single quotes.
fn contents(form: &Form, values: &[Zeroizing<String>]) -> Option<Zeroizing<Vec<u8>>> {
    if !form.valid()
        || values.len() != form.names.len()
        || values.iter().any(|v| v.trim().is_empty() || !acceptable(v))
    {
        return None;
    }
    let length = form
        .names
        .iter()
        .zip(values)
        .map(|(key, value)| key.len() + value.len() + 4)
        .sum();
    let mut bytes = Zeroizing::new(Vec::with_capacity(length));
    for (name, value) in form.names.iter().zip(values) {
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(b"='");
        bytes.extend_from_slice(value.as_bytes());
        bytes.extend_from_slice(b"'\n");
    }
    Some(bytes)
}

impl Private {
    fn new(model: Entity<Model>, card: Card, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = card
            .form
            .names
            .iter()
            .map(|name| {
                let field = cx.new(|cx| {
                    let mut state = InputState::new(window, cx)
                        .masked(true)
                        .validate(|s, _| s.len() <= VALUE);
                    state.set_accessibility(
                        InputAccessibility::new(Some(gpui::Role::PasswordInput))
                            .with_label(Some(name.clone().into()))
                            .with_value_exposed(false),
                    );
                    state
                });
                cx.subscribe(&field, |me: &mut Private, _, change, cx| {
                    if matches!(change, InputEvent::Change) && me.problem.take().is_some() {
                        cx.notify();
                    }
                })
                .detach();
                field
            })
            .collect();
        cx.observe_in(&model, window, |me: &mut Private, _, window, cx| {
            me.changed(window, cx)
        })
        .detach();
        cx.on_release(|me, cx| {
            if !me.committed {
                me.model.update(cx, |m, cx| {
                    m.finish_secret(&me.card.ticket, false);
                    cx.notify()
                });
            }
        })
        .detach();
        Self {
            model,
            card,
            controls: Default::default(),
            fields,
            target: None,
            choosing: false,
            problem: None,
            ready: None,
            committed: false,
        }
    }

    fn current(&self, cx: &Context<Self>) -> bool {
        let model = self.model.read(cx);
        model.desk.engine == Engine::Here
            && model.secret_card() == Some(&self.card)
            && model
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if !self.current(cx) || self.choosing || self.ready.is_some() {
            return;
        }
        let model = self.model.read(cx);
        let Some(row) = model.desk.row(&self.card.chat) else {
            return;
        };
        let work = PathBuf::from(&row.folder);
        let home = model
            .home_folder()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let picked = cx.prompt_for_new_path(&home, Some("private.env"));
        self.choosing = true;
        self.target = None;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let choice = match picked.await {
                Ok(Ok(Some(path))) => Some(
                    cx.background_spawn(async move { Target::choose(&path, &work).ok() })
                        .await,
                ),
                Ok(Ok(None)) => None,
                _ => Some(None),
            };
            let _ = this.update(cx, |me, cx| {
                me.choosing = false;
                if !me.current(cx) {
                    return;
                }
                if let Some(chosen) = choice {
                    if chosen.is_none() {
                        me.problem = Some(tr::PRIVATE_LOCATION.get());
                    }
                    me.target = chosen;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.current(cx) || self.choosing || self.ready.is_some() || self.target.is_none() {
            return;
        }
        let values = self
            .fields
            .iter()
            .map(|f| Zeroizing::new(f.read(cx).text().to_string()))
            .collect::<Vec<_>>();
        let Some(bytes) = contents(&self.card.form, &values) else {
            self.problem = Some(tr::PRIVATE_VALUE.get());
            cx.notify();
            return;
        };
        if self
            .model
            .update(cx, |m, _| m.claim_secret(&self.card.ticket))
        {
            self.ready = Some(bytes);
            self.problem = None;
            cx.notify();
        }
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.committed {
            return;
        }
        if !self.current(cx) {
            if self
                .model
                .read(cx)
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
            {
                // The caller can withdraw while the user is still typing.
                // Only an explicit dismissal may return focus to the draft.
                window.blur(cx);
                self.model.update(cx, |m, cx| {
                    m.over = None;
                    cx.notify();
                });
            }
            return;
        }
        let ticket = &self.card.ticket;
        if !self.model.read(cx).secret_granted(ticket) {
            return;
        }
        let (Some(target), Some(bytes)) = (self.target.take(), self.ready.take()) else {
            return;
        };
        // Input can change while a receipt is in flight. Never substitute
        // new text for the bytes confirmed by the person.
        self.committed = true;
        let ticket = ticket.clone();
        let model = self.model.downgrade();
        let write = cx.background_spawn(async move { target.write(&bytes).is_ok() });
        cx.spawn(async move |_, cx| {
            let saved = write.await;
            let _ = model.update(cx, |m, cx| {
                m.finish_secret(&ticket, saved);
                if saved {
                    m.say(tr::PRIVATE_SAVED.get().into(), cx)
                } else {
                    m.failure(tr::PRIVATE_FAILED.get().into(), cx)
                }
                cx.notify();
            });
        })
        .detach();
        over::close(&self.model, window, cx);
    }
}

impl Render for Private {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let action = |id: &'static str, label: &'static str| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .h(px(32.))
                .px(px(10.))
                .rounded(px(7.))
                .bg(look.hover)
                .hover(|s| s.bg(look.selected))
                .cursor_pointer()
                .child(label)
        };
        let row = || div().flex().flex_none().items_center().gap(px(8.));
        let waiting = self.ready.is_some() || self.choosing;
        let mut body = div()
            .id("private-values")
            .w(px(450.))
            .max_w((room.width - px(24.)).max(px(120.)))
            .max_h((room.height - px(90.)).max(px(105.)))
            .track_scroll(&self.controls.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p(px(15.))
            .gap(px(10.))
            .text_size(px(SMALL))
            .child(
                row()
                    .child(icon("shield", 16., look.dim))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!(
                                "{} · {}",
                                tr::PRIVATE_REQUEST.get(),
                                self.card.agent
                            )),
                    )
                    .child(
                        action("private-cancel", tr::DECLINE.get())
                            .on_click(cx.listener(|me, _, w, cx| over::close(&me.model, w, cx))),
                    ),
            )
            .when(!self.card.form.purpose.is_empty(), |d| {
                d.child(div().flex_none().child(format!(
                    "{} {}",
                    tr::PRIVATE_PURPOSE.get(),
                    self.card.form.purpose
                )))
            })
            .child(
                div()
                    .text_color(look.muted)
                    .flex_none()
                    .child(tr::PRIVATE_INFO.get()),
            );
        if !waiting {
            body = body.child(
                action("private-pick", tr::PRIVATE_PICK.get())
                    .on_click(cx.listener(|me, _, _, cx| me.choose(cx))),
            );
        }
        if let Some(target) = &self.target {
            body = body.child(
                div()
                    .debug_selector(|| "private-target".into())
                    .flex_none()
                    .child(target.path.to_string_lossy().into_owned()),
            );
        }
        if !waiting {
            for (i, (field, name)) in self.fields.iter().zip(&self.card.form.names).enumerate() {
                body = body.child(div().flex_none().child(name.clone())).child(
                    div()
                        .debug_selector(move || format!("private-field-{i}"))
                        .flex_none()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(look.border)
                        .bg(look.back)
                        .text_size(px(TEXT))
                        .capture_action(cx.listener(|me, _: &Paste, _, cx| {
                            // A single-line editor would otherwise concatenate
                            // pasted lines, silently changing a credential.
                            let valid = cx
                                .read_from_clipboard()
                                .and_then(|item| item.text())
                                .map(Zeroizing::new)
                                .is_some_and(|s| acceptable(&s));
                            if !valid {
                                cx.stop_propagation();
                                me.problem = Some(tr::PRIVATE_VALUE.get());
                                cx.notify();
                            }
                        }))
                        .on_action(|_: &Enter, _, _| {})
                        .child(Input::new(field)),
                );
            }
        }
        if let Some(problem) = self.problem {
            body = body.child(
                div()
                    .debug_selector(|| "private-error".into())
                    .flex_none()
                    .text_color(look.muted)
                    .child(problem),
            );
        }
        if self.target.is_some() && !waiting {
            body = body.child(
                action("private-save", tr::PRIVATE_SAVE.get())
                    .on_click(cx.listener(|me, _, _, cx| me.confirm(cx))),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_private_file_contains_literal_single_line_values_only() {
        let form = Form {
            names: vec!["SHOP".into(), "SITE".into()],
            purpose: String::new(),
        };
        let make = |s: &str| {
            contents(
                &form,
                &[Zeroizing::new(s.to_owned()), Zeroizing::new("one".into())],
            )
        };
        assert_eq!(
            make(" $CART # two ").unwrap().as_slice(),
            b"SHOP=' $CART # two '\nSITE='one'\n"
        );
        for bad in [
            "",
            "  ",
            "a\nb",
            "a\rb",
            "a'b",
            "two\\",
            "two\0",
            &"x".repeat(VALUE + 1),
        ] {
            assert!(make(bad).is_none());
        }
        assert!(contents(&form, &[]).is_none());
    }
}
