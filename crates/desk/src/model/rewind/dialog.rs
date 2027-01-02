use super::*;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{Role, div, px, uniform_list};

impl Dialog {
    fn apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade().filter(|m| {
            m.read(cx)
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
        }) else {
            return;
        };
        let Step::Preview(plan) = &mut self.step else {
            return;
        };
        if !plan.allowed() {
            return;
        }
        if !self.source.current(model.read(cx), cx) {
            self.step = Step::Failed(tr::REWIND_UNAVAILABLE.get().into());
        } else if let Some(warning) =
            FilesView::review_conflict(&model.read(cx).desk, &self.source.root, &plan.files, cx)
        {
            plan.dirty = Some(warning);
        } else if let Some(token) = plan.token.take() {
            let copy = new_id();
            let ticket = model.update(cx, |m, _| {
                m.request_rewind(
                    &self.source.chat,
                    Action::RewindApply {
                        token,
                        copy: copy.clone(),
                    },
                )
            });
            self.step = Step::Applying(ticket, copy);
        }
        // The confirmation button disappears immediately. Keep Escape
        // in this dialog while its one-use request is in flight.
        self.controls.focus("rewind-close", w, cx);
        cx.notify();
    }
}

/// Render paths as text. Make line breaks and directional overrides visible
/// so a crafted filename cannot masquerade as another row in the review.
fn label(path: &str) -> String {
    let mut result = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
            result.extend(c.escape_unicode());
        } else {
            result.push(c);
        }
    }
    result
}

fn file(plan: &Plan, n: usize, look: Look) -> gpui::Stateful<gpui::Div> {
    let (path, mark, color) = if let Some(path) = plan.blocked.get(n) {
        (path, "!", look.bad)
    } else {
        let file = &plan.files[n - plan.blocked.len()];
        let (mark, color) = match file.how {
            How::Added | How::New => ("+", look.good),
            How::Deleted => ("−", look.bad),
            _ => ("·", look.muted),
        };
        (&file.path, mark, color)
    };
    let path = label(path);
    div()
        .id(("rewind-path", n))
        .debug_selector(move || format!("rewind-path-{n}"))
        .flex()
        .items_center()
        .h(px(24.))
        .gap(px(6.))
        .tooltip(feed::says(path.clone()))
        .child(div().w(px(14.)).text_color(color).child(mark))
        .child(div().min_w_0().flex_1().truncate().child(path))
}

impl Render for Dialog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(model) = self.model.upgrade() else {
            return div();
        };
        let look = Look::of(cx);
        let size = w.viewport_size();
        let button = |id: &'static str, text: tr::Text| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text.get())
                .cursor_pointer()
                .rounded(px(7.))
                .px(px(11.))
                .py(px(7.))
                .hover(|s| s.bg(look.hover))
                .child(text.get())
        };
        let progress = matches!(self.step, Step::Applying(..) | Step::WaitingForRow(_));
        let preview = if let Step::Preview(plan) = &self.step {
            Some(plan)
        } else {
            None
        };
        let warning = match &self.step {
            Step::Refused(why) => Some(crate::words::trouble(why)),
            Step::Failed(text) => Some(text.clone()),
            Step::Preview(plan) => {
                if !model.read(cx).can_rewind(&self.source.chat) {
                    Some(tr::REWIND_UNAVAILABLE.get().into())
                } else if let Some(warning) = &plan.dirty {
                    Some(warning.clone())
                } else if !plan.allowed() {
                    Some(tr::REWIND_BLOCKED.get().into())
                } else {
                    None
                }
            }
            _ => None,
        };
        let ready = preview.is_some() && warning.is_none();
        let subtitle = if self.source.before {
            tr::REWIND_BEFORE
        } else {
            tr::REWIND_AFTER
        };
        let close = if ready || matches!(self.step, Step::Checking(_)) {
            tr::CANCEL
        } else {
            tr::CLOSE
        };
        div()
            .flex()
            .flex_col()
            .p(px(15.))
            .gap(px(9.))
            .text_size(px(SMALL))
            .w(px(526.).min(size.width - px(20.)))
            .max_h(size.height - px(20.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr::REWIND_FILES.get().trim_end_matches('…')),
            )
            .child(div().text_color(look.muted).child(subtitle.get()))
            .child(
                div()
                    .rounded(px(7.))
                    .bg(look.hover)
                    .p(px(8.))
                    .child(div().line_clamp(2).child(self.source.cut.excerpt.clone())),
            )
            .child(
                div()
                    .id("rewind-root")
                    .truncate()
                    .text_color(look.muted)
                    .tooltip(feed::says(self.source.root.clone()))
                    .child(label(&self.source.root)),
            )
            .child(tr::REWIND_SHARED.get())
            .when_some(preview, |d, plan| {
                let count = plan.files.len() + plan.blocked.len();
                let view = cx.weak_entity();
                d.child(div().text_color(look.dim).child(format!(
                    "{}   ·   {} {}",
                    tr::REWIND_TURNS.with(&plan.turns.to_string()),
                    tr::FILES.get(),
                    plan.files.len()
                )))
                .when(count != 0, |d| {
                    d.child(
                        uniform_list("rewind-files", count, move |range, _, cx| {
                            let Some(view) = view.upgrade() else {
                                return vec![];
                            };
                            let Step::Preview(plan) = &view.read(cx).step else {
                                return vec![];
                            };
                            range.map(|n| file(plan, n, look)).collect()
                        })
                        .w_full()
                        .h(px(count as f32 * 24.).min(size.height * 0.4)),
                    )
                })
            })
            .when_some(warning, |d, why| {
                d.child(
                    div()
                        .id("rewind-warning")
                        .debug_selector(|| "rewind-warning".into())
                        .text_color(look.bad)
                        .child(why)
                        .when_some(
                            if let Step::Refused(why) = &self.step {
                                crate::words::git_detail(why)
                            } else {
                                None
                            },
                            |d, detail| d.tooltip(feed::says(detail)),
                        ),
                )
            })
            .when(self.step.pending().is_some() || progress, |d| {
                d.child(
                    div().text_color(look.muted).child(
                        if progress {
                            tr::REWIND_WORKING
                        } else {
                            tr::LOADING
                        }
                        .get(),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        button("rewind-close", close)
                            .on_click(move |_, w, cx| over::close(&model, w, cx)),
                    )
                    .when(ready, |d| {
                        d.child(
                            button("rewind-apply", tr::REWIND_APPLY)
                                .bg(look.selected)
                                .on_click(cx.listener(|d, _, w, cx| d.apply(w, cx))),
                        )
                    }),
            )
    }
}
