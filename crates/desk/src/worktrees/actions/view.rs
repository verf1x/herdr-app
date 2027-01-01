use super::*;
use feed::look::{Look, SMALL, mono};
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px};
use gpui_base::input::{Input, Textarea};

fn row() -> Div {
    div().flex().flex_none().items_center().gap(px(8.))
}

fn column() -> Div {
    div().flex().flex_col().flex_none().gap(px(8.))
}

fn heading(text: &'static str) -> Div {
    div()
        .pt(px(6.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn literal(text: &str, look: Look) -> Div {
    div()
        .flex_none()
        .w_full()
        .whitespace_normal()
        .font_family(mono())
        .bg(look.back)
        .rounded(px(7.))
        .p(px(9.))
        .child(text.to_owned())
}

fn name(tree: &Checkout) -> String {
    let branch = tree
        .branch
        .as_deref()
        .unwrap_or_else(|| tree.head.get(..10).unwrap_or_default());
    let mut line = if branch.is_empty() {
        tree.path.clone()
    } else {
        format!("{branch}   ·   {}", tree.path)
    };
    if tree.locked {
        line.push_str("   ·   ");
        line.push_str(tr::CHECKOUT_LOCKED.get());
    }
    line
}

impl Actions {
    fn button(
        &self,
        id: impl Into<String>,
        label: impl Into<String>,
        pick: Pick,
        cx: &Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let id = format!("project-{}", id.into());
        let label = label.into();
        let danger = matches!(
            pick,
            Pick::Confirm(Operation::Archive | Operation::Remove(_), _)
        );
        let primary = matches!(pick, Pick::Save | Pick::Confirm(_, false));
        let active = matches!(pick,Pick::Select(n) if self.target==n);
        let face = if danger {
            look.bad
        } else if primary {
            look.text
        } else if active {
            look.selected
        } else {
            look.raised
        };
        self.controls
            .item(SharedString::from(id.clone()), look, cx)
            .debug_selector(|| id)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .flex()
            .min_w_0()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if active { look.focus } else { face })
            .rounded(px(8.))
            .px(px(11.))
            .py(px(7.))
            .bg(face)
            .text_color(if primary { look.back } else { look.text })
            .cursor_pointer()
            .hover(move |s| {
                if primary {
                    s.opacity(0.85)
                } else {
                    s.bg(look.hover)
                }
            })
            .on_click(cx.listener(move |v, event: &gpui::ClickEvent, window, cx| {
                if !matches!(pick, Pick::Confirm(..)) || event.click_count() <= 1 {
                    v.pick(pick, window, cx);
                }
            }))
            .child(div().min_w_0().truncate().child(label))
            .into_any_element()
    }

    fn list(&self, inventory: &Inventory, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let tree = &inventory.trees[self.target];
        let mut rows = column().child(heading(tr::FOLDER.get()));
        for (n, item) in inventory.trees.iter().enumerate() {
            rows = rows.child(self.button(format!("tree-{n}"), name(item), Pick::Select(n), cx));
        }
        if tree.linked() && !tree.locked {
            rows = rows.child(row().child(self.button(
                "archive",
                tr::CHECKOUT_ARCHIVE.get(),
                Pick::Review(Operation::Archive),
                cx,
            )));
        }
        rows = rows
            .child(heading(tr::COMMANDS.get()))
            .child(div().text_color(look.muted).child(tr::ACTIONS_LOCAL.get()));
        for (n, action) in self.commands.iter().enumerate() {
            rows = rows.child(
                row()
                    .child(div().min_w_0().flex_1().child(self.button(
                        format!("review-{n}"),
                        action.name.clone(),
                        Pick::Review(Operation::Run(n)),
                        cx,
                    )))
                    .child(self.button(
                        format!("edit-{n}"),
                        tr::EDIT_VERB.get(),
                        Pick::Edit(Some(n)),
                        cx,
                    )),
            );
        }
        rows =
            rows.child(row().child(self.button("new", tr::ACTION_NEW.get(), Pick::Edit(None), cx)));
        if !inventory.archives.is_empty() {
            rows = rows.child(heading(tr::CHECKOUT_ARCHIVES.get()));
            for (n, item) in inventory.archives.iter().enumerate() {
                rows = rows.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(name(&item.checkout)),
                        )
                        .child(self.button(
                            format!("restore-{n}"),
                            tr::RESTORE.get(),
                            Pick::Review(Operation::Restore(n)),
                            cx,
                        )),
                );
            }
        }
        rows
    }

    fn editor(&self, index: Option<usize>, window: &Window, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let field = |id: &'static str, focused: bool| {
            div()
                .debug_selector(|| id.into())
                .w_full()
                .rounded(px(8.))
                .border_1()
                .border_color(if focused { look.focus } else { look.border })
                .bg(look.back)
                .px(px(10.))
                .py(px(8.))
        };
        let buttons = row()
            .when_some(index, |d, n| {
                d.child(self.button(
                    "delete",
                    tr::DELETE.get(),
                    Pick::Review(Operation::Remove(n)),
                    cx,
                ))
            })
            .child(div().flex_1())
            .child(self.button("cancel", tr::CANCEL.get(), Pick::Back, cx))
            .child(self.button("save", tr::SAVE.get(), Pick::Save, cx));
        column()
            .child(heading(tr::ACTION_NAME.get()))
            .child(
                field(
                    "project-name",
                    self.name.focus_handle(cx).is_focused(window),
                )
                .child(Input::new(&self.name)),
            )
            .child(heading(tr::COMMAND.get()))
            .child(
                field(
                    "project-command",
                    self.command.focus_handle(cx).is_focused(window),
                )
                .font_family(mono())
                .child(Input::new(&self.command)),
            )
            .child(heading(tr::ACTION_COPIES.get()))
            .child(
                div()
                    .text_color(look.muted)
                    .child(tr::ACTION_FILES_HINT.get()),
            )
            .child(
                field(
                    "project-files",
                    self.files.focus_handle(cx).is_focused(window),
                )
                .font_family(mono())
                .child(Textarea::new(&self.files)),
            )
            .child(buttons)
    }

    fn review(&self, op: Operation, inventory: &Inventory, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let tree = match op {
            Operation::Restore(n) => &inventory.archives[n].checkout,
            _ => &inventory.trees[self.target],
        };
        let mut view = column();
        let mut primary = true;
        let mut only = false;
        if !matches!(op, Operation::Remove(_)) {
            view = view
                .child(heading(tr::FOLDER.get()))
                .child(literal(&name(tree), look));
        }
        let label = match op {
            Operation::Run(n) => {
                let action = &self.commands[n];
                let copy = !action.files.is_empty();
                let run = !action.command.trim().is_empty();
                view = view
                    .child(heading(tr::ACTION_REVIEW.get()))
                    .child(action.name.clone());
                if copy {
                    view = view
                        .child(heading(tr::ACTION_COPIES.get()))
                        .child(literal(&tree.project, look))
                        .child(literal(&action.files.join("\n"), look))
                        .child(
                            div()
                                .text_color(look.muted)
                                .child(tr::ACTION_FILES_HINT.get()),
                        );
                }
                if run {
                    view = view.child(heading(tr::COMMAND.get())).child(
                        literal(&action.command, look).debug_selector(|| "project-literal".into()),
                    );
                }
                primary = !tree.locked && (!copy || tree.linked());
                only = !tree.locked && copy && run;
                if copy && run {
                    tr::ACTION_PREPARE_RUN
                } else if copy {
                    tr::ACTION_PREPARE
                } else {
                    tr::ACTION_COMMAND
                }
            }
            Operation::Archive => {
                view = view.child(tr::CHECKOUT_ARCHIVE_HINT.get());
                tr::CHECKOUT_ARCHIVE
            }
            Operation::Restore(n) => {
                if let Some(location) = inventory.archives[n].location() {
                    view = view
                        .child(heading(tr::CHECKOUT_STORED.get()))
                        .child(literal(&location, look));
                }
                view = view.child(tr::CHECKOUT_RESTORE_HINT.get());
                tr::RESTORE
            }
            Operation::Remove(n) => {
                view = view
                    .child(heading(tr::ACTION_NAME.get()))
                    .child(literal(&self.commands[n].name, look));
                tr::DELETE
            }
        };
        view.child(
            row()
                .flex_wrap()
                .justify_end()
                .child(self.button("back", tr::BACK.get(), Pick::Back, cx))
                .when(only, |d| {
                    d.child(self.button(
                        "command-only",
                        tr::ACTION_COMMAND_ONLY.get(),
                        Pick::Confirm(op, true),
                        cx,
                    ))
                })
                .when(primary, |d| {
                    d.child(self.button("confirm", label.get(), Pick::Confirm(op, false), cx))
                }),
        )
    }
}

impl Render for Actions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let mut body = column();
        if let Some(problem) = &self.problem {
            body = body.child(
                div()
                    .debug_selector(|| "project-problem".into())
                    .text_color(look.bad)
                    .whitespace_normal()
                    .child(problem.clone()),
            );
        }
        if self.busy {
            body = body.child(tr::ACTION_WORKING.get());
        } else if let Some(inventory) = &self.inventory {
            body = body.child(match self.screen {
                Screen::List => self.list(inventory, cx),
                Screen::Edit(n) => self.editor(n, window, cx),
                Screen::Review(op) => self.review(op, inventory, cx),
            });
        } else {
            body = body.child(self.button("retry", tr::TRY_AGAIN.get(), Pick::Refresh, cx));
        }
        div()
            .flex()
            .flex_col()
            .p(px(16.))
            .gap(px(10.))
            .text_size(px(SMALL))
            .w(px((f32::from(room.width) - 24.).clamp(1., 590.)))
            .max_h(px((f32::from(room.height) - 24.).max(1.)))
            .child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .child(tr::PROJECT_ACTIONS.get().trim_end_matches('…')),
                    )
                    .child(self.button("close", tr::CLOSE.get(), Pick::Close, cx)),
            )
            .child(
                div()
                    .id("action-list")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.controls.scroll)
                    .child(body),
            )
    }
}
