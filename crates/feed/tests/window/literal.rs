//! The same retained source alternates between a literal cell and rich
//! text. Selection and word drag must still see the rendered spelling.
use super::*;
use gpui_base::text::TextView;

struct Cell(bool);

impl Render for Cell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let view = TextView::markdown("same", "**Shop**")
            .selectable(true)
            .markdown_raw_html(false);
        let view = if self.0 { view.literal_text() } else { view };
        div()
            .size_full()
            .child(gpui_base::TextSelectionLayer)
            .child(div().mt(px(30.)).ml(px(50.)).child(view))
    }
}

#[gpui::test]
fn the_same_source_can_change_between_literal_and_rich_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark().install(cx);
        } else {
            Look::light().install(cx);
        }
    });
    let window = cx.add_window(|_, _| Cell(true));
    let cell = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    for (plain, shown) in [(true, "**Shop**"), (false, "Shop"), (true, "**Shop**")] {
        cx.update(|_, cx| {
            cell.update(cx, |cell, cx| {
                cell.0 = plain;
                cx.notify();
            })
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
        let from = point(px(50.), px(43.));
        let to = point(px(360.), px(43.));
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        cx.run_until_parked();
        let copy = cx.update(gpui_base::TextSelection::selected_text);
        assert_eq!(copy.trim(), shown);
        cx.simulate_click(point(px(36.), px(90.)), none);
        cx.run_until_parked();
    }
}
