//! The closed window list keeps its own scroll position. A choice is
//! a private file and a revision, never an index in a changing list.
use super::*;

pub(super) struct Navigation {
    pub(super) toggle: FocusHandle,
    pub(super) retry: FocusHandle,
    item: FocusHandle,
    cursor: Option<(String, Offer)>,
    scroll: VirtualListScrollHandle,
}

impl Navigation {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            toggle: cx.focus_handle(),
            retry: cx.focus_handle(),
            item: cx.focus_handle(),
            cursor: None,
            scroll: VirtualListScrollHandle::new(),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.toggle.is_focused(window)
            || self.retry.is_focused(window)
            || self.item.is_focused(window)
    }
}

impl FilesView {
    pub(super) fn move_draft(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = &self.seen else { return };
        let choices = self.edits.borrow().choices(root, self.model.read(cx));
        if choices.is_empty() {
            self.search.focus_handle(cx).focus(window, cx);
            return;
        }
        let navigation = &mut self.navigation;
        let selected = choices
            .iter()
            .position(|choice| Some(choice) == navigation.cursor.as_ref());
        let last = choices.len() - 1;
        let index = match key {
            "up" => selected.map_or(last, |i| i.saturating_sub(1)),
            "down" => selected.map_or(0, |i| (i + 1).min(last)),
            "end" => last,
            "home" => 0,
            _ => selected.unwrap_or(0),
        };
        navigation.cursor = Some(choices[index].clone());
        navigation
            .scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Center);
        navigation.item.focus(window, cx);
        cx.notify();
    }

    fn draft_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        match stroke.key.as_str() {
            key @ ("up" | "down" | "home" | "end") if self.show_drafts => {
                self.move_draft(key, window, cx)
            }
            "tab" if self.navigation.item.is_focused(window) => {
                self.navigation.toggle.focus(window, cx)
            }
            "tab" if self.show_drafts && !modifiers.shift => self.move_draft("tab", window, cx),
            "tab" => {
                self.show_drafts = false;
                self.search.focus_handle(cx).focus(window, cx);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn open_draft(
        &mut self,
        path: &str,
        choice: &Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = &self.seen else { return };
        let model = self.model.read(cx);
        let full = Doc::new(root, path).full;
        if !self.show_drafts
            || !window.is_window_active()
            || !self.visible(cx)
            || model.root().as_ref() != Some(root)
            || self
                .edits
                .borrow()
                .offer(root, &full, Some(choice), model)
                .as_ref()
                != Some(choice)
        {
            return;
        }
        self.show_drafts = false;
        self.navigation.cursor = Some((path.into(), choice.clone()));
        self.end_search(window, cx);
        // A missing file has no leaf. A directory replacing a file must
        // open the draft controls rather than expand in the tree.
        self.show(
            Ask {
                place: feed::places::Place::file(path.into(), None),
                source: None,
                from: None,
            },
            None,
            false,
            window,
            cx,
        );
        if let Some(paper) = self.papers.get(&full) {
            paper.update(cx, |p, cx| p.select_draft(choice.clone(), window, cx));
        }
    }

    pub(super) fn drafts(
        &mut self,
        look: Look,
        short: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let root = self.seen.as_deref()?;
        let model = self.model.read(cx);
        if !self.edits.borrow().has_closed(root, model) {
            self.show_drafts = false;
            return None;
        }
        let toggle = crate::files::paper::draft_button(
            "closed-window-drafts",
            tr::CLOSED_WINDOW_DRAFTS.get(),
            self.show_drafts,
            look,
            &self.navigation.toggle,
            None,
        )
        .when(short, |d| d.px(px(5.)).text_size(px(11.)).truncate())
        .on_click(cx.listener(|view, _, window, cx| {
            view.show_drafts = !view.show_drafts;
            if view.show_drafts {
                view.move_draft("home", window, cx);
            } else {
                view.navigation.toggle.focus(window, cx);
            }
            cx.notify();
        }));
        let mut panel = div()
            .key_context("DraftRecovery")
            .on_key_down(cx.listener(Self::draft_key))
            .on_action(cx.listener(|view, _: &LeaveDrafts, window, cx| {
                if view.show_drafts {
                    view.show_drafts = false;
                    view.navigation.toggle.focus(window, cx);
                    cx.notify();
                } else {
                    view.search.focus_handle(cx).focus(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .map(|d| {
                if short && self.show_drafts {
                    d.flex_1().min_h_0()
                } else {
                    d.flex_none()
                }
            })
            .mx(px(8.))
            .mb(px(6.))
            .child(toggle);
        if self.show_drafts {
            let items = self.edits.borrow().choices(root, model);
            let folder = PathBuf::from(root);
            let height = ROW * items.len().min(5) as f32;
            let sizes = Rc::new(vec![size(px(0.), px(ROW)); items.len()]);
            let list = v_virtual_list(
                cx.entity(),
                "draft-paths",
                sizes,
                move |view: &mut Self, range, window, cx| {
                    let width = window.viewport_size().width - px(18.);
                    range
                        .filter_map(|index| {
                            let (path, offer) = items.get(index)?.clone();
                            let selected = view.navigation.cursor.as_ref() == items.get(index);
                            let title = talk::one_line(&path);
                            let label = offer.label();
                            let tip = offer.details(&folder.join(&path));
                            Some(
                                div()
                                    .id(("closed-window-draft", index))
                                    .role(gpui::Role::Button)
                                    .aria_label(
                                        offer
                                            .details(std::path::Path::new(&path))
                                            .replace('\n', " · "),
                                    )
                                    .when(selected, |d| d.track_focus(&view.navigation.item))
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .focus_visible(|s| s.bg(look.selected).border_color(look.focus))
                                    .debug_selector(|| format!("closed-window-draft-{index}"))
                                    .flex()
                                    .items_center()
                                    .max_w(width)
                                    .h(px(ROW))
                                    .px(px(6.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(look.hover))
                                    .text_size(px(SMALL))
                                    .tooltip(feed::says(tip))
                                    .gap(px(6.))
                                    .child(div().flex_1().min_w_0().truncate().child(title))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(look.dim)
                                            .child(label),
                                    )
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.open_draft(&path, &offer, window, cx)
                                    }))
                                    .into_any_element(),
                            )
                        })
                        .collect()
                },
            );
            let frame = if short {
                div().flex_1().min_h_0()
            } else {
                div().h(px(height))
            };
            panel =
                panel.child(frame.child(list.track_scroll(&self.navigation.scroll).size_full()));
        }
        Some(panel)
    }
}
