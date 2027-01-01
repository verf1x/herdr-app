//! Translate a page to a prefix, a continuation or a separate section.
use super::*;

impl Feed {
    pub(super) fn accept(&mut self, read: &Read, page: Page, cx: &mut Context<Self>) -> bool {
        let Page {
            start,
            mut items,
            newer,
        } = page;
        let Some(end) = start.checked_add(items.len()) else {
            return false;
        };
        if items.len() > read.limit || items.is_empty() {
            return false;
        }
        let target = match &read.cursor {
            Cursor::Before(key) => {
                if end != self.rows.start()
                    || !self.rows.item(end).is_some_and(|item| key.matches(item))
                {
                    return false;
                }
                self.prepend(start, items);
                return true;
            }
            Cursor::After(key) => {
                if start != self.rows.end()
                    || start
                        .checked_sub(1)
                        .and_then(|n| self.rows.item(n))
                        .is_none_or(|item| !key.matches(item))
                {
                    return false;
                }
                return self.append(start, items, newer);
            }
            Cursor::First if start == 0 => 0,
            Cursor::First => return false,
            Cursor::At(n) if (start..end).contains(n) && self.sought.is_some() => *n,
            Cursor::At(_) => return false,
            Cursor::Around(key) => {
                let Some(i) = items.iter().position(|item| key.matches(item)) else {
                    return false;
                };
                start + i
            }
        };

        // A live watch delivered while the page was on its way wins.
        let tail = self.latest().start();
        if end >= tail {
            if !self.matches_tail(start, &items) {
                return false;
            }
            self.return_live();
            if start < tail {
                items.truncate(tail - start);
                self.prepend(start, items);
            }
        } else {
            if newer == 0 {
                return false;
            }
            let earlier = self.head.earlier;
            let past = self.rows.section(
                start,
                items,
                &Head {
                    earlier,
                    ..Head::default()
                },
            );
            let old = std::mem::replace(&mut self.rows, past);
            if self.history.live.is_none() {
                self.history.live = Some(Box::new(old));
            }
            self.list.reset(self.rows.len());
            self.list.set_follow_mode(FollowMode::Normal);
        }
        self.arrival = Default::default();
        if let Some(mark) = self.history.resume.take() {
            if !self.restore(mark) {
                self.to_end(cx);
            }
            return true;
        }
        match &read.cursor {
            Cursor::Around(key) => self.show_step(&key.id, cx),
            Cursor::At(_) => self.show(target, cx),
            Cursor::First => {
                self.first_here(cx);
                true
            }
            _ => unreachable!(),
        }
    }

    /// The listener can have received newer bytes for this very same
    /// answer. Compare identity only, then use its current contents.
    fn matches_tail(&self, start: usize, items: &[Item]) -> bool {
        let live = self.latest();
        (start..)
            .zip(items)
            .skip(live.start().saturating_sub(start))
            .all(|(at, item)| {
                live.item(at)
                    .is_some_and(|current| current.id == item.id && current.at == item.at)
            })
    }

    fn append(&mut self, start: usize, mut items: Vec<Item>, newer: usize) -> bool {
        let Some(live) = self.history.live.as_ref() else {
            return false;
        };
        let until = live.start();
        let meets = start + items.len() >= until;
        if start > until || (!meets && newer == 0) || (meets && !self.matches_tail(start, &items)) {
            return false;
        }
        let mark = self.mark();
        items.truncate(until - start);
        let change = self.rows.hear(Update {
            items: (start..).zip(items).collect(),
            ..Default::default()
        });
        self.tell(change);
        if meets && let Some(live) = self.history.live.take() {
            let change = self.rows.join(*live);
            self.tell(change);
            if !self.coming.is_empty() {
                let at = self.rows.len();
                self.list.splice(at..at, 1);
            }
            self.rail.refresh(&self.rows, self.rows.start());
        }
        if let Some(mark) = mark {
            self.restore(mark);
        }
        true
    }
}
