//! Test the edges only once the list has measured this frame's rows.
//! The scrollbar knows the heights of measured rows only. A second check
//! on row distance avoids loading the entire journal from the middle.
use super::*;

impl Feed {
    pub(super) fn has_earlier(&self) -> bool {
        self.rows.start() > 0 || self.rows.uncounted()
    }

    fn before(&mut self, cx: &mut Context<Self>) {
        let start = self.rows.start();
        if self.head.paged
            && let Some(item) = self.rows.item(start)
        {
            self.read_page(Cursor::Before(Anchor::here(start, item)), cx);
        } else {
            // An empty tail has no message id. The numeric request can
            // still reach the prefix the engine has not counted yet.
            self.asked = true;
            cx.emit(FeedEvent::Older);
            cx.notify();
        }
    }

    /// A page of two hundred actions can fold into a single line. Reading
    /// above a saved scroll position or a failed read is always explicit.
    pub fn may_fill_on_open(&self) -> bool {
        self.on_screen
            && self.rail.enabled
            && self.head.paged
            && self.has_earlier()
            && self.rows.item(self.rows.start()).is_some()
            && self.list.is_following_tail()
            && self.history.live.is_none()
            && !self.asked
            && self.history.retry.is_none()
    }

    /// Check only the rows that would be visible at the bottom, at the
    /// actual width left by the side panels. Layout alone installs no hit
    /// boxes or accessibility nodes in the conversation still on screen.
    /// A large paragraph can have zero height until the parser finishes.
    /// Wait for that layout before deciding whether to read another page.
    pub fn prepare_end(
        &mut self,
        bounds: Size<Pixels>,
        can_read: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FillingFor> {
        use gpui::AvailableSpace;
        if !self.may_fill_on_open() || bounds.width <= px(0.) || bounds.height <= px(0.) {
            return None;
        }
        if let Some(pending) = &self.history.pending {
            return matches!(pending.read.cursor, Cursor::Before(_))
                .then_some(FillingFor::History(pending.read.ticket));
        }
        if !can_read {
            return None;
        }
        let space = size(
            AvailableSpace::Definite(bounds.width),
            AvailableSpace::MinContent,
        );
        let previous = std::mem::replace(&mut self.size, bounds);
        self.prose.get_mut().measuring = true;
        self.prose.get_mut().retire();
        let fits = window.with_id(("opening", cx.entity_id()), |window| {
            let mut used = px(0.);
            for n in (0..self.list.item_count()).rev() {
                let row = self.row(n, window, cx);
                let mut row = div().text_size(px(TEXT)).child(row).into_any_element();
                used += row.layout_as_root(space, window, cx).height;
                if self.prose.get_mut().parsing(cx).is_some() || used > bounds.height + px(1.) {
                    return false;
                }
            }
            true
        });
        self.size = previous;
        self.prose.get_mut().measuring = false;
        if let Some(state) = self.prose.get_mut().parsing(cx) {
            return Some(FillingFor::Layout(state));
        }
        if !fits {
            return None;
        }
        self.before(cx);
        self.history
            .pending
            .as_ref()
            .map(|pending| FillingFor::History(pending.read.ticket))
    }

    pub(in crate::view) fn measured(&mut self, had_button: bool, cx: &mut Context<Self>) {
        self.measured_answer(cx);
        if self.page.is_some() || !self.on_screen {
            return;
        }
        let top = self.list.logical_scroll_top();
        let past = self.history.live.is_some();
        let h = self.list.viewport_bounds().size.height;
        if h <= px(0.) {
            return;
        }
        let total = self.list.max_offset_for_scrollbar().y;
        let off = -self.list.scroll_px_offset_for_scrollbar().y;
        let below = total - off;
        let moved = std::mem::take(&mut self.history.wheel);
        let down = std::mem::take(&mut self.history.down);
        if moved
            && down
            && !past
            && below <= px(4.)
            && top.item_ix + 2 * NEAR >= self.list.item_count()
        {
            self.list.set_follow_mode(FollowMode::Tail);
        }
        let follow = self.list.is_following_tail();
        if follow && (self.history.news || (moved && down && self.history.unread.is_some())) {
            self.read_through();
            cx.notify();
        } else if had_button != self.is_away() {
            cx.notify();
        }
        // A programmatic search or rail jump costs one page. Grow that
        // section only on a reader gesture or if it cannot fill the screen.
        if !self.rail.enabled
            || (!moved && total > px(1.))
            || self.asked
            || self.history.pending.is_some()
            || self.history.retry.is_some()
        {
            return;
        }
        if past && top.item_ix + 2 * NEAR >= self.list.item_count() && below <= h * 1.6 {
            if let Some(n) = self.rows.end().checked_sub(1)
                && let Some(item) = self.rows.item(n)
            {
                self.read_page(Cursor::After(Anchor::here(n, item)), cx);
            }
        } else if self.has_earlier()
            && top.item_ix <= NEAR
            && off <= px(600.).max(h * 1.6)
            && (!follow || total <= px(1.))
        {
            self.before(cx);
        }
    }

    pub fn reading_focus(&self, window: &Window) -> bool {
        self.margins.is_focused(window)
    }

    /// Keep a full line in common between keyboard page turns.
    pub fn scroll_page(&mut self, down: bool, cx: &mut Context<Self>) {
        let distance = (self.list.viewport_bounds().size.height - px(48.)).max(px(32.));
        self.history.stop_resume();
        self.history.wheel = true;
        self.history.down = down;
        if !down {
            self.list.set_follow_mode(FollowMode::Normal);
        }
        self.list.scroll_by(if down { distance } else { -distance });
        cx.notify();
    }

    pub fn first(&mut self, cx: &mut Context<Self>) {
        self.history.cancel();
        if self.has_earlier() && self.head.paged {
            self.read_page(Cursor::First, cx);
        } else {
            self.first_here(cx);
        }
    }

    pub(super) fn first_here(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    pub(in crate::view) fn progress(
        &self,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let retry = self.history.retry.is_some();
        let cursor = self.history.cursor();
        if !self.asked && cursor.is_none() {
            return None;
        }
        let label = if retry {
            tr::TRY_AGAIN.get()
        } else {
            tr::LOADING.get()
        };
        let after = matches!(cursor, Some(Cursor::After(_)));
        let notice = div()
            .id("history-read")
            .debug_selector(|| "history-read".into())
            .role(if retry {
                gpui::Role::Button
            } else {
                gpui::Role::Status
            })
            .aria_label(label)
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .rounded(px(7.))
            .bg(look.over)
            .shadow_sm()
            .text_size(px(13.))
            .text_color(look.muted)
            .when(!retry, |d| d.child(spinner(14., look.works)))
            .when(retry, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(look.hover).text_color(look.text))
                    .on_click(cx.listener(|me, _, _, cx| {
                        if let Some(cursor) = me.history.retry.take() {
                            if me.head.paged {
                                me.read_page(cursor, cx);
                            } else {
                                me.before(cx);
                            }
                        }
                    }))
            })
            .child(label);
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .when(after, |d| d.bottom(px(52.)))
                .when(!after, |d| d.top(px(8.)))
                .child(notice)
                .into_any_element(),
        )
    }
}
