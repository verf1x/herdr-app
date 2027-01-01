//! A one-shot reminder to send a new continuation. It never resends an old
//! message and never changes the account, model, permissions or work folder.
use super::*;

pub(super) struct Alarm {
    expected: Box<Interrupted>,
    until: Time,
    folder: String,
    ticket: String,
    russian: bool,
    checking: bool,
}

impl Alarm {
    fn valid(&self, chat: &Chat) -> bool {
        let talk = &chat.kept.talk;
        let head = talk.head();
        chat.visible()
            && chat.kept.folder == self.folder
            && head.queue.is_empty()
            && head.asks.is_empty()
            && head.jobs.is_empty()
            && head.hold.is_none()
            && talk.ended() == talk::Ended::Broken
            && chat.row().interruption().as_ref() == Some(&self.expected)
            && (!chat.is_loaded()
                || talk.items().last().and_then(talk::wire::limit_until) == Some(self.until))
    }
}

impl Engine {
    fn tell_alarms(&mut self) {
        self.work.state.resumes = self
            .work
            .alarms
            .iter()
            .map(|(chat, alarm)| (chat.clone(), alarm.until))
            .collect();
        self.tell_work();
    }

    pub(in crate::engine) fn cancel_changed(&mut self, changed: &BTreeSet<&str>) {
        let count = self.work.alarms.len();
        self.work
            .alarms
            .retain(|_, a| !changed.contains(a.expected.agent.as_str()));
        if count != self.work.alarms.len() {
            self.tell_alarms();
        }
    }

    pub(in crate::engine) fn arm_limit(
        &mut self,
        id: &str,
        expected: &Interrupted,
        until: Option<Time>,
        russian: bool,
    ) -> Result<Option<Refusal>> {
        let Some(until) = until else {
            if self
                .work
                .alarms
                .get(id)
                .is_some_and(|a| *a.expected == *expected)
            {
                self.work.alarms.remove(id);
                self.tell_alarms();
                return Ok(None);
            }
            return Ok(Some(Refusal::Over));
        };
        if until <= now() || self.work.alarms.contains_key(id) || !self.fill(id)? {
            return Ok(Some(Refusal::Over));
        }
        let chat = &self.chats[id];
        let alarm = Alarm {
            expected: Box::new(expected.clone()),
            until,
            folder: chat.kept.folder.clone(),
            ticket: uuid::Uuid::new_v4().to_string(),
            russian,
            checking: false,
        };
        if !alarm.valid(chat) {
            return Ok(Some(Refusal::Over));
        }
        // The last prompt must have reached this agent. An unsent draft
        // belongs to the person even if the agent also announced a limit.
        let last = chat
            .kept
            .talk
            .items()
            .iter()
            .rev()
            .find_map(|i| match &i.body {
                Body::User(s) => Some(s.reached),
                _ => None,
            });
        if last != Some(talk::Reached::Taken) {
            return Ok(Some(Refusal::PendingWork));
        }
        self.work.alarms.insert(id.to_owned(), alarm);
        self.tell_alarms();
        Ok(None)
    }

    pub(super) fn resume_clock(&mut self, next: &mut Vec<Instant>, at: Instant, wall: Time) {
        let count = self.work.alarms.len();
        self.work
            .alarms
            .retain(|id, alarm| self.chats.get(id).is_some_and(|chat| alarm.valid(chat)));
        if count != self.work.alarms.len() {
            self.tell_alarms();
        }
        let mut pending = self.work.alarms.values().filter(|a| a.checking).count();
        for (chat, alarm) in &mut self.work.alarms {
            if alarm.until > wall {
                next.push(at + Duration::from_millis((alarm.until - wall).min(300_000)));
            } else if pending < 2 && !alarm.checking {
                // Use the ordinary bounded folder workers. Cancellation still
                // works while a remote volume is slow or unavailable.
                alarm.checking = true;
                pending += 1;
                let folders = self.folders.clone();
                let engine = self.to_me.clone();
                let ticket = alarm.ticket.clone();
                let folder = alarm.folder.clone();
                let chat = chat.clone();
                thread::spawn(move || {
                    let available = folders.available(folder);
                    let _ = engine.send(In::Work(ResultOf::Ready {
                        chat,
                        ticket,
                        available,
                    }));
                });
            }
        }
    }

    pub(super) fn after_limit(
        &mut self,
        chat: String,
        ticket: String,
        available: bool,
    ) -> Result<()> {
        let Some(alarm) = self
            .work
            .alarms
            .get_mut(&chat)
            .filter(|a| a.ticket == ticket)
        else {
            return Ok(());
        };
        if now() < alarm.until {
            alarm.checking = false;
            return Ok(());
        }
        let alarm = self.work.alarms.remove(&chat).unwrap();
        self.tell_alarms();
        if available && self.fill(&chat)? && alarm.valid(&self.chats[&chat]) {
            // The same final checks as a manual continuation, including
            // another program opening the conversation while we waited.
            self.asked(
                0,
                Request::ResumeInterrupted {
                    chat,
                    expected: alarm.expected,
                    ticket,
                    russian: alarm.russian,
                },
            )?;
        }
        Ok(())
    }
}
