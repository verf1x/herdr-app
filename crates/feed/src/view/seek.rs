//! Words that are looked for in the conversation.

use super::*;
use gpui::{ListOffset, StyledText};
use std::ops::Range;

impl Feed {
    /// Marks these words wherever they are in sight. None: no more.
    pub fn seek(&mut self, phrase: Option<Phrase>, cx: &mut Context<Self>) {
        if self.sought != phrase {
            self.history.stop_find();
            self.views.invalidate();
            self.log_focus.0 = None;
            self.sought = phrase;
            cx.notify();
        }
    }

    /// Brings the item of a place that says them to the top, out of whatever
    /// hides it. False: it is before the first one here.
    pub fn show(&mut self, place: usize, cx: &mut Context<Self>) -> bool {
        self.history.cancel();
        if self.rows.item(place).is_none() {
            if self.latest().item(place).is_some() {
                self.return_live();
            } else if self.head.paged && self.sought.is_some() {
                self.jump(talk::history::Cursor::At(place), cx);
                return true;
            } else {
                return false;
            }
        }
        self.list.set_follow_mode(FollowMode::Normal);
        let Some(phrase) = &self.sought else {
            return true;
        };
        let (changes, row) = self.rows.reveal(place, Some(phrase));
        self.log_focus = (Some(place), self.log_focus.1.wrapping_add(1));
        changes.into_iter().for_each(|change| self.tell(change));
        if let Some(row) = row {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
        true
    }

    /// Brings a step to the top, unfolded with all that hides it. False: it is
    /// not among what was read.
    pub fn show_step(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.history.cancel();
        if self.rows.place_of(id).is_none() && self.latest().place_of(id).is_some() {
            self.return_live();
        }
        let Some(place) = self.rows.place_of(id) else {
            return false;
        };
        self.list.set_follow_mode(FollowMode::Normal);
        let (changes, row) = self.rows.reveal(place, None);
        changes.into_iter().for_each(|change| self.tell(change));
        if let Some(row) = row {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
        true
    }

    /// The marked parts of a text.
    pub(super) fn lit(&self, text: &str, cx: &App) -> Vec<(Range<usize>, Hsla)> {
        let Some(phrase) = &self.sought else {
            return vec![];
        };
        let color = Look::of(cx).asks.opacity(0.35);
        phrase.all(text).map(|range| (range, color)).collect()
    }

    /// A plain text with its marked parts.
    pub(super) fn marked(&self, text: impl Into<SharedString>, look: Look) -> AnyElement {
        let text = text.into();
        let Some(phrase) = self.sought.as_ref().filter(|p| p.is_in(&text)) else {
            return text.into_any_element();
        };
        let style = gpui::HighlightStyle {
            background_color: Some(look.asks.opacity(0.35)),
            ..Default::default()
        };
        let all: Vec<_> = phrase.all(&text).map(|range| (range, style)).collect();
        StyledText::new(text)
            .with_highlights(all)
            .into_any_element()
    }
}
