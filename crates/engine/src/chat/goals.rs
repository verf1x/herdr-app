//! User controls are written once to the current, caught-up host. A pending
//! change must not start or resume a host and must not enter the send queue.
use super::*;
use talk::goal::{Action, Controls, Target};

impl Chat {
    pub(super) fn goal_controls(&self) -> Option<Controls> {
        if self.link.is_none()
            || !self.caught_up
            || self.ending.is_some()
            || self.live.is_some()
            || self.kept.terminal.is_some()
            || self.kept.reads
        {
            return None;
        }
        let talk = &self.kept.talk;
        let mut controls = self
            .bridge
            .as_ref()?
            .goal_controls(talk.session.as_deref()?, &self.kept.settings)?;
        let head = talk.head();
        controls.can_start &= talk.idle()
            && !talk.compacting()
            && head.asks.is_empty()
            && head.queue.is_empty()
            && head.hold.is_none()
            && head.jobs.is_empty()
            && self.later().is_none()
            && self.stop.is_none()
            && self.kept.redo.is_none()
            && !self.kept.changes.any();
        Some(controls)
    }

    pub fn goal(&mut self, expected: &Target, action: &Action) -> Result<(), Refusal> {
        self.destination(&expected.to)?;
        let current = self.kept.talk.head().goal.as_deref();
        if expected.to.session.is_none()
            || expected.turn != self.list_turn()
            || !expected.same_goal(current)
        {
            return Err(Refusal::Over);
        }
        if self.flying != 0
            || !self
                .goal_controls()
                .is_some_and(|c| c.allows(current, action))
        {
            return Err(Refusal::PendingWork);
        }
        let link = self.link.as_ref().ok_or(Refusal::Restarting)?;
        let line = self
            .bridge
            .as_ref()
            .and_then(|b| b.goal_request(action))
            .ok_or(Refusal::NoAgent)?;
        link.write(line.to_string().as_bytes());
        self.flying += 1;
        self.goal_in_flight = action.starts();
        self.quiet = None;
        Ok(())
    }
}
