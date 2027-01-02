//! Imported text is selectable and searchable. It is never a request to
//! parse a program, render an image or open a link, even on a right click.
use super::*;
use gpui_base::SelectableText;

impl Feed {
    pub(super) fn archived(
        &self,
        index: usize,
        item: &Item,
        row: Row,
        look: Look,
        cx: &App,
    ) -> AnyElement {
        let (text, person, first) = match (&item.body, row.part) {
            (Body::User(said), Part::Message { .. }) => (said.text.as_str(), true, true),
            (Body::Text { .. }, Part::Words { piece, .. }) => {
                let Some(words) = self.rows.words(row.place) else {
                    return div().into_any_element();
                };
                (words.text(piece), false, piece.start() == 0)
            }
            _ => return div().into_any_element(),
        };
        let highlights = self.lit(text, cx).into_iter().map(|(range, background)| {
            (
                range,
                gpui::HighlightStyle {
                    background_color: Some(background),
                    ..Default::default()
                },
            )
        });
        let body = SelectableText::new(("archive", index), text.to_owned()).highlights(highlights);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .debug_selector(move || format!("archive-{index}"))
            .text_size(px(TEXT))
            .text_color(look.text)
            .when(person, |d| d.bg(look.raised).p(px(12.)).rounded(px(9.)))
            .when(first, |d| {
                let name = if person {
                    tr::ARCHIVE_PERSON.get()
                } else {
                    tr::AGENT.get()
                };
                d.mt(px(12.)).child(
                    div()
                        .text_size(px(SMALL))
                        .text_color(look.muted)
                        .child(format!("{name} · {}", clock(item.at))),
                )
            })
            .child(body)
            .into_any_element()
    }
}
