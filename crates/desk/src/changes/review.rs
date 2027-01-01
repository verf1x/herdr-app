use super::*;
use talk::review::State;

/// The mark belongs to a particular version and comparison, even when the
/// same path is visible under both the branch and the working tree.
impl ChangesView {
    pub(super) fn viewed(
        &self,
        n: usize,
        key: &Key,
        file: &Changed,
        look: Look,
        cx: &Context<Self>,
    ) -> AnyElement {
        let model = self.model.read(cx);
        let Some(c) = model.checkout() else {
            return Empty.into_any_element();
        };
        let on = model.desk.kept.panel.viewed(&c.root, key, &file.version);
        let tip = if on {
            tr::VIEWED_FILE.get()
        } else {
            tr::MARK_FILE_VIEWED.get()
        };
        let (key, version) = (key.clone(), file.version.clone());
        div()
            .id(("viewed", n))
            .debug_selector(|| format!("viewed-{n}"))
            .role(gpui::Role::Button)
            .aria_label(format!("{tip} · {}", file.path))
            .flex_none()
            .flex()
            .justify_center()
            .items_center()
            .size(px(19.))
            .rounded(px(5.))
            .cursor_pointer()
            .when(on, |d| d.bg(look.good.opacity(0.13)))
            .hover(|d| d.bg(look.hover))
            .child(icon(
                if on { "check" } else { "square" },
                12.,
                if on { look.good } else { look.dim },
            ))
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
            .on_click(cx.listener(move |v, _, _, cx| {
                cx.stop_propagation();
                v.model
                    .update(cx, |m, cx| m.mark_viewed(&key, &version, cx));
            }))
            .into_any_element()
    }

    pub(super) fn review_bar(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.model.read(cx).checkout()?;
        let View::Turn { chat, .. } = &c.view else {
            return None;
        };
        let bar = div()
            .flex()
            .flex_none()
            .flex_col()
            .border_t_1()
            .border_color(look.border)
            .px(px(12.))
            .py(px(6.))
            .gap(px(5.))
            .text_size(px(12.))
            .line_height(px(17.));
        let close = || {
            button("dismiss-restore".into(), "x", tr::CANCEL.get(), look)
                .debug_selector(|| "dismiss-restore".into())
                .on_click(
                    cx.listener(|v, _, _, cx| v.model.update(cx, |m, cx| m.dismiss_restore(cx))),
                )
        };
        if let Some(why) = &c.review.warning {
            let why = why.clone();
            return Some(
                bar.debug_selector(|| "review-warning".into())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("review-problem")
                                    .flex_1()
                                    .min_w_0()
                                    .role(gpui::Role::Status)
                                    .aria_label(why.clone())
                                    .truncate()
                                    .tooltip(feed::says(why.clone()))
                                    .text_color(look.bad)
                                    .child(why),
                            )
                            .child(close()),
                    )
                    .into_any_element(),
            );
        }
        let turn = c.selected_turn()?;
        let id = turn.id.clone();
        let button_text = |id: &'static str, words: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(words)
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .rounded(px(6.))
                .py(px(5.))
                .px(px(8.))
                .text_color(look.text)
                .hover(move |d| {
                    d.bg(if id == "confirm-restore" {
                        look.works
                    } else {
                        look.hover
                    })
                })
                .child(words)
        };
        if let Some(prompt) = &c.review.prompt {
            let token = prompt.token.clone();
            let words = match (turn.rewound_to(), prompt.undo) {
                (Some(_), true) => tr::UNDO_REWIND_NOTICE.get(),
                (Some(_), false) => tr::REDO_REWIND_NOTICE.get(),
                (None, false) => tr::RESTORE_TURN_NOTICE.get(),
                (None, true) => tr::UNDO_TURN_NOTICE.get(),
            };
            let first = c
                .sections
                .iter()
                .flat_map(|s| &s.files)
                .take(3)
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let summary = format!(
                "{} · {} ({}) · {}{}",
                turn_label(turn),
                tr::FILES.get(),
                turn.count,
                first,
                if turn.count > 3 { "…" } else { "" }
            );
            return Some(
                bar.debug_selector(|| "restore-preview".into())
                    .child(
                        div()
                            .id("restore-files")
                            .debug_selector(|| format!("restore-files-{}", turn.count))
                            .role(gpui::Role::Status)
                            .aria_label(summary.clone())
                            .truncate()
                            .text_color(look.text)
                            .child(summary),
                    )
                    .child(div().text_color(look.muted).child(words))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(5.))
                            .child(button_text("cancel-restore", tr::CANCEL.get()).on_click(
                                cx.listener(|v, _, _, cx| {
                                    v.model.update(cx, |m, cx| m.dismiss_restore(cx))
                                }),
                            ))
                            .child(
                                button_text("confirm-restore", tr::CONFIRM.get())
                                    .bg(look.text)
                                    .text_color(look.back)
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.model.update(cx, |m, cx| {
                                            m.restore_turn(&id, Some(&token), cx)
                                        })
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let pos = c.review.turns.iter().position(|t| t.id == id)?;
        let go = |index: usize, what: &'static str, mark: &'static str, words: &'static str| {
            let next = c.review.turns.get(index);
            let chat = chat.clone();
            let who = next.map(|t| t.id.clone());
            button(what.into(), mark, words, look)
                .debug_selector(|| what.into())
                .when(next.is_none(), |d| d.opacity(0.35).cursor_default())
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(id) = &who {
                        v.model.update(cx, |m, cx| {
                            m.choose_view(
                                View::Turn {
                                    chat: chat.clone(),
                                    id: Some(id.clone()),
                                },
                                cx,
                            )
                        })
                    }
                }))
        };
        let row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(go(
                pos + 1,
                "previous-turn",
                "chevron-left",
                tr::PREVIOUS_TURN.get(),
            ))
            .child(go(
                pos.wrapping_sub(1),
                "next-turn",
                "chevron-right",
                tr::NEXT_TURN.get(),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.dim)
                    .child(ago(turn.at, feed::now())),
            );
        let label = match turn.state {
            State::Interrupted => Some(tr::RESUME_RESTORE.get()),
            // A combined record is first shown after restoring the old files.
            State::Ready if turn.rewound_to().is_some() => Some(if turn.restored {
                tr::UNDO_REWIND.get()
            } else {
                tr::REDO_REWIND.get()
            }),
            State::Ready if turn.restored => Some(tr::RESTORE_AFTER_TURN.get()),
            State::Ready => Some(tr::BEFORE_TURN.get()),
            _ => None,
        };
        let row = if c.review.busy() {
            row.child(tr::LOADING.get())
        } else if let Some(label) = label.filter(|_| turn.count > 0) {
            row.child(
                button_text("restore-turn", label)
                    .bg(look.selected)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.model.update(cx, |m, cx| m.restore_turn(&id, None, cx))
                    })),
            )
        } else {
            row
        };
        Some(
            bar.child(row)
                .when(turn.state == State::Overlap, |d| {
                    d.child(div().text_color(look.muted).child(tr::SHARED_TURN.get()))
                })
                .into_any_element(),
        )
    }
}
