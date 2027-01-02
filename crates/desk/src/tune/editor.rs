use super::*;
use crate::menu::links::editor::Editor;

impl Tune {
    pub(super) fn editors(
        &self,
        look: Look,
        filter: &search::Filter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let choices = Editor::CHOICES;
        if !filter.choices(&[tr::EXTERNAL_EDITOR, tr::FILES_AND_CHANGES], |words| {
            words.extend(choices.map(Editor::name));
        }) {
            return None;
        }
        let current = self.model.read(cx).desk.kept.editor;
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .mt(px(7.))
                .gap(px(5.))
                .child(tr::EXTERNAL_EDITOR.get())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .children(choices.into_iter().map(|editor| {
                            let selected = current == editor;
                            self.controls
                                .item(editor.control(), look, cx)
                                .debug_selector(move || editor.control().into())
                                .role(gpui::Role::RadioButton)
                                .aria_label(format!(
                                    "{} · {}",
                                    tr::EXTERNAL_EDITOR.get(),
                                    editor.name()
                                ))
                                .aria_toggled(selected.into())
                                .cursor_pointer()
                                .rounded(px(6.))
                                .px(px(8.))
                                .py(px(4.))
                                .bg(if selected { look.selected } else { look.hover })
                                .child(editor.name())
                                .on_click(cx.listener(move |tune, _, _, cx| {
                                    tune.model.update(cx, |m, cx| {
                                        m.desk.kept.editor = editor;
                                        m.save(cx);
                                        cx.notify();
                                    });
                                }))
                        })),
                )
                .into_any_element(),
        )
    }
}
