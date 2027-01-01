//! Continuous conversation history. The visible range and the live tail
//! share an index but need not be adjacent until the reader reaches it.
// Paging and edge rules follow KirillSachkov/herdr-kit@53586df6185d23febd9310aaaf6b0b96a27e7b43
// (herdr/mods/kit/feed.js and conversation.js, MIT, licenses/herdr-kit-MIT.txt).
// Reading during updates follows KirillSachkov/herdr-kit@89fb043aebce6fcac42a947766b7d8710bc76cc5
// (herdr/mods/kit/chat.js and feed.js, MIT, licenses/herdr-kit-MIT.txt).
mod edges;
mod pages;
mod unread;

use super::*;
use gpui::ListOffset;
use std::sync::atomic::{AtomicU64, Ordering};
use talk::history::{Anchor, Cursor, PAGE, Page, Read};

/// A prompt read and a viewport read can be in flight at the same time.
pub(super) fn request(cursor: Cursor, limit: usize) -> Read {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Read {
        cursor,
        ticket: NEXT.fetch_add(1, Ordering::Relaxed),
        limit,
    }
}

impl Feed {
    /// A one-off export must not consume a page meant for a visible feed.
    pub fn history_request(cursor: Cursor) -> Read {
        request(cursor, PAGE)
    }
}

/// Why the last reply is still behind the previous conversation.
#[derive(Clone, PartialEq)]
pub enum FillingFor {
    History(u64),
    Layout(gpui::Entity<gpui_base::text::TextViewState>),
}

/// One deadline for the current page. Replacing the ticket, moving the
/// viewport or dropping its watch cancels the task along with the read.
struct Pending {
    read: Read,
    _deadline: Task<()>,
}

#[derive(Default)]
pub(super) struct History {
    /// Present only when the person is reading a distant section.
    pub live: Option<Box<Rows>>,
    pending: Option<Pending>,
    retry: Option<Cursor>,
    pub(super) resume: Option<ReadingMark>,
    pub news: bool,
    /// The next tail snapshot can contain words written while unsubscribed.
    pub returning: bool,
    unread: Option<unread::Boundary>,
    divider: Option<usize>,
    pub wheel: bool,
    pub down: bool,
}

/// An opaque location without a view, transcript or rendered text.
#[derive(Clone)]
pub struct ReadingMark {
    key: Anchor,
    row: Row,
    offset: Pixels,
}

impl History {
    fn finish(&mut self, ticket: u64) -> Option<Read> {
        self.pending
            .take_if(|p| p.read.ticket == ticket)
            .map(|p| p.read)
    }

    fn cursor(&self) -> Option<&Cursor> {
        self.pending
            .as_ref()
            .map(|p| &p.read.cursor)
            .or(self.retry.as_ref())
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.retry = None;
        self.resume = None;
    }

    pub(super) fn stop_resume(&mut self) {
        if self.resume.is_some() {
            self.cancel();
        }
    }

    pub fn stop_find(&mut self) {
        if matches!(self.cursor(), Some(Cursor::At(_))) {
            self.cancel();
        }
    }

    pub fn stop_jump(&mut self) {
        if self.resume.is_none() && matches!(self.cursor(), Some(Cursor::Around(_))) {
            self.cancel();
        }
    }

    fn counted(&mut self, added: usize) {
        if let Some(unread) = &mut self.unread {
            unread.place = unread.place.saturating_add(added);
        }
        if let Some(live) = &mut self.live {
            live.counted(added);
        }
        for cursor in self
            .pending
            .iter_mut()
            .map(|p| &mut p.read.cursor)
            .chain(self.retry.iter_mut())
        {
            if let Cursor::At(n) = cursor {
                *n = n.saturating_add(added);
            }
        }
    }
}

impl Feed {
    pub fn thread(mut self) -> Self {
        self.rail.enabled = true;
        self.rail.refresh(&self.rows, self.rows.start());
        self.list.scroll_to_end();
        self
    }

    pub fn list_row(&self, index: usize) -> Option<Row> {
        (index < self.rows.len()).then(|| self.rows.get(index))
    }

    /// The composer, reconnect and the outline refer to the current
    /// conversation even while a search result has a viewport of its own.
    pub fn latest(&self) -> &Rows {
        self.history.live.as_deref().unwrap_or(&self.rows)
    }

    /// Keep a pending location if this view leaves the cache or the
    /// connection changes before its history page has arrived.
    pub fn reading_mark(&self) -> Option<ReadingMark> {
        self.history
            .resume
            .clone()
            .or_else(|| self.mark())
            .filter(|mark| mark.key.id.len() <= 4096)
    }

    fn mark(&self) -> Option<ReadingMark> {
        if self.list.is_following_tail() {
            return None;
        }
        let top = self.list.logical_scroll_top();
        let row = self.list_row(top.item_ix)?;
        let key = Anchor::here(row.place, self.rows.item(row.place)?);
        Some(ReadingMark {
            key,
            row,
            offset: top.offset_in_item,
        })
    }

    fn restore(&mut self, mut mark: ReadingMark) -> bool {
        if !self
            .rows
            .item(mark.row.place)
            .is_some_and(|item| mark.key.matches(item))
        {
            let Some(place) = self.place(&mark.key) else {
                return false;
            };
            mark.row.place = place;
        }
        let (changes, at) = self.rows.anchor(mark.row);
        for change in changes {
            self.tell(change)
        }
        if let Some(item_ix) = at {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: mark.offset,
            });
        }
        at.is_some()
    }

    fn place(&self, key: &Anchor) -> Option<usize> {
        let n = self.rows.place_of(&key.id)?;
        key.matches(self.rows.item(n)?).then_some(n)
    }

    fn read_page(&mut self, cursor: Cursor, cx: &mut Context<Self>) {
        let read = request(cursor, PAGE);
        let ticket = read.ticket;
        let deadline = cx.spawn(async move |feed, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = feed.update(cx, |feed, cx| {
                if let Some(read) = feed.history.finish(ticket) {
                    // Silence is not evidence that a saved anchor is gone.
                    // Keep its exact offset until a retry or a new gesture.
                    feed.history.retry = Some(read.cursor);
                    cx.notify();
                }
            });
        });
        self.history.retry = None;
        self.history.pending = Some(Pending {
            read: read.clone(),
            _deadline: deadline,
        });
        cx.emit(FeedEvent::History(read));
        cx.notify();
    }

    pub(super) fn jump(&mut self, cursor: Cursor, cx: &mut Context<Self>) {
        self.history.cancel();
        self.read_page(cursor, cx);
    }

    /// An independent read may still arrive after a different jump, a
    /// cleared search, a retry, an explicit return to the end or a cut.
    pub fn history_page(&mut self, ticket: u64, page: Option<Page>, cx: &mut Context<Self>) {
        let Some(read) = self.history.finish(ticket) else {
            return;
        };
        if !page.is_some_and(|page| self.accept(&read, page, cx)) {
            if self.history.resume.take().is_some() {
                self.to_end(cx);
            } else {
                self.history.retry = Some(read.cursor);
            }
        }
        cx.notify();
    }

    /// The engine found the beginning of a long session. This can come
    /// from a different window, with no older page for this one.
    pub fn counted(&mut self, added: usize, cx: &mut Context<Self>) {
        self.head.earlier = false;
        self.rows.counted(added);
        self.history.counted(added);
        self.rail.counted(added);
        self.arrival.counted(added);
        cx.notify();
    }

    /// A legacy connection returns the same contiguous prefix without
    /// a ticket. It may have been superseded by a reconnect.
    pub fn older(&mut self, start: usize, items: Vec<Item>, cx: &mut Context<Self>) -> bool {
        self.asked = false;
        let progress =
            !items.is_empty() && start.checked_add(items.len()) == Some(self.rows.start());
        if progress {
            self.prepend(start, items);
        } else if self.has_earlier() && !self.head.paged {
            self.history.retry = Some(Cursor::First);
        }
        self.finish_jump(progress, cx);
        cx.notify();
        progress
    }

    fn prepend(&mut self, start: usize, items: Vec<Item>) {
        let mark = self.mark();
        let change = self.rows.older(start, items);
        if self.history.live.is_none() {
            self.rail.refresh(&self.rows, start)
        }
        self.tell(change);
        if let Some(mark) = mark {
            self.restore(mark);
        }
    }

    pub(super) fn return_live(&mut self) {
        if let Some(mut rows) = self.history.live.take() {
            rows.folds_from(&self.rows);
            self.rows = *rows;
            self.arrival = Default::default();
            self.list
                .reset(self.rows.len() + usize::from(!self.coming.is_empty()));
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }

    /// A new watch no longer covers the previous page. Restore a reading
    /// position by identity, not by its old numerical position.
    pub fn rewatch(&mut self, start: usize, items: Vec<Item>, head: &Head, cx: &mut Context<Self>) {
        let mark = self.reading_mark();
        if mark.is_some() && self.history.live.is_none() {
            self.rows.inspecting();
        }
        self.asked = false;
        self.history = History::default();
        self.arrival = Default::default();
        self.rail.reset();
        self.head = head.clone();
        self.coming = coming(head, &self.coming);
        self.rows = self.rows.section(start, items, head);
        self.rail.refresh(&self.rows, start);
        self.list
            .reset(self.rows.len() + usize::from(!self.coming.is_empty()));
        self.list.set_follow_mode(FollowMode::Tail);
        if let Some(mark) = mark {
            self.restore_reading(mark, cx);
        }
        cx.notify();
    }

    /// Use the current tail when possible. A missing message costs at
    /// most one independent page. The old index alone is never a match.
    pub fn restore_reading(&mut self, mark: ReadingMark, cx: &mut Context<Self>) {
        if self.place(&mark.key).is_some() {
            self.list.set_follow_mode(FollowMode::Normal);
            if !self.restore(mark) {
                self.to_end(cx);
            }
            cx.notify();
        } else if self.head.paged && self.rows.start() > 0 {
            let key = mark.key.clone();
            self.history.resume = Some(mark);
            self.read_page(Cursor::Around(key), cx);
        }
    }
}
