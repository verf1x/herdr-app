// Paging rules adapted from KirillSachkov/herdr-kit@53586df6185d23febd9310aaaf6b0b96a27e7b43
// (src/chat/outline.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! One read does not change the live subscription. A cursor names a message,
//! so output arriving below it cannot change the side of the gap being read.

use crate::{Body, Item, Time};
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub const PAGE: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub id: String,
    /// When available, distinguish a new turn reusing an old local id.
    pub at: Option<Time>,
    /// A fast path for the journal, never a substitute for checking the id.
    pub hint: Option<usize>,
}

impl Anchor {
    pub fn here(place: usize, item: &Item) -> Self {
        Self {
            id: item.id.clone(),
            at: Some(item.at),
            hint: Some(place),
        }
    }

    pub fn matches(&self, item: &Item) -> bool {
        self.id == item.id && self.at.is_none_or(|at| at == item.at)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cursor {
    First,
    Before(Anchor),
    After(Anchor),
    Around(Anchor),
    /// Full-text search returns absolute places in the counted history.
    At(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Read {
    /// Local to a window or a phone connection. Never reused across tabs.
    pub ticket: u64,
    pub cursor: Cursor,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Absolute places within the counted part, just like a live update.
    pub start: usize,
    pub items: Vec<Item>,
    pub newer: usize,
}

impl Read {
    pub fn anchor(&self) -> Option<&Anchor> {
        match &self.cursor {
            Cursor::Before(key) | Cursor::After(key) | Cursor::Around(key) => Some(key),
            _ => None,
        }
    }

    fn count(&self) -> usize {
        self.limit.clamp(1, PAGE)
    }

    fn reach(&self) -> usize {
        match self.cursor {
            Cursor::Before(_) => self.count(),
            Cursor::Around(_) | Cursor::At(_) => self.count() / 4,
            _ => 0,
        }
    }

    /// The part before a large session's tail is read only when needed.
    pub fn needs_prefix(&self, found: Option<usize>) -> bool {
        match self.cursor {
            Cursor::First => true,
            Cursor::At(n) => n < self.reach(),
            _ => found.is_none_or(|n| n < self.reach()),
        }
    }

    pub fn range(&self, length: usize, found: Option<usize>) -> Option<Range<usize>> {
        let at = match self.cursor {
            Cursor::First => 0,
            Cursor::At(n) => n,
            _ => found?,
        };
        if !matches!(self.cursor, Cursor::First) && at >= length {
            return None;
        }
        let start =
            at.saturating_sub(self.reach()) + usize::from(matches!(self.cursor, Cursor::After(_)));
        let end = match self.cursor {
            Cursor::Before(_) => at,
            _ => start.saturating_add(self.count()).min(length),
        };
        Some(start..end)
    }

    /// Prefer the start of a turn in the first fifth of a page. An after
    /// page starts exactly at its cursor's successor. Never skip a match.
    pub fn page(&self, start: usize, mut items: Vec<Item>, newer: usize) -> Page {
        let mut start = start;
        if start > 0
            && let Some(n) = items
                .iter()
                .take(self.reach().min(self.count() / 5))
                .position(|i| matches!(i.body, Body::User(_)))
        {
            items.drain(..n);
            start += n;
        }
        Page {
            start,
            items,
            newer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> Anchor {
        Anchor {
            id: "tea".into(),
            hint: Some(5),
            at: Some(90),
        }
    }
    fn read(cursor: Cursor, limit: usize) -> Read {
        Read {
            ticket: 1,
            cursor,
            limit,
        }
    }

    #[test]
    fn each_page_stays_bounded_at_both_ends() {
        let before = read(Cursor::Before(key()), usize::MAX);
        assert!(before.needs_prefix(Some(199)));
        assert!(!before.needs_prefix(Some(200)));
        assert_eq!(before.range(500, Some(430)), Some(230..430));
        assert_eq!(before.range(500, Some(0)), Some(0..0));
        assert_eq!(before.range(500, Some(500)), None);
        let after = read(Cursor::After(key()), 0);
        assert_eq!(after.range(500, Some(498)), Some(499..500));
        assert_eq!(after.range(500, Some(499)), Some(500..500));
        assert_eq!(after.range(500, None), None);
        let around = read(Cursor::Around(key()), 120);
        assert_eq!(around.range(500, Some(180)), Some(150..270));
        assert_eq!(around.range(500, Some(499)), Some(469..500));
        assert!(around.needs_prefix(Some(29)));
        assert!(!around.needs_prefix(Some(30)));
        assert_eq!(read(Cursor::At(6), 20).range(50, None), Some(1..21));
        assert_eq!(read(Cursor::First, 200).range(0, None), Some(0..0));
    }

    #[test]
    fn a_turn_can_start_a_page_without_a_hole_or_a_lost_target() {
        let mut items: Vec<_> = (0..20)
            .map(|n| Item {
                id: n.to_string(),
                at: n,
                end: None,
                over: false,
                body: Body::Text {
                    text: format!("item {n}"),
                },
            })
            .collect();
        items[2].body = Body::User(crate::Said {
            text: "tea".into(),
            files: vec![],
            mid: false,
            transition: None,
            turn: None,
            reached: crate::Reached::Taken,
        });
        let next = read(Cursor::After(key()), 20).page(1, items.clone(), 34);
        assert_eq!(next.items, items);
        let prev = read(Cursor::Before(key()), 20).page(1, items.clone(), 0);
        assert_eq!(prev.start, 3);
        assert_eq!(prev.items, items[2..]);
        let at = read(Cursor::At(4), 20).page(0, items.clone(), 0);
        assert_eq!(at.items, items);
        let at = read(Cursor::At(9), 20).page(4, items.clone(), 0);
        assert_eq!(at.items[3], items[5]);
        let anchor = Anchor::here(5, &items[5]);
        assert!(anchor.matches(&items[5]));
        items[5].at += 1;
        assert!(!anchor.matches(&items[5]));
    }
}
