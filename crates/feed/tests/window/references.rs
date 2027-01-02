//! Reference links still have a destination after parsing, including
//! a destination defined after the text that points at it.

use super::*;
use gpui_base::text::{TextView, TextViewState};

struct Page {
    text: Entity<TextViewState>,
    links: std::sync::mpsc::Sender<String>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let links = self.links.clone();
        let view = TextView::new(&self.text)
            .markdown_raw_html(false)
            .on_link_click(move |url, _, _, _| links.send(url.to_string()).unwrap());
        div()
            .size_full()
            .child(div().mt(px(30.)).ml(px(50.)).child(view))
    }
}

#[gpui::test]
fn the_reference_keeps_its_address_through_append_and_replacement(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark().install(cx);
        } else {
            Look::light().install(cx);
        }
    });
    let (links, heard) = std::sync::mpsc::channel();
    let text = cx.new(|cx| TextViewState::markdown("[Open the shop][cart]\n\nOrders", cx));
    let window = cx.add_window(|_, _| Page {
        text: text.clone(),
        links: links.clone(),
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let mut check = |url: &str, append: bool, words: &str| {
        text.update(&mut cx, |text, cx| {
            if append {
                text.push_str(words, cx);
            } else {
                text.set_text(words, cx);
            }
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let at = point(px(92.), px(43.));
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [url]);
    };
    check("shop.md", true, "\n\n[cart]: shop.md\n\n[Cart]: other.md");
    check("shop.md", true, "\n\nMore");
    check("#total", false, "[cart]: #total\n\n[Open the shop][cart]");
    check(
        "https://site.test",
        false,
        "[Open the shop][cart]\n\n[cart]: https://site.test",
    );
}
