//! Capacity belongs to a new turn, never to an approval, a stop or a steer.
//! A reservation starts before the first RPC and covers the setup handshake.
use super::*;

pub(crate) enum Demand<'a> {
    Idle,
    Running,
    Start(&'a str),
}

impl Chat {
    pub(crate) fn demand(&self) -> Demand<'_> {
        if self.kept.ahead || self.kept.terminal.is_some() || self.kept.reads {
            return Demand::Idle;
        }
        let talk = &self.kept.talk;
        let live = self.kept.run.is_some();
        if live
            && (!talk.idle()
                || self.goal_in_flight && self.flying > 0
                || self
                    .bridge
                    .as_ref()
                    .is_some_and(|b| b.starts_goal() || b.receipt_due().is_some())
                || talk
                    .head()
                    .goal
                    .as_ref()
                    .is_some_and(|g| g.status == goal::Status::Active)
                    && self
                        .goal_controls()
                        .is_some_and(|c| c.access == goal::Access::Ready))
        {
            return Demand::Running;
        }
        // Keep the reservation through the handshake, even if a different
        // chat joins the queue while the host is starting.
        if let Some(redo) = &self.kept.redo {
            return Demand::Start(&redo.message.id);
        }
        if let Some(message) = talk.due() {
            return Demand::Start(&message.id);
        }
        if live && !self.caught_up {
            return Demand::Running;
        }
        Demand::Idle
    }

    pub(crate) fn set_capacity_wait(&mut self, waiting: Option<(u64, u16)>) -> bool {
        let order = waiting.map(|(order, _)| order);
        let limit = waiting.map(|(_, limit)| limit);
        if self.kept.slot_order == order && self.waiting_slot == limit {
            return false;
        }
        self.unsaved |= self.kept.slot_order != order;
        self.kept.slot_order = order;
        self.waiting_slot = limit;
        self.kept.talk.refresh();
        true
    }
}
