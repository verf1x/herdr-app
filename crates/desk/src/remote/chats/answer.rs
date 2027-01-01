//! Question fields are local to the exact prompt and selected turn. Changing
//! either destroys the view, including its partially completed answers.
use super::{content::label, *};

pub(super) struct Answer {
    since: std::time::Instant,
    target: String,
    ask: Value,
    fields: Vec<Question>,
}

struct Question {
    picked: Vec<usize>,
    input: Entity<InputState>,
}

impl Answer {
    fn new(target: &str, ask: &Value, w: &mut Window, cx: &mut Context<Chats>) -> Option<Self> {
        id(ask)?;
        let questions = entries(&ask["questions"]);
        if questions.len() > 32
            || questions
                .iter()
                .any(|q| id(q).is_none() || entries(&q["options"]).len() > 128)
        {
            return None;
        }
        let fields = questions
            .iter()
            .map(|question| {
                let input = cx.new(|cx| {
                    let mut input = InputState::new(w, cx);
                    input.set_accessibility(
                        InputAccessibility::new(Some(Role::TextInput))
                            .with_label(Some(label(field(question, "text")).into())),
                    );
                    input.set_placeholder(tr::SSH_CUSTOM_ANSWER.get(), w, cx);
                    input
                });
                cx.subscribe(&input, |this, field, ev, cx| {
                    if matches!(ev, InputEvent::Change) {
                        if !field.read(cx).value().trim().is_empty()
                            && let Some(a) = this.current.as_mut().and_then(|c| c.answer.as_mut())
                            && let Some(ix) = a.fields.iter().position(|q| q.input == field)
                            && a.ask["questions"][ix]["multi"] != true
                        {
                            a.fields[ix].picked.clear();
                        }
                        cx.notify();
                    }
                })
                .detach();
                Question {
                    picked: vec![],
                    input,
                }
            })
            .collect();
        Some(Self {
            since: std::time::Instant::now(),
            target: target.to_owned(),
            ask: ask.clone(),
            fields,
        })
    }

    fn values(&self, cx: &App) -> Option<Value> {
        let mut out = json!({});
        for (ix, f) in self.fields.iter().enumerate() {
            let q = &self.ask["questions"][ix];
            let mut values = f
                .picked
                .iter()
                .map(|&n| field(&q["options"][n], "label").to_owned())
                .collect::<Vec<_>>();
            let typed = f.input.read(cx).value();
            if !typed.trim().is_empty() {
                values.push(typed.trim().to_owned());
            }
            if values.is_empty() || values.iter().any(|s| s.trim().is_empty()) {
                return None;
            }
            out[id(q)?] = json!(values);
        }
        (!self.fields.is_empty()).then_some(out)
    }

    fn choose(&mut self, ix: usize, option: usize, w: &mut Window, cx: &mut Context<Chats>) {
        let Some(f) = self.fields.get_mut(ix) else {
            return;
        };
        let q = &self.ask["questions"][ix];
        if option >= entries(&q["options"]).len() {
            return;
        }
        if let Some(at) = f.picked.iter().position(|n| *n == option) {
            f.picked.remove(at);
        } else {
            if q["multi"] != true {
                f.picked.clear();
                f.input.update(cx, |field, cx| field.set_value("", w, cx));
            }
            f.picked.push(option);
        }
        cx.notify();
    }
}

impl Chats {
    pub(super) fn answer(&mut self, target: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.current.as_mut().filter(|c| c.target() == Some(target)) else {
            return;
        };
        c.answer = Answer::new(target, &c.state["asks"][0], w, cx);
        if c.answer.is_some() {
            self.controls.focus("ssh-dismiss-answer", w, cx);
        } else {
            self.notice = Some(tr::UNAVAILABLE);
        }
        self.reset(cx);
    }

    fn reply(&mut self, target: &str, choice: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = &self.current else {
            return;
        };
        let Some(answer) = &current.answer else {
            return;
        };
        if answer.target != target || answer.ask != current.state["asks"][0] {
            return;
        }
        // A second click while opening a permission must not grant it.
        if answer.ask["kind"] != "question" && answer.since.elapsed() < Duration::from_millis(350) {
            return;
        }
        let mut data =
            json!({"op":"chat.answer","ask":answer.ask["id"],"target":target,"choice":choice});
        if answer.ask["kind"] == "question" {
            let Some(values) = answer.values(cx) else {
                return;
            };
            data["answers"] = values;
        }
        self.post(Call::Answer, data, w, cx);
    }

    pub(super) fn form(&self, a: &Answer, look: Look, cx: &Context<Self>) -> AnyElement {
        let mut form = div().flex().flex_none().flex_col().gap(px(8.)).child(
            self.button("ssh-dismiss-answer", tr::CANCEL, look, cx)
                .on_click(cx.listener(|this, _, w, cx| {
                    if let Some(c) = &mut this.current {
                        c.answer = None;
                    }
                    this.controls.focus("ssh-answer", w, cx);
                    this.reset(cx);
                })),
        );
        for key in ["title", "about", "detail"] {
            let text = field(&a.ask, key);
            if !text.is_empty() {
                form = form.child(div().flex_none().w_full().child(text.to_owned()));
            }
        }
        for (ix, q) in entries(&a.ask["questions"]).iter().enumerate() {
            let Some(f) = a.fields.get(ix) else {
                continue;
            };
            form = form.child(div().flex_none().child(field(q, "text").to_owned()));
            for (n, item) in entries(&q["options"]).iter().enumerate() {
                let target = a.target.clone();
                let picked = f.picked.contains(&n);
                let name = field(item, "label").to_owned();
                let extra = field(item, "description").to_owned();
                form = form.child(
                    self.controls
                        .item(("ssh-option", ix * 128 + n), look, cx)
                        .debug_selector(move || format!("ssh-option-{ix}-{n}"))
                        .role(if q["multi"] == true {
                            Role::CheckBox
                        } else {
                            Role::RadioButton
                        })
                        .aria_label(name.clone())
                        .aria_toggled(picked.into())
                        .p(px(7.))
                        .flex_none()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .bg(if picked { look.selected } else { look.hover })
                        .child(div().child(format!("{} {name}", if picked { "✓" } else { "○" })))
                        .when(!extra.is_empty(), |d| {
                            d.child(div().text_color(look.muted).child(extra))
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(a) = this.current.as_mut().and_then(|c| c.answer.as_mut())
                                && a.target == target
                            {
                                a.choose(ix, n, w, cx);
                            }
                        })),
                );
            }
            form = form.child(
                self.controls
                    .field(f.input.focus_handle(cx))
                    .debug_selector(move || format!("ssh-other-{ix}"))
                    .flex_none()
                    .bg(look.hover)
                    .rounded(px(6.))
                    .p(px(5.))
                    .child(Input::new(&f.input)),
            );
        }
        if self.waiting.is_none() {
            if a.ask["kind"] == "question" {
                if a.values(cx).is_some() {
                    let target = a.target.clone();
                    form = form.child(
                        self.button("ssh-submit", tr::SEND, look, cx)
                            .bg(look.selected)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.reply(&target, "allow", w, cx)
                            })),
                    );
                }
            } else {
                for (ix, choice) in entries(&a.ask["choices"]).iter().enumerate() {
                    let Some(key) = id(choice).map(str::to_owned) else {
                        continue;
                    };
                    let target = a.target.clone();
                    let name = field(choice, "label").to_owned();
                    form = form.child(
                        self.controls
                            .item(("ssh-choice", ix), look, cx)
                            .debug_selector(move || format!("ssh-choice-{ix}"))
                            .role(Role::Button)
                            .aria_label(name.clone())
                            .p(px(7.))
                            .flex_none()
                            .rounded(px(7.))
                            .bg(look.hover)
                            .hover(|s| s.bg(look.selected))
                            .cursor_pointer()
                            .child(name)
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.reply(&target, &key, w, cx)),
                            ),
                    );
                }
            }
        }
        form.into_any_element()
    }
}
