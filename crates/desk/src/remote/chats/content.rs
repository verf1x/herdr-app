//! This is deliberately plain text. A label, URL, command, file name or
//! Markdown instruction on the other computer cannot open anything here.
use super::{Value, tr};
use gpui::{ListAlignment, ListState, px};
use std::ops::Range;

pub(super) fn field<'a>(input: &'a Value, key: &str) -> &'a str {
    input[key].as_str().unwrap_or_default()
}

pub(super) fn entries(input: &Value) -> &[Value] {
    input.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn id(row: &Value) -> Option<&str> {
    let name = field(row, "id");
    (!name.is_empty() && name.len() <= 4096 && !name.chars().any(char::is_control)).then_some(name)
}

/// A single-line title is the only remote text displayed next to local
/// controls. Keep the SSH destination in its own, locally supplied label.
pub(super) fn label(text: &str) -> String {
    text.chars()
        .take(360)
        .map(|c| match c {
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            _ => c,
        })
        .collect()
}

pub(super) fn title(row: &Value) -> String {
    for name in ["title", "line", "agent", "id"] {
        let s = field(row, name);
        if !s.trim().is_empty() {
            return label(s);
        }
    }
    String::new()
}

pub(super) fn status(row: &Value) -> tr::Text {
    match field(row, "status") {
        "blocked" => tr::NEEDS_YOU,
        "working" => tr::WORKING,
        _ if row["end"] == "error" => tr::ERROR,
        _ => tr::IDLE,
    }
}

pub(super) fn detail(row: &Value) -> String {
    ["agent", "model", "cwd", "branch"]
        .iter()
        .map(|name| label(field(row, name)))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) struct Item {
    pub id: String,
    pub kind: String,
    pub text: String,
}

impl Item {
    fn parse(item: &Value) -> Option<Self> {
        let id = id(item)?.to_owned();
        let kind = field(item, "kind").to_owned();
        let mut text = field(item, "text").to_owned();
        if kind == "tool" {
            let tool = &item["tool"];
            text = ["title", "detail", "out"]
                .iter()
                .map(|n| field(tool, n))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
        }
        for f in entries(&item["files"]) {
            let name = label(field(f, "name"));
            if !name.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&name);
            }
        }
        Some(Self { id, kind, text })
    }

    pub fn who(&self, agent: &str) -> String {
        match self.kind.as_str() {
            "user" => tr::SSH_MINE.get().into(),
            "think" => tr::THINKING.get().into(),
            "error" => tr::ERROR.get().into(),
            "tool" => tr::COMMAND.get().into(),
            _ => label(agent),
        }
    }
}

/// Keep only the live tail and one separately read history page. The engine
/// owns both cursors. No concatenation of all pages or live/past duplicates.
pub(super) struct Page {
    pub items: Vec<Item>,
    blocks: Vec<(usize, Range<usize>)>,
    pub list: ListState,
    pub older: bool,
    pub newer: bool,
    bytes: usize,
}

const LIMIT: usize = 240;
const BYTES: usize = 8 * 1024 * 1024;
const CHUNK: usize = 2048;

impl Page {
    pub fn new(live: bool) -> Self {
        let align = if live {
            ListAlignment::Bottom
        } else {
            ListAlignment::Top
        };
        Self {
            items: vec![],
            blocks: vec![],
            list: ListState::new(0, align, px(80.)).with_estimated_height(px(90.)),
            older: false,
            newer: false,
            bytes: 0,
        }
    }

    pub fn snapshot(&mut self, data: &Value) {
        self.items = entries(&data["items"])
            .iter()
            .filter_map(Item::parse)
            .collect();
        self.older = data["older"] == true || data["older"].as_u64().unwrap_or(0) > 0;
        self.newer = data["newer"] == true || data["newer"].as_u64().unwrap_or(0) > 0;
        self.bytes = self.items.iter().map(|i| i.text.len()).sum();
        self.blocks.clear();
        for n in 0..self.items.len() {
            self.extend(n);
        }
        self.list.reset(self.blocks.len());
    }

    pub fn item(&mut self, data: &Value) {
        let Some(next) = Item::parse(data) else {
            return;
        };
        let old = self.blocks.len();
        self.bytes += next.text.len();
        if let Some(ix) = self.items.iter().position(|p| p.id == next.id) {
            self.bytes -= self.items[ix].text.len();
            self.items[ix] = next;
            let left = self.blocks.partition_point(|(n, _)| *n < ix);
            let right = self.blocks.partition_point(|(n, _)| *n <= ix);
            let suffix = self.blocks.split_off(right);
            self.blocks.truncate(left);
            self.extend(ix);
            let count = self.blocks.len() - left;
            self.blocks.extend(suffix);
            if count != right - left {
                self.list.splice(left..right, count);
            } else {
                self.list.remeasure_items(left..right);
            }
        } else {
            self.items.push(next);
            self.extend(self.items.len() - 1);
            self.list.splice(old..old, self.blocks.len() - old);
        }
        while self.items.len() > LIMIT || self.bytes > BYTES && self.items.len() > 1 {
            self.older = true;
            self.bytes -= self.items.remove(0).text.len();
            let drop = self.blocks.partition_point(|(n, _)| *n == 0);
            self.blocks.drain(..drop);
            for (n, _) in &mut self.blocks {
                *n -= 1;
            }
            self.list.splice(0..drop, 0);
        }
    }

    fn extend(&mut self, n: usize) {
        let text = &self.items[n].text;
        let mut from = 0;
        loop {
            let mut end = text.floor_char_boundary((from + CHUNK).min(text.len()));
            if end < text.len()
                && let Some(stop) = text[from..end].rfind('\n')
                && stop >= CHUNK / 2
            {
                end = from + stop + 1;
            }
            self.blocks.push((n, from..end));
            if end >= text.len() {
                break;
            }
            from = end;
        }
    }

    pub fn block(&self, n: usize) -> Option<(&Item, Range<usize>)> {
        let (ix, span) = self.blocks.get(n)?;
        Some((self.items.get(*ix)?, span.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streaming_and_history_keep_independent_pages_and_exact_utf8_slices() {
        let mut live = Page::new(true);
        let mut page = Page::new(false);
        page.snapshot(&json!({"older":14,"newer":1,"items":[{"id":"past","text":"old"}]}));
        for n in 0..300 {
            live.item(&json!({"id":n.to_string(),"text":"line"}));
        }
        let text = "🐱 test\n雪".repeat(2200);
        live.item(&json!({"id":"298","text":text}));
        assert_eq!(live.items.len(), LIMIT);
        assert!(live.older && page.older && page.newer);
        assert_eq!(live.items.first().unwrap().id, "60");
        let collected: String = (0..live.list.item_count())
            .filter_map(|n| {
                let (item, span) = live.block(n)?;
                (item.id == "298").then(|| &item.text[span])
            })
            .collect();
        assert_eq!(collected, text);
        live.item(&json!({"id":"298","text":"edited"}));
        assert_eq!(live.list.item_count(), LIMIT);
        assert_eq!(live.block(LIMIT - 1).unwrap().0.id, "299");
        assert_eq!(page.block(0).unwrap().0.text, "old");
    }
}
