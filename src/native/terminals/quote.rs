//! Expose a selection only on explicit request. Dragging, redrawing and
//! changing the active chat must never read or save terminal output.
use super::*;

#[derive(Default)]
pub(super) struct Quote {
    selected: bool,
    to: Option<desk::DraftTarget>,
}

impl Terminals {
    pub(super) fn watch_draft(model: &Entity<Model>, cx: &mut Context<Self>) {
        cx.observe(model, |panel, model, cx| {
            if panel.quote.selected && model.read(cx).draft_target() != panel.quote.to {
                cx.notify();
            }
        })
        .detach();
    }

    pub(super) fn selection_changed(&self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        if self
            .panes
            .get(self.selected)
            .is_some_and(|p| p.view == *view)
            && self.quote.selected != view.read(cx).selection().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn quote_button(
        &mut self,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.quote = Quote::default();
        let pane = self.panes.get(self.selected)?;
        pane.view.read(cx).selection()?;
        self.quote.selected = true;
        let model = self.model.as_ref()?.upgrade()?;
        let to = model.read(cx).draft_target()?;
        self.quote.to = Some(to.clone());
        let id = pane.view.entity_id();
        Some(
            feed::button(
                "quote-terminal".into(),
                "message-square-plus",
                tr::QUOTE_TERMINAL.get(),
                look,
            )
            .debug_selector(|| "quote-terminal".into())
            .flex_none()
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_click(cx.listener(move |panel, _, _, cx| {
                let Some(pane) = panel.panes.get(panel.selected) else {
                    return;
                };
                if pane.view.entity_id() != id
                    || model.read(cx).draft_target().as_ref() != Some(&to)
                {
                    return;
                }
                if let Some(text) = pane.view.read(cx).selection_text() {
                    model.update(cx, |m, cx| m.quote_terminal(&to, text, cx));
                }
            }))
            .into_any_element(),
        )
    }
}

#[gpui::test]
fn only_the_click_quotes_selected_terminal_lines_into_the_draft(cx: &mut gpui::TestAppContext) {
    use gpui::*;
    struct Root {
        panel: Entity<Terminals>,
        composer: Entity<desk::Composer>,
    }
    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().w_full().h(px(360.)).child(self.panel.clone()))
                .child(self.composer.clone())
        }
    }
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("NATIVE_DARK").is_some() {
            Look::dark()
        } else {
            Look::light()
        }
        .install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |m, _| m.desk.engine = desk::Engine::Here);
    let (root, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| Terminals::new(&model, cx));
        panel.update(cx, |p, cx| {
            p.attach(
                crate::hc::offline(),
                Session {
                    lease: None,
                    address: "t1".into(),
                    project: String::new(),
                    path: PathBuf::from("shop"),
                    resumed: false,
                },
                cx,
            );
            p.panes[0]
                .view
                .read(cx)
                .fixture_text(b"cart\r\nsecond\r\nprivate");
        });
        Root {
            panel,
            composer: cx.new(|cx| desk::Composer::new(model.clone(), window, cx)),
        }
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("quote-terminal").is_none());
    let (start, end) = root.read_with(cx, |root, cx| {
        let view = root.panel.read(cx).panes[0].view.read(cx);
        (view.fixture_position(0., 0.), view.fixture_position(9., 1.))
    });
    let left = MouseButton::Left;
    let none = Modifiers::default();
    cx.simulate_mouse_down(start, left, none);
    cx.simulate_mouse_move(end, Some(left), none);
    cx.simulate_mouse_up(end, left, none);
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.desk.draft().is_empty()));
    let button = cx
        .debug_bounds("quote-terminal")
        .expect("selection command");
    cx.simulate_click(button.center(), none);
    cx.run_until_parked();
    let draft = model.read_with(cx, |m, _| m.desk.draft());
    assert_eq!(
        draft.text,
        format!("{}:\n> cart\n> second\n\n", tr::TERMINAL.get())
    );
    assert!(draft.files.is_empty());
}
