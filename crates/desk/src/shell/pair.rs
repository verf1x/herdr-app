//! Both columns keep their own feed, scroll position and watch. Only the
//! active one owns the field, permission card, files and keyboard actions.
use super::*;
use talk::wire::Row;

impl Shell {
    pub(super) fn conversations(
        &mut self,
        look: Look,
        window: &Window,
        shift: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wide = width >= 2. * crate::panel::TALK;
        if self.model.read(cx).two_columns != wide {
            self.model
                .update(cx, |model, cx| model.fit_columns(wide, cx));
        }
        let model = self.model.read(cx);
        let (Some((row, left)), Some(active)) = (model.desk.beside(), model.desk.open()) else {
            return self.page(look, window, shift, cx);
        };
        if !wide {
            return self.page(look, window, shift, cx);
        }
        let other = model.other().map(|o| o.feed.clone());
        // Do not mount this column twice as a placeholder during an opening.
        if let Some(feed) = &other
            && self.last.as_ref().is_some_and(|last| last == feed)
        {
            self.last = None;
        }
        let active = column(active, true, look);
        let other = self.reading(row, other, look, cx);
        let active = active
            .child(self.page(look, window, 0., cx))
            .into_any_element();
        let columns = if left {
            [other, active]
        } else {
            [active, other]
        };
        div()
            .flex()
            .size_full()
            .gap(px(1.))
            .bg(look.border)
            .children(columns)
            .into_any_element()
    }

    fn reading(
        &self,
        row: &Row,
        feed: Option<Entity<Feed>>,
        look: Look,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = row.chat.clone();
        let model = self.model.read(cx);
        let draft = model
            .desk
            .kept
            .drafts
            .iter()
            .any(|(chat, d)| chat == &id && !d.is_empty());
        let status = crate::mark(row).map(side::mark_words);
        let mut detail = status.unwrap_or_default().to_owned();
        if status.is_some() && !row.line.is_empty() {
            detail.push_str(" · ");
            detail.push_str(&feed::acts::line(&row.line, 160));
        }
        if draft {
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(tr::DRAFT.get());
        }
        let view = match feed {
            None => blank(tr::READING_CONVERSATION.get().into(), look),
            Some(feed) if feed.read(cx).is_empty() => {
                blank(tr::WRITE_FIRST_MESSAGE.get().into(), look)
            }
            Some(feed) => gpui::AnyView::from(feed)
                .cached(StyleRefinement::default().size_full())
                .retain_children()
                .into_any_element(),
        };
        let label = format!("{} · {}", tr::FOCUS_OTHER.get(), called(&row.title));
        let drop_id = id.clone();
        let activate = div()
            .id(gpui::ElementId::Name(format!("focus-thread-{id}").into()))
            .debug_selector(|| "other-thread".into())
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_description(detail.clone())
            .aria_keyshortcuts(crate::keys::hint("other-thread"))
            .absolute()
            .size_full()
            // A first click focuses the pane. It never clicks through to a
            // link, an edit action or the next question. Scrolling stays local.
            .block_mouse_except_scroll()
            .cursor_pointer()
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.model.update(cx, |model, cx| {
                    if model.desk.beside().is_some_and(|(r, _)| r.chat == id) {
                        model.focus_other(cx);
                    }
                })
            }))
            .on_drop(cx.listener(move |shell, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                if shell
                    .model
                    .read(cx)
                    .desk
                    .beside()
                    .is_none_or(|(r, _)| r.chat != drop_id)
                {
                    return;
                }
                shell.model.update(cx, Model::focus_other);
                let id = drop_id.clone();
                let paths = paths.paths().to_vec();
                let model = shell.model.clone();
                let composer = shell.composer.clone();
                cx.defer(move |cx| {
                    if model.read(cx).desk.page.chat() == Some(&id) {
                        composer.update(cx, |composer, cx| composer.attach(&paths, cx));
                    }
                });
            }));
        let pane = column(row, false, look)
            .child(div().flex_1().min_h_0().w_full().child(view))
            .when(!detail.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "other-status".into())
                        .flex_none()
                        .w_full()
                        .p_3()
                        .truncate()
                        .text_size(px(SMALL))
                        .text_color(if row.status == talk::Status::Blocked {
                            look.asks
                        } else {
                            look.muted
                        })
                        .child(detail),
                )
            })
            .child(activate);
        let Some(retry) = self.retry_button(&row.chat, look, cx) else {
            return pane.into_any_element();
        };
        // Keep retry outside the first-click overlay. It requests a fresh
        // page without switching the field to this conversation.
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(look.back)
            .child(pane.min_h_0())
            .child(retry)
            .into_any_element()
    }
}

fn column(row: &Row, active: bool, look: Look) -> gpui::Div {
    let title = format!(
        "{} · {}",
        called(&row.title),
        side::thread_place(row, false)
    );
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .bg(look.back)
        .child(
            div()
                .id(gpui::ElementId::Name(format!("pane-{}", row.chat).into()))
                .debug_selector(|| format!("pane-{}", row.chat))
                .role(gpui::Role::Heading)
                .aria_label(title.clone())
                .flex_none()
                .w_full()
                .truncate()
                .px_3()
                .py_1()
                .text_size(px(SMALL))
                .text_color(if active { look.text } else { look.muted })
                .border_b_2()
                .border_color(if active { look.focus } else { look.border })
                .child(title),
        )
}
