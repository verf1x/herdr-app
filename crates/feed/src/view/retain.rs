//! Stable view IDs for the rows currently in the list. When only more
//! words arrive, measured rows above the first change can replay their
//! drawing. GPUI still checks the exact bounds, clip, text style, opacity,
//! local notifications and accessibility. Other draws use natural heights.
use super::*;
use gpui::{Entity, StyleRefinement, WeakEntity};
use std::cell::Cell;
use std::collections::HashMap;

struct PartView {
    feed: WeakEntity<Feed>,
    index: usize,
}

impl Render for PartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.feed
            .update(cx, |feed, cx| {
                feed.views.drawn += 1;
                let row = feed.row(self.index, window, cx);
                feed.look_for_places(cx);
                row
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

struct Held {
    view: Entity<PartView>,
    seen: bool,
    row: Row,
    size: Option<Size<Pixels>>,
    dirty: Cell<bool>,
}

#[derive(Default)]
pub(super) struct Views {
    held: HashMap<usize, Held>,
    before: Cell<Option<usize>>,
    // The window can draw between words. Remember the reusable prefix
    // until another change needs to invalidate it.
    steady: usize,
    invalid: Cell<bool>,
    style: Option<(Look, u64, bool)>,
    drawn: u64,
}

impl Views {
    pub fn invalidate(&self) {
        self.invalid.set(true);
    }

    pub fn growing(&self, before: usize) {
        self.before.set(Some(
            self.before.get().map_or(before, |last| before.min(last)),
        ));
    }

    pub fn changed(&self, index: usize) {
        if let Some(held) = self.held.get(&index) {
            held.dirty.set(true);
            self.growing(usize::MAX);
        }
    }
}

impl Feed {
    /// Actual row builders called, including measurements. The frame
    /// bench uses this counter to distinguish replay from another layout.
    pub fn rows_drawn(&self) -> u64 {
        self.views.drawn
    }

    pub(super) fn ready_views(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let selecting = self
            .page
            .as_ref()
            .is_some_and(|page| page.retained.is_some());
        let views = &mut self.views;
        let style = (look, self.fonts, lang::is_russian());
        let same = views.style.replace(style) == Some(style);
        let before = views.before.take();
        let renew = views.invalid.replace(false) || !same;
        if renew || self.history.wheel {
            views.steady = 0;
        } else if let Some(end) = before {
            views.steady = end;
        }
        let reuse = self.page.is_none()
            && views.steady > 0
            && !window.is_a11y_active()
            && !gpui_base::TextSelection::has_selection(window, cx);
        let now = cx.background_executor().now();
        views.held.retain(|&index, held| {
            if !std::mem::take(&mut held.seen) || index >= self.rows.len() {
                return false;
            }
            let row = self.rows.get(index);
            let unchanged =
                std::mem::replace(&mut held.row, row) == row && !held.dirty.replace(false);
            held.size = None;
            if ((selecting && !renew) || (reuse && index < views.steady))
                && unchanged
                && self.arrival.opacity(held.row, now).is_none()
                && let Some(bounds) = self.list.bounds_for_item(index)
            {
                let viewport = self.list.viewport_bounds();
                if !selecting
                    || bounds.bottom() < viewport.top()
                    || bounds.top() > viewport.bottom()
                {
                    held.size = Some(bounds.size);
                }
            }
            true
        });
    }

    pub(super) fn part_view(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if index >= self.rows.len() {
            let row = self.row(index, window, cx);
            self.look_for_places(cx);
            return row;
        }
        let held = self.views.held.entry(index).or_insert_with(|| {
            let feed = cx.weak_entity();
            Held {
                view: cx.new(|_| PartView { feed, index }),
                seen: false,
                row: self.rows.get(index),
                dirty: Cell::new(false),
                size: None,
            }
        });
        held.seen = true;
        let view = held.view.clone();
        match held.size {
            Some(size) if size.width == self.size.width => view
                .cached(StyleRefinement::default().w_full().h(size.height))
                .into_any_element(),
            _ => view.into_any_element(),
        }
    }
}
