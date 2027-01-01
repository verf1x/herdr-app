//! A short idle interval coalesces typing. Nothing writes the text,
//! selection, marked range, inline tokens or history back into the field.
use super::*;
use std::time::Duration;

const PAUSE: Duration = Duration::from_millis(55);

#[derive(Default)]
pub(super) struct Markup {
    look: Option<Look>,
    dirty: bool,
    pending: Option<gpui::Task<()>>,
}

impl Markup {
    pub(super) fn changed(&mut self) {
        self.dirty = true;
        self.pending = None;
    }
}

impl Composer {
    pub(super) fn style_draft(&mut self, text: &SharedString, look: Look, cx: &mut Context<Self>) {
        let next = self
            .model
            .read(cx)
            .desk
            .kept
            .markdown_drafts
            .then_some(look);
        let dirty = std::mem::take(&mut self.markup.dirty);
        if self.markup.look == next && (!dirty || next.is_none()) {
            return;
        }
        self.markup.look = next;
        self.markup.pending = None;
        if next.is_none() || !feed::can_style_draft(text) {
            if !self.field.read(cx).decorations().is_empty() {
                self.field
                    .update(cx, |field, cx| field.set_decorations(Vec::new(), cx));
            }
            return;
        }
        let source = text.clone();
        let wait = cx.background_executor().timer(PAUSE);
        self.markup.pending = Some(cx.spawn(async move |composer, cx| {
            wait.await;
            let (source, mut styles) = cx
                .background_executor()
                .spawn(async move {
                    let styles = feed::draft_styles(&source, look);
                    (source, styles)
                })
                .await;
            let _ = composer.update(cx, |composer, cx| {
                if composer.markup.look != Some(look)
                    || !composer.model.read(cx).desk.kept.markdown_drafts
                {
                    return;
                }
                composer.field.update(cx, |field, cx| {
                    if field.value() != source {
                        return;
                    }
                    styles.retain(|d| {
                        !field.tokens().iter().any(|token| {
                            let range = token.range();
                            d.range.start < range.end && range.start < d.range.end
                        })
                    });
                    field.set_decorations(styles, cx);
                });
            });
        }));
    }
}

#[gpui::test]
fn the_draft_is_styled_after_a_pause_and_an_old_result_cannot_overwrite_a_replacement(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::EntityInputHandler;
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark()
        } else {
            Look::light()
        }
        .install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |m, _| m.desk.kept.markdown_drafts = true);
    let (composer, cx) = cx.add_window_view(|w, cx| Composer::new(model.clone(), w, cx));
    let field = composer.read_with(cx, |c, _| c.field.clone());
    let put = |words: &str, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| {
            composer.update(cx, |c, cx| {
                c.put(
                    Draft {
                        text: words.into(),
                        ..Default::default()
                    },
                    w,
                    cx,
                )
            })
        });
        cx.run_until_parked();
    };
    let marks = |cx: &gpui::VisualTestContext| field.read_with(cx, |f, _| f.decorations().to_vec());
    let pass = |cx: &mut gpui::VisualTestContext, delay| {
        cx.executor().advance_clock(delay);
        cx.run_until_parked();
    };
    put("**one**", cx);
    pass(cx, Duration::from_millis(30));
    assert!(marks(cx).is_empty());
    put("🙂 **два**", cx);
    field.update(cx, |f, cx| f.set_selected_range(0..4, cx));
    pass(cx, Duration::from_millis(30));
    assert!(marks(cx).is_empty());
    pass(cx, PAUSE);
    let current = marks(cx);
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].range, 5.."🙂 **два**".len());
    assert_eq!(current[0].style.font_weight, Some(FontWeight::BOLD));
    assert_eq!(field.read_with(cx, |f, _| f.selected_range()), 0..4);
    model.update(cx, |m, cx| {
        m.desk.kept.markdown_drafts = false;
        cx.notify()
    });
    cx.run_until_parked();
    assert!(marks(cx).is_empty());
    assert_eq!(
        field.read_with(cx, |f, _| f.value().to_string()),
        "🙂 **два**"
    );
    // Applying styles in the middle of native composition cannot commit
    // the marked text or move the UTF-16 range owned by the IME.
    cx.update(|w, cx| {
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(Some(0..2), "あ", Some(1..1), w, cx);
            assert_eq!(f.marked_text_range(w, cx), Some(0..1));
        })
    });
    model.update(cx, |m, cx| {
        m.desk.kept.markdown_drafts = true;
        cx.notify()
    });
    cx.run_until_parked();
    pass(cx, PAUSE);
    assert_eq!(marks(cx).len(), 1);
    cx.update(|w, cx| {
        field.update(cx, |f, cx| {
            assert_eq!(f.marked_text_range(w, cx), Some(0..1));
            f.unmark_text(w, cx);
        })
    });
    assert_eq!(
        field.read_with(cx, |f, _| f.value().to_string()),
        "あ **два**"
    );
}
