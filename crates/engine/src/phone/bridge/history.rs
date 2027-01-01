//! Small, independent history reads for the companion. A receipt can
//! arrive after the user has left and returned to the very same chat.
use super::View;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use talk::{
    history::{Anchor, Cursor, Page, Read},
    wire::Request,
};

#[derive(Default)]
pub(super) struct History {
    /// Keep a cancelled id reserved through its receipt. A late reply must
    /// never be mistaken for a different phone operation with the same id.
    reads: BTreeMap<u64, Option<Boundary>>,
    edges: VecDeque<Anchor>,
}

struct Boundary {
    field: &'static str,
    id: String,
}

impl History {
    pub fn clear(&mut self) {
        for value in self.reads.values_mut() {
            *value = None;
        }
        self.edges.clear();
    }

    pub fn finish(&mut self, ticket: u64, data: &mut Value) -> bool {
        match self.reads.remove(&ticket) {
            None => true,
            Some(Some(_)) => !data.is_null(),
            Some(None) => {
                *data = Value::Null;
                false
            }
        }
    }

    fn keep(&mut self, page: &Page) {
        let edges = page.items.iter().enumerate();
        for (index, item) in edges.clone().take(1).chain(edges.rev().take(1)) {
            self.edges.push_back(Anchor::here(page.start + index, item));
        }
        while self.edges.len() > 16 {
            self.edges.pop_front();
        }
    }
}

impl View {
    pub(super) fn history(&mut self, ticket: u64, m: &Value) -> Result<()> {
        ensure!(
            self.head.paged
                && m["chat"] == self.chat
                && !self.history.reads.values().any(Option::is_some),
            "no active view or another page pending"
        );
        let field = ["before", "after", "around"]
            .into_iter()
            .find(|&k| m.get(k).is_some())
            .context("no direction")?;
        let id = m[field]
            .as_str()
            .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 4096)
            .context("invalid cursor")?
            .to_owned();
        let limit = m["limit"]
            .as_i64()
            .filter(|n| *n != 0)
            .unwrap_or(120)
            .clamp(1, 120) as usize;
        let key = self
            .items
            .iter()
            .find(|(_, item)| item.id == id)
            .map(|(&place, item)| Anchor::here(place, item))
            .or_else(|| {
                self.history
                    .edges
                    .iter()
                    .rev()
                    .find(|key| key.id == id)
                    .cloned()
            })
            .unwrap_or_else(|| Anchor {
                id: id.clone(),
                at: None,
                hint: None,
            });
        let cursor = match field {
            "before" => Cursor::Before(key),
            "after" => Cursor::After(key),
            _ => Cursor::Around(key),
        };
        self.history
            .reads
            .insert(ticket, Some(Boundary { field, id }));
        self.pending.insert(ticket, Value::Null);
        self.ask(
            ticket,
            Request::History {
                chat: self.chat.clone(),
                read: Read {
                    ticket,
                    cursor,
                    limit,
                },
            },
        );
        Ok(())
    }

    pub(super) fn page(&mut self, ticket: u64, page: Page) {
        let Some(Some(boundary)) = self.history.reads.get(&ticket) else {
            return;
        };
        let Some(row) = self.rows.get(&self.chat) else {
            return;
        };
        let Some(data) = self.pending.get_mut(&ticket) else {
            return;
        };
        let older = page.start + usize::from(self.head.earlier);
        *data = json!({"chat":self.chat,"older":older});
        data[boundary.field] = json!(boundary.id);
        if boundary.field != "before" {
            data["newer"] = json!(page.newer);
        }
        // Never replace the live tail or revoke earlier pictures on a read.
        data["items"] = Value::Array(
            page.items
                .iter()
                .map(|item| {
                    if self.desk.is_some() {
                        super::map::item(item, row)
                    } else {
                        self.gallery.item(item, row)
                    }
                })
                .collect(),
        );
        self.history.keep(&page);
    }
}
