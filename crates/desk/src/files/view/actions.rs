use super::*;
use std::path::Path;

const MOVE: tr::Text = tr::Text {
    en: "Move or rename",
    ru: "Переместить или переименовать",
};
const BLOCKED: tr::Text = tr::Text {
    en: "Close affected files and resolve their drafts first.",
    ru: "Сначала закройте затронутые файлы и разберите их черновики.",
};

pub(super) struct Form {
    path: String,
    pub(super) target: Entity<InputState>,
    deleting: bool,
    busy: bool,
    error: Option<String>,
}

impl FilesView {
    pub(super) fn manage_button(
        &self,
        n: usize,
        path: String,
        look: Look,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .id(("manage-entry", n))
            .aria_label(format!("{} / {}", MOVE.get(), tr::DELETE.get()))
            .flex_none()
            .cursor_pointer()
            .p(px(3.))
            .invisible()
            .group_hover(format!("entry-{n}"), |s| s.visible())
            .child(icon("pencil", 13., look.dim))
            .on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                if view.action.as_ref().is_some_and(|a| a.busy) {
                    return;
                }
                let target = cx.new(|cx| InputState::new(window, cx));
                target.update(cx, |field, cx| field.set_value(path.clone(), window, cx));
                target.focus_handle(cx).focus(window, cx);
                view.action = Some(Form {
                    path: path.clone(),
                    target,
                    deleting: false,
                    busy: false,
                    error: None,
                });
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn form(&self, look: Look, cx: &Context<Self>) -> Option<gpui::Div> {
        let form = self.action.as_ref()?;
        let label = if form.deleting {
            format!("{} {}?", tr::DELETE.get(), form.path)
        } else {
            form.path.clone()
        };
        let panel = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .mx(px(8.))
            .mb(px(6.))
            .text_size(px(SMALL))
            .child(label)
            .children(form.error.clone());
        if form.busy {
            return Some(panel.child(tr::LOADING.get()));
        }
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .px(px(5.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(look.hover)
                .cursor_pointer()
                .child(text)
        };
        let mut buttons = div().flex().flex_wrap().gap(px(4.));
        if !form.deleting {
            buttons = buttons.child(
                button("move-entry", MOVE.get())
                    .on_click(cx.listener(|v, _, w, cx| v.apply_entry(w, cx))),
            );
        }
        let delete = if form.deleting {
            tr::CONFIRM.get()
        } else {
            tr::DELETE.get()
        };
        buttons = buttons
            .child(button("delete-entry", delete).on_click(cx.listener(
                |v, e: &gpui::ClickEvent, w, cx| {
                    if e.click_count() > 1 {
                        return;
                    }
                    let Some(form) = v.action.as_mut() else {
                        return;
                    };
                    if form.deleting {
                        v.apply_entry(w, cx);
                    } else {
                        form.deleting = true;
                        form.error = None;
                        cx.notify();
                    }
                },
            )))
            .child(
                button("cancel-entry", tr::CANCEL.get()).on_click(cx.listener(|v, _, _, cx| {
                    v.action = None;
                    cx.notify();
                })),
            );
        Some(
            panel
                .when(!form.deleting, |p| {
                    p.child(
                        div()
                            .bg(look.hover)
                            .h(px(26.))
                            .child(Input::new(&form.target)),
                    )
                })
                .child(buttons),
        )
    }

    fn apply_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.seen.clone() else {
            return;
        };
        let model = self.model.read(cx);
        if model.remote_machine().is_some() || model.root().as_ref() != Some(&root) {
            return;
        }
        let Some(form) = &self.action else { return };
        if form.busy {
            return;
        }
        let path = form.path.clone();
        let target = (!form.deleting).then(|| form.target.read(cx).value().to_string());
        let field = form.target.clone();
        let conflict = |view: &Self| {
            let affected = |p: &Path| {
                p.starts_with(&path) || target.as_ref().is_some_and(|t| p.starts_with(t))
            };
            if let Some(reason) = view.edits.borrow().unavailable() {
                return Some(reason);
            }
            let open = view.papers.values().any(|paper| {
                let doc = &paper.read(cx).doc;
                doc.root == root && affected(Path::new(&doc.path))
            });
            (open
                || view
                    .unsaved_in(&root, cx)
                    .iter()
                    .any(|p| affected(Path::new(p))))
            .then(|| BLOCKED.get().to_owned())
        };
        let reason = conflict(self).or_else(|| {
            cx.global::<Editors>()
                .0
                .iter()
                .filter_map(|v| v.upgrade())
                .filter(|v| v != &cx.entity())
                .find_map(|v| conflict(v.read(cx)))
        });
        let form = self.action.as_mut().unwrap();
        form.error = reason;
        cx.notify();
        if form.error.is_some() {
            return;
        }
        form.busy = true;
        let folder = PathBuf::from(&root);
        let work = cx.background_spawn(async move {
            super::super::manage::change(&folder, &path, target.as_deref()).map(|()| target)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |v, w, cx| {
                if v.action.as_ref().is_none_or(|a| a.target != field) {
                    return;
                }
                match result {
                    Ok(target) => {
                        v.action = None;
                        if let Some(to) = &target {
                            v.tree(&root).unfold(parent(to));
                        }
                        v.aim = target;
                        v.renew(w, cx);
                    }
                    Err(e) => {
                        let form = v.action.as_mut().unwrap();
                        form.busy = false;
                        form.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
