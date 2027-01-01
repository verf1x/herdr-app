//! Optional admission control for idle chats in this engine. A permit is
//! reserved before launching a provider or writing the first message. No
//! process is suspended or killed when the user reduces the limit.
use super::*;
use crate::chat::capacity::Demand;
use talk::wire::TurnUsage;

#[derive(Default)]
pub(super) struct Slots {
    limit: Option<u16>,
    title: bool,
    // Some(message) reserves startup. None is a turn already in progress.
    active: BTreeMap<String, Option<String>>,
    waiting: BTreeMap<String, u64>,
    line: BTreeSet<(u64, String)>,
    next: u64,
}

impl Slots {
    fn remove(&mut self, chat: &str) {
        if let Some(position) = self.waiting.remove(chat) {
            self.line.remove(&(position, chat.into()));
        }
    }

    fn observe(&mut self, id: &str, chat: &Chat) {
        match chat.demand() {
            Demand::Idle => {
                self.active.remove(id);
                self.remove(id);
            }
            Demand::Running => {
                self.remove(id);
                if !matches!(self.active.get(id), Some(None)) {
                    self.active.insert(id.into(), None);
                }
            }
            Demand::Start(message) => {
                if self.active.get(id).and_then(|item| item.as_deref()) == Some(message)
                    || self.waiting.contains_key(id)
                {
                    return;
                }
                self.active.remove(id);
                let ticket = chat.kept.slot_order.unwrap_or_else(|| {
                    self.next = self.next.saturating_add(1);
                    self.next
                });
                self.line.insert((ticket, id.into()));
                self.waiting.insert(id.into(), ticket);
            }
        }
    }

    fn running(&self) -> usize {
        self.active.len() + usize::from(self.title)
    }

    fn open(&self) -> bool {
        self.limit
            .is_none_or(|cap| self.running() < usize::from(cap))
    }
}

impl Engine {
    /// A one-shot title must never outrank a waiting chat. Retain its
    /// place if the user enables or changes the cap before it finishes.
    pub(in crate::engine) fn begin_title(&mut self) -> bool {
        if self.work.slots.title {
            return false;
        }
        self.admit_turns();
        if !self.turn_room() {
            return false;
        }
        self.work.slots.title = true;
        self.admit_turns();
        true
    }

    pub(in crate::engine) fn end_title(&mut self) {
        self.work.slots.title = false;
        self.admit_turns();
    }

    /// A close and a reopen can share a batch and keep the number of
    /// chats unchanged. Remove the exact ticket even when paused.
    pub(in crate::engine) fn remove_chat(&mut self, id: &str) -> Option<Chat> {
        if self.work.slots.limit.is_some() {
            self.work.slots.remove(id);
            self.work.slots.active.remove(id);
        }
        self.finish_after(id, None);
        self.drafts.unwatch(id, &mut self.touched);
        self.chats.remove(id)
    }

    /// The inbox is ordered. The frame's touched set is sorted by chat
    /// name, so assign a ticket here, before unrelated commands coalesce.
    pub(in crate::engine) fn order_turn(&mut self, id: &str) {
        if self.work.slots.limit.is_some()
            && let Some(chat) = self.chats.get(id)
        {
            self.work.slots.observe(id, chat);
        }
    }

    /// Synchronous setup failures produce no host packet. If the frame
    /// was just flushed, arrange another settle to release the permit.
    pub(in crate::engine) fn failed_starts(&mut self) {
        for (id, message) in &self.work.slots.active {
            if message.is_some()
                && self
                    .chats
                    .get(id)
                    .is_some_and(|c| matches!(c.demand(), Demand::Idle))
            {
                self.touched.insert(id.clone());
            }
        }
    }

    pub(in crate::engine) fn turn_room(&self) -> bool {
        self.work.state.settings.turn_limit.is_none()
            || self.work.slots.open() && self.work.slots.line.is_empty()
    }

    pub(in crate::engine) fn admit_turns(&mut self) {
        let options = self.work.state.settings.turn_limit;
        let slots = &mut self.work.slots;
        if options.is_none() && slots.limit.is_none() {
            return;
        }
        let limit = options.map(|choice| choice.capacity(self.work.state.processors));
        let changed = slots.limit != limit;
        let mut reconsider = BTreeSet::new();
        if limit.is_none() {
            reconsider.extend(slots.waiting.keys().cloned());
            *slots = Slots {
                title: slots.title,
                ..Slots::default()
            };
        } else {
            if changed {
                if slots.limit.is_none() {
                    slots.next = self
                        .chats
                        .values()
                        .filter_map(|c| c.kept.slot_order)
                        .max()
                        .unwrap_or_default();
                }
                slots.limit = limit;
                reconsider.extend(self.chats.keys().cloned());
            } else {
                reconsider.extend(self.touched.iter().cloned());
            }
            for id in &reconsider {
                if let Some(chat) = self.chats.get(id) {
                    slots.observe(id, chat);
                }
            }
            while slots.open() {
                let Some((_, id)) = slots.line.pop_first() else {
                    break;
                };
                slots.waiting.remove(&id);
                let Some(chat) = self.chats.get(&id) else {
                    continue;
                };
                if let Demand::Start(message) = chat.demand() {
                    slots.active.insert(id.clone(), Some(message.into()));
                    self.touched.insert(id.clone());
                    reconsider.insert(id);
                }
            }
        }
        for id in reconsider {
            if let Some(chat) = self.chats.get_mut(&id) {
                let waiting = slots.waiting.get(&id).copied().zip(limit);
                if chat.set_capacity_wait(waiting) {
                    self.touched.insert(id);
                    self.save_now = true;
                }
            }
        }
        let usage = limit.map(|limit| TurnUsage {
            limit,
            active: slots.running(),
            waiting: slots.waiting.len(),
        });
        if self.work.state.turns != usage {
            self.work.state.turns = usage;
            self.tell_work();
        }
    }
}
