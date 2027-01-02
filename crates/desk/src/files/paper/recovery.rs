//! Recovery never writes to the project. Restoring creates a private edit;
//! copying and discarding also work with missing and non-text paths.
use super::super::edits::Recovery;
use super::super::view::LeaveDrafts;
use super::*;

pub(super) struct Controls {
    restore: FocusHandle,
    copy: FocusHandle,
    discard: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    pub(super) pending: bool,
}

impl Controls {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            restore: cx.focus_handle(),
            copy: cx.focus_handle(),
            discard: cx.focus_handle(),
            cancel: cx.focus_handle(),
            confirm: cx.focus_handle(),
            pending: false,
        }
    }

    fn tab(
        &self,
        event: &gpui::KeyDownEvent,
        can_restore: bool,
        confirming: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let m = event.keystroke.modifiers;
        if event.keystroke.key != "tab" || m.control || m.alt || m.platform || m.function {
            return;
        }
        let actions: &[&FocusHandle] = if confirming {
            &[&self.cancel, &self.confirm]
        } else if can_restore {
            &[&self.restore, &self.copy, &self.discard]
        } else {
            &[&self.copy, &self.discard]
        };
        let Some(at) = actions.iter().position(|f| f.is_focused(window)) else {
            return;
        };
        let step = if m.shift { actions.len() - 1 } else { 1 };
        actions[(at + step) % actions.len()].focus(window, cx);
        cx.stop_propagation();
    }
}

impl Paper {
    pub(in crate::files) fn select_draft(
        &mut self,
        choice: Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choice = Some(choice);
        self.discard = None;
        self.controls.pending = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::files) fn selecting_draft(&self) -> bool {
        self.controls.pending
    }

    /// The file may finish loading after the user has left the panel.
    pub(super) fn focus_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls.pending && self.doc.kind != Kind::Loading {
            self.controls.pending = false;
            if self.focus.is_focused(window)
                && self.closed_draft(cx).as_ref() == self.choice.as_ref()
            {
                if self.can_restore() {
                    self.controls.restore.focus(window, cx);
                } else {
                    self.controls.copy.focus(window, cx);
                }
            }
        }
    }

    fn cancel_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard = None;
        self.controls.discard.focus(window, cx);
        cx.notify();
    }

    fn closed_draft(&self, cx: &App) -> Option<Offer> {
        let model = self.model.read(cx);
        if self.doc.kind == Kind::Loading
            || model.desk.kept.panel.tab != Some(Tab::Files)
            || model.root().as_ref() != Some(&self.doc.root)
        {
            return None;
        }
        let edits = self.edits.borrow();
        edits
            .offer(&self.doc.root, &self.doc.full, self.choice.as_ref(), model)
            .or_else(|| {
                self.choice
                    .as_ref()
                    .and_then(|_| edits.offer(&self.doc.root, &self.doc.full, None, model))
            })
    }

    fn active_draft(&self, offer: &Offer, turn: u64, window: &Window, cx: &Context<Self>) -> bool {
        window.is_window_active()
            && cx.active_window() == Some(window.window_handle())
            && self.model.read(cx).front
            && self.turn == turn
            && self.closed_draft(cx).as_ref() == Some(offer)
            && self.view.upgrade().is_some_and(|view| {
                view.read(cx)
                    .paper()
                    .is_some_and(|p| p.entity_id() == cx.entity_id())
            })
    }

    fn can_restore(&self) -> bool {
        !self.doc.dirty && self.doc.can_merge() && self.edits.borrow().of(&self.doc.full).is_none()
    }

    fn copy_draft(&self, offer: &Offer, turn: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_draft(offer, turn, window, cx)
            && let Some(edit) = self.edits.borrow().offered(&self.doc.full, offer)
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(edit.text));
            self.controls.copy.focus(window, cx);
            self.model
                .update(cx, |m, cx| m.say(tr::COPIED.get().into(), cx));
        }
    }

    fn recover(
        &mut self,
        offer: &Offer,
        turn: u64,
        choice: Recovery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = move |paper: &Self, offer: &Offer, window: &Window, cx: &Context<Self>| {
            paper.active_draft(offer, turn, window, cx)
                && if choice == Recovery::Restore {
                    paper.can_restore()
                } else {
                    paper.discard.as_ref() == Some(&(offer.clone(), turn))
                }
        };
        if !active(self, offer, window, cx) {
            return;
        }
        let full = self.doc.full.clone();
        let Some(operation) = self.edits.borrow().transfer(&full, offer, choice) else {
            return;
        };
        let offer = offer.clone();
        let edits = self.edits.clone();
        let view = self.view.clone();
        let stage = cx.background_spawn(async move {
            operation.check()?;
            let found = if choice == Recovery::Restore {
                let found = papers::read(&full, None)?;
                if !matches!(&found,Found::Text(text) if !text.is_part && text.letters.is_none()) {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                Some(found)
            } else {
                None
            };
            Ok((operation, found))
        });
        cx.spawn_in(window, async move |paper, cx| {
            let staged = stage.await;
            let prepared = paper.update_in(cx, |p, w, cx| {
                if !active(p, &offer, w, cx) {
                    return None;
                }
                match staged {
                    Ok(ready) => Some(ready),
                    Err(error) => {
                        p.model.update(cx, |m, cx| m.failure(error.to_string(), cx));
                        None
                    }
                }
            });
            let Ok(Some((operation, found))) = prepared else {
                return;
            };
            let (operation, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = if choice == Recovery::Restore {
                        operation.publish()
                    } else {
                        operation.discard()
                    };
                    (operation, result)
                })
                .await;
            if let Err(error) = result {
                let _ = paper.update_in(cx, |p, w, cx| {
                    if active(p, &offer, w, cx) {
                        p.model.update(cx, |m, cx| m.failure(error.to_string(), cx));
                    }
                });
                return;
            }
            if choice == Recovery::Discard {
                // This was an explicit, committed deletion. Retire the
                // shared warning even if the original paper has gone.
                if edits.borrow_mut().accept(&operation, &offer) {
                    let _ = view.update(cx, |_, cx| cx.notify());
                    let _ = paper.update_in(cx, |p, w, cx| {
                        if p.discard.as_ref() == Some(&(offer, turn)) {
                            p.discard = None;
                            p.choice = None;
                            if p.controls.confirm.is_focused(w) {
                                p.focus.focus(w, cx);
                            }
                            cx.notify();
                        }
                    });
                }
                return;
            }
            let accepted = paper
                .update_in(cx, |p, w, cx| {
                    if !active(p, &offer, w, cx) || !edits.borrow_mut().accept(&operation, &offer) {
                        return false;
                    }
                    p.discard = None;
                    p.choice = None;
                    if p.controls.restore.is_focused(w) {
                        p.focus.focus(w, cx);
                    }
                    if let Some(found) = found {
                        p.as_text = true;
                        p.doc = Doc::new(&p.doc.root, &p.doc.path);
                        p.came(Ok(found), None, w, cx);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = operation.finish(accepted) {
                        eprintln!("finishing draft recovery: {error}");
                    }
                })
                .detach();
        })
        .detach();
    }

    pub(super) fn draft_bar(
        &self,
        look: Look,
        short: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let offer = self.closed_draft(cx)?;
        let turn = self.turn;
        let mut buttons = vec![];
        let tip = offer.details(&self.doc.full);
        let confirming = self
            .discard
            .as_ref()
            .is_some_and(|(o, t)| o == &offer && *t == turn);
        let words = if confirming {
            let cancel = draft_button(
                "cancel-discard-window-draft",
                tr::CANCEL.get(),
                true,
                look,
                &self.controls.cancel,
                None,
            )
            .on_click(cx.listener(|p, _, w, cx| p.cancel_discard(w, cx)));
            let confirm = draft_button(
                "confirm-discard-window-draft",
                tr::DISCARD_WINDOW_DRAFT.get(),
                false,
                look,
                &self.controls.confirm,
                short.then_some("trash-2"),
            )
            .aria_description(tr::CONFIRM_DISCARD_WINDOW_DRAFT.get())
            .on_click(
                cx.listener(move |p, _, w, cx| p.recover(&offer, turn, Recovery::Discard, w, cx)),
            );
            buttons.extend([cancel.into_any_element(), confirm.into_any_element()]);
            tr::CONFIRM_DISCARD_WINDOW_DRAFT.get().to_owned()
        } else {
            let title = format!("{} · {}", offer.label(), tr::CLOSED_WINDOW_DRAFT.get());
            if self.can_restore() {
                let target = offer.clone();
                let restore = draft_button(
                    "recover-file-draft",
                    tr::RESTORE.get(),
                    true,
                    look,
                    &self.controls.restore,
                    short.then_some("undo-2"),
                )
                .on_click(cx.listener(move |p, _, w, cx| {
                    p.recover(&target, turn, Recovery::Restore, w, cx)
                }));
                buttons.push(restore.into_any_element());
            }
            let source = offer.clone();
            let copy = draft_button(
                "copy-window-draft",
                tr::COPY_WINDOW_DRAFT.get(),
                !self.can_restore(),
                look,
                &self.controls.copy,
                short.then_some("copy"),
            )
            .on_click(cx.listener(move |p, _, w, cx| p.copy_draft(&source, turn, w, cx)));
            let discard = draft_button(
                "discard-window-draft",
                tr::DISCARD_WINDOW_DRAFT.get(),
                false,
                look,
                &self.controls.discard,
                short.then_some("trash-2"),
            )
            .on_click(cx.listener(move |p, _, w, cx| {
                if p.active_draft(&offer, turn, w, cx) {
                    p.discard = Some((offer.clone(), turn));
                    p.controls.cancel.focus(w, cx);
                    cx.notify();
                }
            }));
            buttons.extend([copy.into_any_element(), discard.into_any_element()]);
            title
        };
        Some(
            div()
                .key_context("DraftRecovery")
                .on_key_down(cx.listener(move |p, event: &gpui::KeyDownEvent, w, cx| {
                    p.controls.tab(event, p.can_restore(), confirming, w, cx)
                }))
                .on_action(cx.listener(|p, _: &LeaveDrafts, w, cx| {
                    if p.discard.is_some() {
                        p.cancel_discard(w, cx);
                    } else if p.choice.is_some() {
                        cx.emit(Told::Drafts);
                    } else {
                        p.focus.focus(w, cx);
                    }
                }))
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(5.))
                .mx(px(8.))
                .mb(px(6.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(9.))
                .bg(look.raised)
                .text_size(px(12.5))
                .when(short, |d| {
                    d.px(px(6.))
                        .py(px(3.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                })
                .when(!short || confirming, |d| {
                    d.child(
                        div()
                            .id("draft-source")
                            .tooltip(feed::says(tip))
                            .child(words),
                    )
                })
                .child(div().flex().flex_wrap().gap(px(5.)).children(buttons)),
        )
    }
}
