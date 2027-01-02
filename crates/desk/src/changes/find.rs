//! Find changed paths and lines without disturbing chat search or drafts.
use super::*;
use gpui::{Focusable, KeyBinding, actions};
use gpui_base::input::{Input, InputEvent, InputState};

actions!(change_search, [GoBack, GoForward, EndFind]);

pub(crate) fn keys(cx: &mut App) {
    let within = Some("ChangeSearch > Input");
    cx.bind_keys([
        KeyBinding::new("enter", GoForward, within),
        KeyBinding::new("down", GoForward, within),
        KeyBinding::new("shift-enter", GoBack, within),
        KeyBinding::new("up", GoBack, within),
        KeyBinding::new("escape", EndFind, within),
    ]);
}

pub(super) struct Bar {
    root: String,
    view: View,
    field: Entity<InputState>,
    delay: Option<Task<()>>,
    _hears: Subscription,
}

impl ChangesView {
    pub(super) fn follow_search(&mut self, model: &Model) {
        if let Some(bar) = &self.search
            && (!model.front
                || model.desk.kept.panel.tab != Some(Tab::Changes)
                || model
                    .checkout()
                    .is_none_or(|c| c.view != bar.view || c.root != bar.root))
        {
            self.search = None;
        }
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.search
            .as_ref()
            .is_some_and(|s| s.field.focus_handle(cx).is_focused(window))
    }

    pub(crate) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.search {
            bar.field.focus_handle(cx).focus(window, cx);
            bar.field
                .update(cx, |field, cx| field.select_all(window, cx));
            return;
        }
        let model = self.model.read(cx);
        let Some(c) = model.checkout() else { return };
        let (root, view) = (c.root.clone(), c.view.clone());
        let field = crate::words::search_field(&self.model, tr::FIND_IN_CHANGES, window, cx);
        let hears = cx.subscribe(&field, |v, _, event, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let Some(bar) = &mut v.search else { return };
            // Cancel pending batches as soon as the previous text changes.
            v.model.update(cx, |m, cx| m.search_changes("", cx));
            bar.delay = Some(cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = view.update(cx, |v, cx| {
                    let Some(bar) = &v.search else { return };
                    let query = bar.field.read(cx).value().trim().to_owned();
                    v.model.update(cx, |m, cx| m.search_changes(&query, cx));
                });
            }));
        });
        field.focus_handle(cx).focus(window, cx);
        self.search = Some(Bar {
            root,
            view,
            field,
            delay: None,
            _hears: hears,
        });
        cx.notify();
    }

    pub(super) fn exit_find(&mut self, cx: &mut Context<Self>) -> bool {
        if self.search.take().is_none() {
            return false;
        }
        self.model.update(cx, |m, cx| m.search_changes("", cx));
        true
    }

    pub(crate) fn escape_review(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.exit_find(cx) {
            if !self
                .model
                .read(cx)
                .checkout()
                .is_some_and(|c| c.review.prompt.is_some() || c.review.warning.is_some())
            {
                return false;
            }
            self.model.update(cx, |m, cx| m.dismiss_restore(cx));
        }
        self.focus.focus(window, cx);
        true
    }

    pub(super) fn search_bar(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.search.as_ref()?;
        let scan = self.model.read(cx).checkout()?.find.as_ref();
        let count = scan.map(|s| {
            let (at, total) = s.count();
            let text = if total == 0 && s.done && !s.cut {
                tr::NONE_FOUND.get().into()
            } else {
                format!(
                    "{at} {} {total}{}",
                    tr::OF.get(),
                    if s.cut || s.more {
                        "+"
                    } else if !s.done {
                        "…"
                    } else {
                        ""
                    }
                )
            };
            div()
                .id("changes-hits")
                .role(gpui::Role::Status)
                .aria_label(text.clone())
                .debug_selector(|| format!("changes-hits-{at}-{total}"))
                .text_size(px(SMALL))
                .text_color(look.dim)
                .flex_none()
                .child(text)
        });
        let step =
            |id: &'static str, icon, words, by| {
                button(id.into(), icon, words, look)
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.model.update(cx, |m, cx| m.next_change(by, cx))
                    }))
            };
        let next = scan
            .filter(|s| s.more)
            .map(|_| step("search-more", "plus", tr::MORE.get(), 0));
        Some(
            div()
                .id("change-search")
                .debug_selector(|| "change-search".into())
                .key_context("ChangeSearch")
                .on_action(cx.listener(|v, _: &GoBack, _, cx| {
                    v.model.update(cx, |m, cx| m.next_change(-1, cx))
                }))
                .on_action(cx.listener(|v, _: &GoForward, _, cx| {
                    v.model.update(cx, |m, cx| m.next_change(1, cx))
                }))
                .on_action(cx.listener(|v, _: &EndFind, w, cx| {
                    v.escape_review(w, cx);
                }))
                .h(px(36.))
                .mt(px(1.))
                .mb(px(5.))
                .mx(px(10.))
                .pl(px(9.))
                .pr(px(3.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .border_1()
                .border_color(look.border)
                .rounded(px(9.))
                .bg(look.over)
                .child(icon("search", 13., look.dim))
                .child(div().min_w_0().flex_1().child(Input::new(&bar.field)))
                .children(count)
                .children(next)
                .child(step("search-back", "arrow-up", tr::PREVIOUS.get(), -1))
                .child(step("search-next", "arrow-down", tr::NEXT_RESULT.get(), 1))
                .child(
                    button("search-close".into(), "x", tr::CLOSE_ESC.get(), look)
                        .debug_selector(|| "search-close".into())
                        .on_click(cx.listener(|v, _, w, cx| {
                            v.escape_review(w, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}
