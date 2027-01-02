use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// All of a conversation but its items.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub status: Status,
    pub since: Time,
    /// Only on a requested first page. A late page cannot replace the
    /// snapshot from a newer Watch of the same conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<u64>,
    /// The engine opened the end of a large external conversation.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub earlier: bool,
    /// This connection accepts independent, bounded reads by message id.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub paged: bool,
    /// This running session explicitly offered mid-turn messages.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub steers: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<Ask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<Job>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<Task>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<goal::Goal>>,
    /// Controls exist only while this particular host is connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_controls: Option<goal::Controls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Box<goal::Suggestion>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<Message>,
    /// A draft still held by the local engine, separate from the queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<Box<dispatch::Later>>,
    /// The queued message still bound to its scheduled recipient and files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_schedule: Option<String>,
    /// An idle queue is being held, even if the last visible turn succeeded.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub queue_paused: bool,
    /// This idle thread is waiting to start. Zero means new work is paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_slot: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tokens used and the most there can be; 0: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<(u64, u64)>,
}

impl Head {
    /// A due draft still occupies its slot while waiting for the agent.
    pub fn has_schedule(&self) -> bool {
        self.later.is_some() || self.queued_schedule.is_some()
    }
}

/// What changed in a conversation since the last one. A view that applies all
/// of them in order has the same conversation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// Forget the items from this one on, before anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<usize>,
    /// New ones and those that changed, by their place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<(usize, Item)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grown: Vec<Grown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Head>,
}

/// Words added to a paragraph: a long answer is not sent whole for each of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grown {
    pub place: usize,
    pub more: String,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Brings a view up to date.
    pub fn apply(self, items: &mut Vec<Item>, head: &mut Head) {
        if let Some(n) = self.cut {
            items.truncate(n);
        }
        for (place, item) in self.items {
            if place < items.len() {
                items[place] = item
            } else {
                items.push(item)
            }
        }
        for grown in self.grown {
            if let Some(Body::Text { text } | Body::Thought { text }) =
                items.get_mut(grown.place).map(|i| &mut i.body)
            {
                text.push_str(&grown.more);
            }
        }
        if let Some(new) = self.head {
            *head = new;
        }
    }
}

/// What has to be told to the views.
#[derive(Clone, Debug, Default)]
pub(crate) struct News {
    cut: Option<usize>,
    /// By place: None, the item whole; else only its text grew, from this byte.
    items: BTreeMap<usize, Option<usize>>,
    pub head: bool,
}

impl News {
    pub fn item(&mut self, place: usize) {
        self.items.insert(place, None);
    }

    pub fn grew(&mut self, place: usize, from: usize) {
        self.items.entry(place).or_insert(Some(from));
    }

    /// Items from this one on moved or are gone; `len` of them are left in all.
    pub fn cut(&mut self, place: usize, len: usize) {
        self.cut = Some(self.cut.map_or(place, |n| n.min(place)));
        self.items.retain(|n, _| *n < place);
        (place..len).for_each(|n| self.item(n));
    }

    pub fn take(&mut self, items: &[Item], head: impl FnOnce() -> Head) -> Update {
        let mut update = Update {
            cut: self.cut.take(),
            head: std::mem::take(&mut self.head).then(head),
            ..Update::default()
        };
        for (place, from) in std::mem::take(&mut self.items) {
            match (from, &items[place].body) {
                (Some(from), Body::Text { text } | Body::Thought { text }) => {
                    update.grown.push(Grown {
                        place,
                        more: text[from..].to_owned(),
                    })
                }
                _ => update.items.push((place, items[place].clone())),
            }
        }
        update
    }
}
