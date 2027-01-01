//! A local reading boundary, independent of the thread's badge in the
//! sidebar. Measurements and folds may change while this message is unseen.
use super::*;

pub(super) struct Boundary {
    pub(super) place: usize,
    key: Anchor,
    bytes: usize,
}

impl Boundary {
    fn new(place: usize, item: &Item, bytes: usize) -> Self {
        Self {
            place,
            key: Anchor::here(place, item),
            bytes,
        }
    }

    fn first(rows: &Rows, update: &Update) -> Option<Self> {
        let end = rows.end();
        // A live paragraph can grow by small deltas or arrive whole in a
        // reconnect. Keep the existing text above the line in either case.
        if let Some(last) = end.checked_sub(1)
            && let Some(item) = rows.item(last)
            && matches!(item.body, Body::Text { .. })
            && let Some(words) = rows.words(last)
        {
            let old = words.all();
            if update.grown.iter().any(|g| g.place == last && !g.more.is_empty())
                || update.items.iter().any(|(i, next)| {
                    *i == last && next.id == item.id && next.at == item.at
                        && matches!(&next.body, Body::Text { text } if text.len() > old.len() && text.starts_with(old))
                })
            {
                return Some(Self::new(last, item, old.len()));
            }
        }
        update
            .items
            .iter()
            .filter(|(i, _)| *i >= end)
            .min_by_key(|(i, _)| *i)
            .map(|(i, item)| Self::new(*i, item, 0))
    }
}

impl Feed {
    pub(in crate::view) fn read_through(&mut self) {
        self.history.returning = false;
        self.history.news = false;
        self.history.unread = None;
    }

    pub(in crate::view) fn note_unread(&mut self, update: &Update, live: bool, following: bool) {
        if self.history.unread.as_ref().is_some_and(|b| {
            update.cut.is_some_and(|cut| b.place >= cut)
                || update
                    .items
                    .iter()
                    .any(|(i, item)| *i == b.place && !b.key.matches(item))
        }) {
            self.read_through();
        }
        if self.page.is_some()
            || (following && self.on_screen && (live || !self.history.returning))
            || (update.items.is_empty() && update.grown.is_empty())
        {
            return;
        }
        if live && !following && update.cut.is_none() {
            self.history.news = true;
        }
        if self.history.unread.is_none() && update.cut.is_none() {
            self.history.unread = Boundary::first(self.latest(), update);
        }
    }

    pub(in crate::view) fn place_divider(&mut self) {
        let next = self.history.unread.as_ref().and_then(|b| {
            let item = self.rows.item(b.place)?;
            if !b.key.matches(item) {
                return None;
            }
            self.rows.unread_row(b.place, b.bytes)
        });
        let previous = std::mem::replace(&mut self.history.divider, next);
        if previous != next {
            for index in previous.into_iter().chain(next) {
                if index < self.list.item_count() {
                    self.list.remeasure_items(index..index + 1);
                }
            }
            self.views.invalidate();
        }
    }

    pub(in crate::view) fn with_divider(
        &self,
        index: usize,
        part: AnyElement,
        look: Look,
    ) -> AnyElement {
        if self.history.divider != Some(index) {
            return part;
        }
        let line = || div().flex_1().h(px(1.)).bg(look.works).opacity(0.45);
        let label = tr::NEW_MESSAGES.get();
        let divider = div()
            .id("new-messages")
            .debug_selector(|| "new-messages".into())
            .role(gpui::Role::SectionHeader)
            .aria_label(label)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(25.))
            .text_size(px(12.))
            .text_color(look.works)
            .child(line())
            .child(label)
            .child(line());
        div().child(wide(divider)).child(part).into_any_element()
    }
}
